use anyhow::{bail, Result};
use clap::{Parser, ValueEnum};
use colored::Colorize;
use std::{env, path::PathBuf};

use crate::{
	config::Config,
	core::Core,
	ext::PathExt,
	integration,
	open_cloud::{self, PublishRequest, DEFAULT_OPEN_CLOUD_BASE_URL},
	program::{Program, ProgramName},
	project::{self, Project, VersionType},
	util, xenon_error, xenon_info, xenon_warn,
};

#[derive(Clone, Copy, ValueEnum)]
enum CliVersionType {
	Saved,
	Published,
}

impl From<CliVersionType> for VersionType {
	fn from(val: CliVersionType) -> Self {
		match val {
			CliVersionType::Saved => VersionType::Saved,
			CliVersionType::Published => VersionType::Published,
		}
	}
}

/// Build the place from source and upload via Roblox Open Cloud Place Publishing API
#[derive(Parser)]
pub struct Publish {
	/// Project path
	#[arg()]
	project: Option<PathBuf>,

	/// Target Roblox Universe (Experience) ID (overrides project config)
	#[arg(long)]
	universe_id: Option<u64>,

	/// Target Roblox Place ID (overrides project config)
	#[arg(long)]
	place_id: Option<u64>,

	/// Upload mode: `saved` (default, does not push live) or `published` (pushes live to players)
	#[arg(long, value_enum)]
	version_type: Option<CliVersionType>,

	/// Roblox Open Cloud API key (defaults to ROBLOX_API_KEY env var)
	#[arg(long)]
	api_key: Option<String>,

	/// Fail immediately if asset/Ref audit detects unresolved Refs or local rbxasset:// URIs
	#[arg(long)]
	strict: bool,

	/// Skip running Asphalt asset sync before building
	#[arg(long)]
	skip_assets: bool,

	/// Custom Open Cloud API base URL (advanced / testing)
	#[arg(long, hide = true)]
	api_base_url: Option<String>,
}

impl Publish {
	pub fn main(self) -> Result<()> {
		let project_path = project::resolve(self.project.unwrap_or_default())?;

		if !project_path.exists() {
			bail!(
				"No project files found in {}",
				project_path.get_parent().to_string().bold()
			);
		}

		Config::load_workspace(project_path.get_parent());
		let config = Config::new();

		let project = Project::load(&project_path)?;

		if !project.is_place() {
			bail!("Only place projects (DataModel root) can be published to Roblox Open Cloud");
		}

		let universe_id = self
			.universe_id
			.or_else(|| project.effective_universe_id())
			.ok_or_else(|| {
				anyhow::anyhow!(
					"Missing Universe ID. Set `publish.universeId` in default.project.json or pass --universe-id"
				)
			})?;

		let place_id = self.place_id.or_else(|| project.effective_place_id()).ok_or_else(|| {
			anyhow::anyhow!("Missing Place ID. Set `publish.placeId` in default.project.json or pass --place-id")
		})?;

		let version_type: VersionType = self
			.version_type
			.map(Into::into)
			.or_else(|| project.publish.as_ref().map(|p| p.default_version_type))
			.unwrap_or(VersionType::Saved);

		let api_key = self
			.api_key
			.or_else(|| env::var("ROBLOX_API_KEY").ok())
			.or_else(|| env::var("XENON_API_KEY").ok())
			.ok_or_else(|| {
				anyhow::anyhow!(
					"Missing Roblox Open Cloud API key. Set ROBLOX_API_KEY environment variable or pass --api-key"
				)
			})?;

		let use_wally = config.use_wally || (config.detect_project && project.is_wally());
		let use_asphalt = !self.skip_assets && (config.use_asphalt || (config.detect_project && project.is_asphalt()));
		let use_ts = config.ts_mode || (config.detect_project && project.is_ts());

		if use_wally {
			integration::check_wally_packages(&project.workspace_dir);
		}

		if use_asphalt {
			integration::sync_asphalt_assets(&project.workspace_dir, None)?;
		}

		if use_ts {
			xenon_info!("Compiling TypeScript files..");
			let child = Program::new(ProgramName::Npx)
				.message("Failed to start roblox-ts")
				.current_dir(&project.workspace_dir)
				.arg("rbxtsc")
				.arg("build")
				.spawn()?;

			if let Some(mut child) = child {
				let status = child.wait()?;
				if !status.success() {
					bail!("roblox-ts compilation failed");
				}
			}
		}

		let core = Core::new(project, false)?;

		// Run pre-publish audit for dangling Refs and local rbxasset:// URIs
		let audit = core.audit_place();
		if audit.has_issues() {
			for diag in &audit.unresolved_refs {
				if self.strict {
					xenon_error!("Audit error: {}", diag.message);
				} else {
					xenon_warn!("Audit warning: {}", diag.message);
				}
			}
			for uri in &audit.local_asset_uris {
				let msg = format!("Local asset URI will not load on Roblox Cloud: {uri}");
				if self.strict {
					xenon_error!("Audit error: {}", msg);
				} else {
					xenon_warn!("Audit warning: {}", msg);
				}
			}
			if self.strict {
				bail!(
					"Publish aborted by --strict audit ({} unresolved refs, {} local asset URIs)",
					audit.unresolved_refs.len(),
					audit.local_asset_uris.len()
				);
			}
		}

		xenon_info!("Building binary place in memory..");
		let rbxl_bytes = core.build_to_vec()?;
		let size_kb = rbxl_bytes.len() as f64 / 1024.0;

		xenon_info!(
			"Uploading {:.1} KiB to Universe {} / Place {} (versionType={})..",
			size_kb,
			universe_id.to_string().bold(),
			place_id.to_string().bold(),
			version_type.as_open_cloud_str().bold()
		);

		let base_url = self.api_base_url.as_deref().unwrap_or(DEFAULT_OPEN_CLOUD_BASE_URL);

		let uploaded_bytes = rbxl_bytes.len();
		let response = open_cloud::publish_place(PublishRequest {
			base_url,
			universe_id,
			place_id,
			version_type,
			api_key: &api_key,
			rbxl_bytes,
		})?;

		if util::env_json() {
			println!(
				"{}",
				serde_json::to_string_pretty(&serde_json::json!({
					"ok": true,
					"universeId": universe_id,
					"placeId": place_id,
					"versionType": version_type.as_open_cloud_str(),
					"versionNumber": response.version_number,
					"uploadedBytes": uploaded_bytes
				}))?
			);
			return Ok(());
		}

		xenon_info!(
			"Successfully uploaded place version {} ({})!",
			response.version_number.to_string().bold(),
			version_type.as_open_cloud_str().bold()
		);

		Ok(())
	}
}
