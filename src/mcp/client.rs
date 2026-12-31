use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

use crate::{
	server::control::{ControlRebuildResponse, ControlSyncbackResponse, ServerControlStatus},
	sessions,
};

/// Lightweight HTTP client for communicating with a running `xenon dev` / `xenon serve`
/// instance over its local `/control/*` endpoints (always bypasses HTTP proxies on loopback).
pub struct ControlClient {
	base_url: String,
	http: Client,
}

impl ControlClient {
	/// Connects to a specific address (e.g. `http://localhost:8000`) or resolves the active
	/// running session from `~/.xenon/sessions.toml`.
	pub fn resolve(session: Option<String>, host: Option<String>, port: Option<u16>) -> Result<Self> {
		let address = if let (Some(h), Some(p)) = (host.as_ref(), port) {
			format!("http://{h}:{p}")
		} else if let Some(sess) = sessions::get(session, host, port)? {
			sess.get_address()
				.or_else(|| {
					sessions::get_all()
						.unwrap_or_default()
						.into_values()
						.find_map(|s| s.get_address())
				})
				.ok_or_else(|| anyhow::anyhow!("Active Xenon session has no HTTP server address"))?
		} else if let Some(addr) = sessions::get_all()
			.unwrap_or_default()
			.into_values()
			.find_map(|s| s.get_address())
		{
			addr
		} else {
			bail!("No active Xenon dev/serve session found. Start one with `xenon dev` or `xenon_session_start`.");
		};

		Self::new(address)
	}

	pub fn new(base_url: String) -> Result<Self> {
		let http = Client::builder()
			.no_proxy()
			.timeout(Duration::from_secs(130))
			.build()
			.context("Failed to create local Xenon control HTTP client")?;

		Ok(Self {
			base_url: base_url.trim_end_matches('/').to_owned(),
			http,
		})
	}

	pub fn base_url(&self) -> &str {
		&self.base_url
	}

	pub fn status(&self) -> Result<ServerControlStatus> {
		let url = format!("{}/control/status", self.base_url);
		let resp = self
			.http
			.get(&url)
			.send()
			.with_context(|| format!("Failed to reach Xenon server at {url}"))?;

		if !resp.status().is_success() {
			bail!(
				"GET /control/status failed ({}): {}",
				resp.status(),
				resp.text().unwrap_or_default()
			);
		}

		Ok(resp.json()?)
	}

	pub fn post_json<B: Serialize>(&self, path: &str, body: &B) -> Result<Value> {
		let url = format!("{}{path}", self.base_url);
		let resp = self
			.http
			.post(&url)
			.json(body)
			.send()
			.with_context(|| format!("Failed to reach Xenon server at {url}"))?;

		let status = resp.status();
		let text = resp.text().unwrap_or_default();
		let parsed: Value = serde_json::from_str(&text).unwrap_or_else(|_| serde_json::json!({ "raw": text }));

		if !status.is_success() {
			let err_msg = parsed.get("error").and_then(|v| v.as_str()).unwrap_or(&text);
			bail!("POST {path} failed (HTTP {}): {}", status.as_u16(), err_msg);
		}

		Ok(parsed)
	}

	pub fn syncback(&self, place_path: Option<&str>) -> Result<ControlSyncbackResponse> {
		let val = self.post_json("/control/syncback", &serde_json::json!({ "placePath": place_path }))?;
		Ok(serde_json::from_value(val)?)
	}

	pub fn rebuild(&self) -> Result<ControlRebuildResponse> {
		let val = self.post_json("/control/rebuild", &serde_json::json!({}))?;
		Ok(serde_json::from_value(val)?)
	}

	pub fn stop(&self) -> Result<()> {
		let url = format!("{}/stop", self.base_url);
		let _ = self.http.post(&url).send();
		Ok(())
	}
}
