use anyhow::Result;
use clap::Parser;
use serde_json::json;
use std::path::PathBuf;

use crate::{config::Config, ext::PathExt, studio, util, xenon_info};

/// Launch a new Roblox Studio instance
#[derive(Parser)]
pub struct Studio {
	/// Path to place or model to open (omit to open Roblox Studio to the Start Page)
	#[arg()]
	path: Option<PathBuf>,

	/// Do not launch a new window if Roblox Studio is already running
	#[arg(short, long)]
	check: bool,
}

impl Studio {
	pub fn main(mut self) -> Result<()> {
		if self.check && studio::is_running(None)? {
			if util::env_json() {
				println!(
					"{}",
					serde_json::to_string_pretty(&json!({
						"ok": true,
						"alreadyRunning": true,
						"launched": null
					}))?
				);
			} else {
				xenon_info!("Roblox Studio is already running!");
			}
			return Ok(());
		}

		if let Some(path) = self.path.as_ref() {
			if Config::new().smart_paths && !path.exists() {
				let rbxl = path.with_file_name(path.get_name().to_owned() + ".rbxl");
				let rbxlx = path.with_file_name(path.get_name().to_owned() + ".rbxlx");

				if rbxl.exists() {
					self.path = Some(rbxl);
				} else if rbxlx.exists() {
					self.path = Some(rbxlx)
				}
			}
		}

		if !util::env_json() {
			xenon_info!("Launching Roblox Studio..");
		}

		let launched = self.path.as_ref().map(|p| p.display().to_string());
		studio::launch(self.path)?;

		if util::env_json() {
			println!(
				"{}",
				serde_json::to_string_pretty(&json!({
					"ok": true,
					"alreadyRunning": false,
					"launched": launched.unwrap_or_else(|| "startPage".to_owned())
				}))?
			);
		}

		Ok(())
	}
}
