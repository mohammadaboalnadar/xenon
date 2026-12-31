use anyhow::Result;
use clap::Parser;
use reqwest::{blocking::Client, header::CONTENT_TYPE};
use serde::Serialize;
use serde_json::json;
use std::{fs, path::Path};

use crate::{ext::PathExt, mcp::client::ControlClient, sessions, util, xenon_error, xenon_info};

/// Execute Luau code in Roblox Studio (requires running session)
#[derive(Parser)]
pub struct Exec {
	/// Luau code to execute (can be file path)
	#[arg()]
	code: String,

	/// Session identifier
	#[arg()]
	session: Option<String>,

	/// Focus Roblox Studio window when executing code
	#[arg(short, long)]
	focus: bool,

	/// Wait for Studio plugin to return captured logs, return values, and errors
	#[arg(short, long)]
	wait: bool,

	/// Timeout in milliseconds when waiting for execution output
	#[arg(long, default_value_t = 15000)]
	timeout_ms: u64,

	/// Server host name
	#[arg(short = 'H', long)]
	host: Option<String>,

	/// Server port
	#[arg(short = 'P', long)]
	port: Option<u16>,
}

impl Exec {
	pub fn main(self) -> Result<()> {
		let code = if let Some(path) = Path::new(&self.code)
			.resolve()
			.ok()
			.and_then(|path| path.exists().then_some(path))
		{
			fs::read_to_string(path)?
		} else {
			self.code
		};

		if self.wait || util::env_json() {
			let client = ControlClient::resolve(self.session, self.host, self.port)?;
			let result = client.post_json(
				"/control/exec",
				&json!({
					"code": code,
					"timeoutMs": self.timeout_ms
				}),
			)?;

			if util::env_json() {
				println!("{}", serde_json::to_string_pretty(&result)?);
			} else {
				if let Some(logs) = result.get("logs").and_then(|v| v.as_array()) {
					for line in logs {
						if let Some(s) = line.as_str() {
							println!("{s}");
						}
					}
				}
				if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
					if let Some(returns) = result.get("returns").and_then(|v| v.as_array()) {
						if !returns.is_empty() {
							xenon_info!("Returned: {}", serde_json::to_string(returns)?);
						}
					}
				} else {
					let err = result
						.get("error")
						.and_then(|v| v.as_str())
						.unwrap_or("Execution failed");
					xenon_error!("Studio execution failed: {}", err);
				}
			}

			return Ok(());
		}

		if let Some(session) = sessions::get(self.session, self.host, self.port)? {
			let address = session.get_address().or_else(|| {
				sessions::get_all()
					.unwrap_or_default()
					.into_iter()
					.find_map(|(_, session)| session.get_address())
			});

			if let Some(address) = address {
				let url = format!("{address}/exec");

				let body = rmp_serde::to_vec(&Request {
					code: code.to_owned(),
					focus: if cfg!(not(target_os = "windows")) {
						self.focus
					} else {
						false
					},
				})?;

				let response = Client::builder()
					.no_proxy()
					.build()?
					.post(url)
					.header(CONTENT_TYPE, "application/msgpack")
					.body(body)
					.send();

				match response {
					Ok(_) => xenon_info!("Code executed successfully!"),
					Err(err) => xenon_error!("Code execution failed: {}", err),
				}

				#[cfg(target_os = "windows")]
				if self.focus {
					crate::studio::focus(None)?;
				}
			} else {
				xenon_error!("Code execution failed: running session does not have an address");
			}
		} else {
			xenon_error!("Code execution failed: no running session was found");
		}

		Ok(())
	}
}

#[derive(Serialize)]
struct Request {
	code: String,
	focus: bool,
}
