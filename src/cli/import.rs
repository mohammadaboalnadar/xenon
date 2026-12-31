use anyhow::{bail, Result};
use clap::Parser;
use colored::Colorize;
use rbx_dom_weak::Ustr;
use std::{fs, path::PathBuf};

use crate::{
	core::syncback::{syncback_from_place, SyncbackOptions},
	ext::PathExt,
	project::{Project, ProjectNode, PublishSettings, SyncbackSettings, VersionType},
	util, workspace, xenon_info,
};

/// Bootstrap a full-place Xenon Git repository from an existing .rbxl or .rbxlx file
#[derive(Parser)]
pub struct Import {
	/// Path to the existing .rbxl or .rbxlx place file
	#[arg()]
	place: PathBuf,

	/// Target directory for the new project (defaults to current directory or place stem)
	#[arg()]
	output: Option<PathBuf>,

	/// Project name (defaults to the place file stem)
	#[arg(short, long)]
	name: Option<String>,

	/// Roblox Universe (Experience) ID for Open Cloud publishing
	#[arg(long)]
	universe_id: Option<u64>,

	/// Roblox Place ID for Open Cloud publishing
	#[arg(long)]
	place_id: Option<u64>,

	/// Skip initializing a Git repository
	#[arg(long)]
	no_git: bool,

	/// Skip scaffolding .github/workflows/deploy.yml
	#[arg(long)]
	no_ci: bool,
}

impl Import {
	pub fn main(self) -> Result<()> {
		let place_path = self.place.resolve()?;
		if !place_path.exists() {
			bail!("Place file does not exist: {}", place_path.to_string().bold());
		}

		let project_name = self.name.unwrap_or_else(|| place_path.get_stem().to_owned());

		let output_dir = match self.output {
			Some(dir) => dir.resolve()?,
			None => std::env::current_dir()?.join(&project_name),
		};

		fs::create_dir_all(&output_dir)?;

		let project_path = output_dir.join("default.project.json");
		if project_path.exists() {
			bail!(
				"Project file already exists at {}. Use {} to sync changes into an existing project.",
				project_path.to_string().bold(),
				"xenon syncback".bold()
			);
		}

		let publish = if self.universe_id.is_some() || self.place_id.is_some() {
			Some(PublishSettings {
				universe_id: self.universe_id,
				place_id: self.place_id,
				default_version_type: VersionType::Saved,
			})
		} else {
			Some(PublishSettings::default())
		};

		let mut project = Project {
			name: project_name.clone(),
			node: ProjectNode {
				class_name: Some(Ustr::from("DataModel")),
				..ProjectNode::default()
			},
			host: None,
			port: None,
			game_id: self.universe_id,
			place_ids: self.place_id.into_iter().collect(),
			publish,
			ignore_globs: Vec::new(),
			sync_rules: Vec::new(),
			syncback: Some(SyncbackSettings::default()),
			legacy_scripts: None,
			path: project_path.clone(),
			workspace_dir: output_dir.clone(),
		};

		project.save(&project_path)?;

		if !util::env_json() {
			xenon_info!(
				"Importing {} into {}..",
				place_path.to_string().bold(),
				output_dir.to_string().bold()
			);
		}

		let report = syncback_from_place(
			&place_path,
			&mut project,
			SyncbackOptions {
				dry_run: false,
				create_missing_services: true,
			},
		)?;

		workspace::ensure_gitignore_entry(&output_dir, "/.xenon/")?;

		if !self.no_ci {
			workspace::write_deploy_workflow(&output_dir)?;
		}

		if !self.no_git {
			workspace::initialize_repo(&output_dir)?;
		}

		if util::env_json() {
			println!(
				"{}",
				serde_json::to_string_pretty(&serde_json::json!({
					"ok": true,
					"projectPath": project_path.display().to_string(),
					"addedFiles": report.added_files.len(),
					"addedServices": report.added_services
				}))?
			);
			return Ok(());
		}

		xenon_info!(
			"Imported {} files across {} services ({}).",
			report.added_files.len().to_string().green().bold(),
			report.added_services.len().to_string().bold(),
			report.added_services.join(", ")
		);
		xenon_info!(
			"Next step: run {} inside {} to build, launch Studio, and start two-way syncing.",
			"xenon dev".bold(),
			output_dir.to_string().bold()
		);

		Ok(())
	}
}
