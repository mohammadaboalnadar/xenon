use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::json;

use crate::{mcp::client::ControlClient, util, xenon_info};

/// Headless control commands for a running Xenon server and connected Roblox Studio plugin
#[derive(Parser)]
pub struct Control {
	#[command(subcommand)]
	action: ControlAction,

	/// Session identifier
	#[arg(short, long, global = true)]
	session: Option<String>,

	/// Server host override
	#[arg(short = 'H', long, global = true)]
	host: Option<String>,

	/// Server port override
	#[arg(short = 'P', long, global = true)]
	port: Option<u16>,

	/// Target a specific connected Studio client ID
	#[arg(long, global = true)]
	client_id: Option<u32>,
}

#[derive(Subcommand)]
enum ControlAction {
	/// Approve a pending Studio confirmation prompt
	Approve {
		#[arg(long)]
		prompt_id: Option<String>,
	},
	/// Reject a pending Studio confirmation prompt
	Reject {
		#[arg(long)]
		prompt_id: Option<String>,
	},
	/// Force an immediate full sync from disk to Studio bypassing confirmation prompts
	ForceSync {
		#[arg(long)]
		reason: Option<String>,
	},
	/// Trigger non-destructive ID rehydration in Studio
	Rehydrate {
		#[arg(long)]
		reason: Option<String>,
	},
	/// Update (or unset) a Studio plugin setting remotely
	PluginConfig {
		setting: String,
		/// JSON or string value (omit to unset at the selected level)
		value: Option<String>,
		#[arg(long, default_value = "Global")]
		level: String,
	},
	/// Open or close the Studio plugin UI widget (`main`, `settings`, or `help`)
	Ui {
		/// `open` or `close`
		#[arg(value_parser = ["open", "close"])]
		mode: String,
		#[arg(long, default_value = "main")]
		widget: String,
	},
	/// Rebuild `.xenon/<project>.rbxl` on the running server
	Rebuild,
}

impl Control {
	pub fn main(self) -> Result<()> {
		let client = ControlClient::resolve(self.session, self.host, self.port)?;

		let response = match self.action {
			ControlAction::Approve { prompt_id } => client.post_json(
				"/control/approve",
				&json!({ "promptId": prompt_id, "accept": true, "clientId": self.client_id }),
			)?,
			ControlAction::Reject { prompt_id } => client.post_json(
				"/control/approve",
				&json!({ "promptId": prompt_id, "accept": false, "clientId": self.client_id }),
			)?,
			ControlAction::ForceSync { reason } => client.post_json(
				"/control/force-sync",
				&json!({ "reason": reason, "clientId": self.client_id }),
			)?,
			ControlAction::Rehydrate { reason } => client.post_json(
				"/control/rehydrate",
				&json!({ "reason": reason, "clientId": self.client_id }),
			)?,
			ControlAction::PluginConfig { setting, value, level } => {
				let parsed_value = value.map(|raw| {
					serde_json::from_str::<serde_json::Value>(&raw).unwrap_or(serde_json::Value::String(raw))
				});
				client.post_json(
					"/control/plugin-config",
					&json!({
						"setting": setting,
						"value": parsed_value,
						"level": level,
						"clientId": self.client_id
					}),
				)?
			}
			ControlAction::Ui { mode, widget } => client.post_json(
				"/control/plugin-ui",
				&json!({
					"open": mode == "open",
					"widget": widget,
					"clientId": self.client_id
				}),
			)?,
			ControlAction::Rebuild => serde_json::to_value(client.rebuild()?)?,
		};

		if util::env_json() {
			println!("{}", serde_json::to_string_pretty(&response)?);
		} else {
			xenon_info!("{}", serde_json::to_string(&response)?);
		}

		Ok(())
	}
}
