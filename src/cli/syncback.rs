use anyhow::{bail, Result};
use clap::Parser;
use colored::Colorize;
use std::path::PathBuf;

use crate::{
	config::Config,
	core::syncback::{syncback_from_place, SyncbackOptions},
	ext::PathExt,
	project::{self, Project},
	util, xenon_info,
};

/// Losslessly syncback a Roblox place (.rbxl / .rbxlx) into the Git source tree
#[derive(Parser)]
pub struct Syncback {
	/// Path to source .rbxl or .rbxlx file (defaults to .xenon/<project>.rbxl)
	#[arg()]
	place: Option<PathBuf>,

	/// Project file path
	#[arg(short, long)]
	project: Option<PathBuf>,

	/// Preview file changes without modifying disk
	#[arg(long)]
	dry_run: bool,

	/// Do not auto-add newly discovered DataModel services to default.project.json
	#[arg(long)]
	no_new_services: bool,
}

impl Syncback {
	pub fn main(self) -> Result<()> {
		let project_path = project::resolve(self.project.unwrap_or_default())?;

		if !project_path.exists() {
			bail!(
				"No project files found in {}",
				project_path.get_parent().to_string().bold()
			);
		}

		Config::load_workspace(project_path.get_parent());
		let mut project = Project::load(&project_path)?;

		let place_path = match self.place {
			Some(p) => p.resolve()?,
			None => project.managed_local_place_path(),
		};

		if !place_path.exists() {
			bail!(
				"Place file not found: {}. Pass a .rbxl/.rbxlx path or run {} first.",
				place_path.to_string().bold(),
				"xenon dev".bold()
			);
		}

		let report = syncback_from_place(
			&place_path,
			&mut project,
			SyncbackOptions {
				dry_run: self.dry_run,
				create_missing_services: !self.no_new_services,
			},
		)?;

		if util::env_json() {
			println!(
				"{}",
				serde_json::to_string_pretty(&serde_json::json!({
					"ok": true,
					"dryRun": self.dry_run,
					"place": place_path.display().to_string(),
					"addedFiles": report.added_files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
					"modifiedFiles": report.modified_files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
					"removedFiles": report.removed_files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
					"addedServices": report.added_services,
					"unchangedFiles": report.unchanged_files
				}))?
			);
			return Ok(());
		}

		let prefix = if self.dry_run { "[dry-run] " } else { "" };

		if report.is_empty() {
			xenon_info!(
				"{}Source tree is already up to date ({} unchanged files).",
				prefix,
				report.unchanged_files
			);
		} else {
			xenon_info!(
				"{}Synced {}: {} added, {} modified, {} removed ({} unchanged).",
				prefix,
				place_path.get_name().bold(),
				report.added_files.len().to_string().green().bold(),
				report.modified_files.len().to_string().blue().bold(),
				report.removed_files.len().to_string().red().bold(),
				report.unchanged_files
			);

			if !report.added_services.is_empty() {
				xenon_info!(
					"{}Discovered and registered services: {}",
					prefix,
					report.added_services.join(", ").bold()
				);
			}

			if self.dry_run {
				for p in &report.added_files {
					println!("  + {}", p.display());
				}
				for p in &report.modified_files {
					println!("  ~ {}", p.display());
				}
				for p in &report.removed_files {
					println!("  - {}", p.display());
				}
			}
		}

		Ok(())
	}
}
