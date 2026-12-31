use anyhow::{bail, Result};
use clap::Parser;
use colored::Colorize;
use log::{debug, info, warn};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use sha2::{Digest, Sha256};
use std::{
	fs,
	path::{Path, PathBuf},
	process,
	sync::{mpsc, Arc},
	thread,
	time::{Duration, Instant},
};

use crate::{
	config::Config,
	constants::RBXL_SAVE_STABILIZE_TIME,
	core::{syncback, Core},
	ext::PathExt,
	integration,
	program::{Program, ProgramName},
	project::{self, Project},
	server::{self, Server},
	sessions, studio, workspace, xenon_error, xenon_info, xenon_warn,
};

/// All-in-one local dev loop: build .xenon/<place>.rbxl, launch Studio, live-sync IDE -> Studio, and auto-syncback on Ctrl+S
#[derive(Parser)]
pub struct Dev {
	/// Project path
	#[arg()]
	project: Option<PathBuf>,

	/// Session identifier
	#[arg()]
	session: Option<String>,

	/// Server host name
	#[arg(short = 'H', long)]
	host: Option<String>,

	/// Server port
	#[arg(short = 'P', long)]
	port: Option<u16>,

	/// Do not launch Roblox Studio automatically
	#[arg(long)]
	no_studio: bool,

	/// Generate and watch sourcemap.json
	#[arg(short, long)]
	sourcemap: bool,

	/// Whether to run using roblox-ts
	#[arg(short, long)]
	ts: bool,

	/// Run Xenon dev server asynchronously in the background
	#[arg(short = 'A', long = "async")]
	run_async: bool,

	/// Spawn the Xenon child process (internal)
	#[arg(long, hide = true)]
	xenon_spawn: bool,
}

impl Dev {
	pub fn main(self) -> Result<()> {
		let project_path = project::resolve(self.project.clone().unwrap_or_default())?;

		Config::load_workspace(project_path.get_parent());
		let config = Config::new();

		if !self.xenon_spawn && (self.run_async || config.run_async) {
			return self.spawn();
		}

		if !project_path.exists() {
			bail!(
				"No project files found in {}. Run {} or {} first.",
				project_path.get_parent().to_string().bold(),
				"xenon init".bold(),
				"xenon import <place.rbxl>".bold()
			);
		}

		let project = Project::load(&project_path)?;

		if !project.is_place() {
			bail!("`xenon dev` requires a place project (DataModel root)");
		}

		let use_wally = config.use_wally || (config.detect_project && project.is_wally());
		let use_asphalt = config.use_asphalt || (config.detect_project && project.is_asphalt());
		let use_ts = self.ts || config.ts_mode || (config.detect_project && project.is_ts());

		if use_wally {
			integration::check_wally_packages(&project.workspace_dir);
		}

		if use_asphalt {
			integration::sync_asphalt_assets(&project.workspace_dir, None)?;
		}

		if use_ts {
			debug!("Starting roblox-ts watcher");
			Program::new(ProgramName::Npx)
				.message("Failed to serve roblox-ts project")
				.current_dir(&project.workspace_dir)
				.arg("rbxtsc")
				.arg("--watch")
				.spawn()?;
		}

		// Ensure `.xenon/` is gitignored and prepare local managed place path
		workspace::ensure_gitignore_entry(&project.workspace_dir, "/.xenon/")?;
		let local_rbxl = project.managed_local_place_path();

		let core = Core::new_managed(project, true)?;
		let host = self.host.unwrap_or(core.host().unwrap_or(config.host.clone()));
		let mut port = self.port.unwrap_or(core.port().unwrap_or(config.port));

		if !server::is_port_free(&host, port) {
			if config.scan_ports {
				let new_port = server::get_free_port(&host, port);
				xenon_warn!(
					"Port {} is already in use, using {} instead!",
					port.to_string().bold(),
					new_port.to_string().bold()
				);
				port = new_port;
			} else {
				bail!("Port {} is already in use!", port.to_string().bold());
			}
		}

		// Build fresh local .rbxl before launching Studio
		core.build(&local_rbxl, false)?;
		let initial_hash = file_sha256(&local_rbxl).unwrap_or_default();

		xenon_info!("Built managed local place: {}", local_rbxl.to_string().bold());

		let core = Arc::new(core);

		// Optional sourcemap watch
		let sourcemap_path = if self.sourcemap || config.with_sourcemap {
			Some(project_path.with_file_name("sourcemap.json"))
		} else {
			None
		};

		if let Some(path) = sourcemap_path {
			let core = core.clone();
			let queue = core.queue();
			queue.subscribe_internal().unwrap();
			core.sourcemap(Some(path.clone()), false)?;
			xenon_info!("Generated sourcemap at: {}", path.to_string().bold());

			thread::spawn(move || loop {
				let _message = queue.get_change(0).unwrap();
				info!("Regenerating sourcemap..");
				if let Err(err) = core.sourcemap(Some(path.clone()), false) {
					xenon_error!("Failed to regenerate sourcemap: {}", err);
				}
			});
		}

		// Spawn dedicated Ctrl+S `.rbxl` watcher thread
		spawn_rbxl_watcher(local_rbxl.clone(), initial_hash, core.clone())?;

		sessions::add(
			self.session,
			Some(host.clone()),
			Some(port),
			process::id(),
			self.xenon_spawn || config.run_async,
		)?;

		if !self.no_studio {
			let place_title = local_rbxl.get_name().to_owned();
			match studio::is_running(Some(place_title)) {
				Ok(true) => {
					xenon_info!("Roblox Studio already has {} open.", local_rbxl.get_name().bold());
				}
				_ => {
					xenon_info!("Launching Roblox Studio with {}..", local_rbxl.get_name().bold());
					if let Err(err) = studio::launch(Some(local_rbxl.clone())) {
						xenon_warn!(
							"Could not launch Roblox Studio automatically ({err}). Open {} manually.",
							local_rbxl.to_string().bold()
						);
					}
				}
			}
		}

		let server = Server::new(core, &host, port);

		xenon_info!(
			"Dev server running on {} | Watching {} for Ctrl+S saves..",
			server::format_address(&host, port).bold(),
			local_rbxl.get_name().bold()
		);

		server.start()?;

		Ok(())
	}

	fn spawn(self) -> Result<()> {
		let mut args = vec![String::from("dev")];

		if let Some(project) = self.project {
			args.push(project.to_string());
		}

		if let Some(session) = self.session {
			args.push(session);
		}

		if let Some(host) = self.host {
			args.push("--host".into());
			args.push(host);
		}

		if let Some(port) = self.port {
			args.push("--port".into());
			args.push(port.to_string());
		}

		if self.no_studio {
			args.push("--no-studio".into());
		}

		if self.sourcemap {
			args.push("--sourcemap".into());
		}

		if self.ts {
			args.push("--ts".into());
		}

		Program::new(ProgramName::Xenon).args(args).spawn()?;

		Ok(())
	}
}

fn spawn_rbxl_watcher(rbxl_path: PathBuf, initial_hash: String, core: Arc<Core>) -> Result<()> {
	let watch_dir = rbxl_path.get_parent().to_owned();
	fs::create_dir_all(&watch_dir)?;

	let target_name_lower = rbxl_path.get_name().to_ascii_lowercase();
	let (tx, rx) = mpsc::channel::<notify::Result<Event>>();

	let mut watcher: RecommendedWatcher = notify::recommended_watcher(move |res| {
		let _ = tx.send(res);
	})?;

	watcher.watch(&watch_dir, RecursiveMode::NonRecursive)?;

	thread::Builder::new().name("rbxl-watcher".into()).spawn(move || {
		// Keep watcher alive for the lifetime of this thread
		let _watcher = watcher;
		let mut last_hash = initial_hash;
		let mut pending_since: Option<Instant> = None;

		loop {
			let timeout = if pending_since.is_some() {
				Duration::from_millis(80)
			} else {
				Duration::from_secs(60)
			};

			match rx.recv_timeout(timeout) {
				Ok(Ok(event)) => {
					let touches_target = event
						.paths
						.iter()
						.any(|p| p.get_name().to_ascii_lowercase() == target_name_lower);

					if touches_target && rbxl_path.exists() {
						pending_since = Some(Instant::now());
					}
				}
				Ok(Err(err)) => {
					warn!("File watcher error on .xenon directory: {err}");
				}
				Err(mpsc::RecvTimeoutError::Timeout) => {}
				Err(mpsc::RecvTimeoutError::Disconnected) => break,
			}

			if let Some(since) = pending_since {
				if since.elapsed() >= RBXL_SAVE_STABILIZE_TIME {
					pending_since = None;

					let current_hash = match file_sha256(&rbxl_path) {
						Ok(h) => h,
						Err(err) => {
							debug!("Skipping transient read error on {}: {err}", rbxl_path.display());
							continue;
						}
					};

					if current_hash == last_hash {
						continue;
					}

					match run_syncback_with_retry(&rbxl_path, &core) {
						Ok(report) => {
							last_hash = current_hash;
							if !report.is_empty() {
								xenon_info!(
									"Synced Studio save: {} added, {} modified, {} removed.",
									report.added_files.len().to_string().green().bold(),
									report.modified_files.len().to_string().blue().bold(),
									report.removed_files.len().to_string().red().bold()
								);
								if !report.added_services.is_empty() {
									xenon_info!(
										"Auto-registered new services: {}",
										report.added_services.join(", ").bold()
									);
								}
							}
						}
						Err(err) => {
							xenon_warn!("Failed to syncback Studio save: {err}");
						}
					}
				}
			}
		}
	})?;

	Ok(())
}

fn run_syncback_with_retry(rbxl_path: &Path, core: &Core) -> Result<syncback::SyncbackReport> {
	let mut last_err = None;
	for attempt in 0..3 {
		match syncback::syncback_into_core(rbxl_path, core) {
			Ok(report) => return Ok(report),
			Err(err) => {
				debug!(
					"Syncback attempt {} failed ({err}); retrying after studio flush..",
					attempt + 1
				);
				last_err = Some(err);
				thread::sleep(Duration::from_millis(250));
			}
		}
	}
	Err(last_err.unwrap())
}

fn file_sha256(path: &Path) -> Result<String> {
	let bytes = fs::read(path)?;
	let mut hasher = Sha256::new();
	hasher.update(&bytes);
	Ok(format!("{:x}", hasher.finalize()))
}
