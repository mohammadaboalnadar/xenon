use anyhow::Result;
use clap::Parser;
use colored::Colorize;
use std::path::PathBuf;

use crate::{mcp::tools, util, xenon_info};

/// Inspect Xenon project, Studio, running sessions, connected plugins, and pending prompts
#[derive(Parser)]
pub struct Status {
	/// Optional project path
	#[arg()]
	project: Option<PathBuf>,

	/// Session identifier
	#[arg(short, long)]
	session: Option<String>,

	/// Server host override
	#[arg(short = 'H', long)]
	host: Option<String>,

	/// Server port override
	#[arg(short = 'P', long)]
	port: Option<u16>,
}

impl Status {
	pub fn main(self) -> Result<()> {
		let status = tools::collect_full_status(self.project.as_deref(), self.session, self.host, self.port)?;

		if util::env_json() {
			println!("{}", serde_json::to_string_pretty(&status)?);
			return Ok(());
		}

		xenon_info!("Xenon {}", env!("CARGO_PKG_VERSION").bold());
		println!(
			"  Studio installed: {} | Running: {} | Plugin installed: {}",
			status["studioInstalled"], status["studioRunning"], status["pluginInstalled"]
		);
		if let Some(git) = status["git"].as_object() {
			println!(
				"  Git installed: {} (configured: {}, repo: {}, remote: {}) | GitHub CLI: {} (auth: {})",
				git.get("gitInstalled").unwrap_or(&serde_json::Value::Bool(false)),
				git.get("gitUserConfigured").unwrap_or(&serde_json::Value::Bool(false)),
				git.get("isGitRepo").unwrap_or(&serde_json::Value::Bool(false)),
				git.get("hasRemote").unwrap_or(&serde_json::Value::Bool(false)),
				git.get("ghInstalled").unwrap_or(&serde_json::Value::Bool(false)),
				git.get("ghAuthenticated").unwrap_or(&serde_json::Value::Bool(false)),
			);
		}

		if let Some(proj) = status["project"].as_object() {
			println!(
				"  Project: {} ({})",
				proj.get("name").and_then(|v| v.as_str()).unwrap_or("?").bold(),
				proj.get("path").and_then(|v| v.as_str()).unwrap_or("?")
			);
		} else {
			println!("  Project: none detected in current directory");
		}

		if let Some(live) = status["liveServer"].as_object() {
			let url = live.get("url").and_then(|v| v.as_str()).unwrap_or("?");
			let clients = live
				.get("status")
				.and_then(|s| s.get("connectedClients"))
				.and_then(|c| c.as_array())
				.map(|a| a.len())
				.unwrap_or(0);
			println!("  Live server: {} ({} connected Studio client(s))", url.bold(), clients);

			if let Some(list) = live
				.get("status")
				.and_then(|s| s.get("connectedClients"))
				.and_then(|c| c.as_array())
			{
				for client in list {
					let place = client.get("placeName").and_then(|v| v.as_str()).unwrap_or("?");
					let state = client.get("state").and_then(|v| v.as_str()).unwrap_or("?");
					let ui_open = client.get("uiOpen").and_then(|v| v.as_bool()).unwrap_or(false);
					println!("    - {} [state={}, uiOpen={}]", place.bold(), state, ui_open);
					if let Some(prompt) = client.get("pendingPrompt").filter(|v| !v.is_null()) {
						let msg = prompt
							.get("message")
							.and_then(|v| v.as_str())
							.unwrap_or("pending prompt");
						println!("      PENDING PROMPT: {}", msg.yellow().bold());
					}
					if let Some(reload) = client.get("reloadRequired").and_then(|v| v.as_str()) {
						println!("      RELOAD REQUIRED: {}", reload.yellow().bold());
					}
				}
			}
		} else {
			println!("  Live server: not running");
		}

		Ok(())
	}
}
