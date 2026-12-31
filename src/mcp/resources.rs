use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::{fs, path::Path};

use super::tools;
use crate::project;

pub fn list_resources() -> Value {
	json!([
		{
			"uri": "xenon://status",
			"name": "Xenon Live Status",
			"description": "Live status of Xenon CLI, active sessions, Roblox Studio process, connected Studio plugin clients, pending prompts, and Open Cloud readiness.",
			"mimeType": "application/json"
		},
		{
			"uri": "xenon://project",
			"name": "Xenon Project Configuration",
			"description": "Contents of the active default.project.json file.",
			"mimeType": "application/json"
		},
		{
			"uri": "xenon://audit",
			"name": "Xenon Place Audit",
			"description": "Diagnostics for dangling cross-file Refs and local rbxasset:// asset URIs.",
			"mimeType": "application/json"
		},
		{
			"uri": "xenon://sourcemap",
			"name": "Xenon Sourcemap",
			"description": "Full instance tree sourcemap JSON.",
			"mimeType": "application/json"
		}
	])
}

pub fn read_resource(uri: &str, default_project: Option<&Path>) -> Result<Value> {
	let text = match uri {
		"xenon://status" => {
			let status = tools::collect_full_status(default_project, None, None, None)?;
			serde_json::to_string_pretty(&status)?
		}
		"xenon://project" => {
			let path = project::resolve(default_project.map(|p| p.to_path_buf()).unwrap_or_default())?;
			if !path.exists() {
				bail!("No project file found at {}", path.display());
			}
			fs::read_to_string(&path)?
		}
		"xenon://audit" => {
			let audit = tools::run_audit_json(default_project)?;
			serde_json::to_string_pretty(&audit)?
		}
		"xenon://sourcemap" => {
			let sm = tools::run_sourcemap_json(default_project, false)?;
			serde_json::to_string_pretty(&sm)?
		}
		_ => bail!("Unknown Xenon MCP resource URI: {uri}"),
	};

	Ok(json!({
		"contents": [{
			"uri": uri,
			"mimeType": "application/json",
			"text": text
		}]
	}))
}
