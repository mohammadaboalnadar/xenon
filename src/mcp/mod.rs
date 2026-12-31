use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
	collections::HashSet,
	io::{self, BufRead, Write},
	path::PathBuf,
};

pub mod client;
pub mod resources;
pub mod tools;

pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

#[derive(Debug, Clone, Default)]
pub struct McpFilter {
	pub read_only: bool,
	pub allow_tools: Option<HashSet<String>>,
	pub disable_tools: HashSet<String>,
}

impl McpFilter {
	pub fn is_allowed(&self, tool_name: &str, is_read_only: bool) -> bool {
		if self.read_only && !is_read_only {
			return false;
		}
		if self.disable_tools.contains(tool_name) {
			return false;
		}
		if let Some(ref allow) = self.allow_tools {
			return allow.contains(tool_name);
		}
		true
	}
}

#[derive(Debug, Clone)]
pub struct McpServer {
	pub default_project: Option<PathBuf>,
	pub filter: McpFilter,
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
	#[allow(dead_code)]
	jsonrpc: Option<String>,
	id: Option<Value>,
	method: String,
	#[serde(default)]
	params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
	jsonrpc: &'static str,
	id: Value,
	#[serde(skip_serializing_if = "Option::is_none")]
	result: Option<Value>,
	#[serde(skip_serializing_if = "Option::is_none")]
	error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
	code: i32,
	message: String,
}

impl McpServer {
	pub fn new(default_project: Option<PathBuf>, filter: McpFilter) -> Self {
		Self {
			default_project,
			filter,
		}
	}

	/// Serves Model Context Protocol JSON-RPC 2.0 requests line-by-line over stdin/stdout.
	pub fn run_stdio(&self) -> Result<()> {
		let stdin = io::stdin();
		let stdout = io::stdout();
		let mut out = io::BufWriter::new(stdout.lock());

		for line_res in stdin.lock().lines() {
			let line = line_res?;
			let trimmed = line.trim();
			if trimmed.is_empty() {
				continue;
			}

			if let Some(response) = self.handle_line(trimmed) {
				serde_json::to_writer(&mut out, &response)?;
				out.write_all(b"\n")?;
				out.flush()?;
			}
		}

		Ok(())
	}

	/// Handles a single JSON-RPC 2.0 message string. Returns `None` for notifications (no `id`).
	pub fn handle_line(&self, line: &str) -> Option<Value> {
		let req: JsonRpcRequest = match serde_json::from_str(line) {
			Ok(r) => r,
			Err(err) => {
				return Some(
					serde_json::to_value(JsonRpcResponse {
						jsonrpc: "2.0",
						id: Value::Null,
						result: None,
						error: Some(JsonRpcError {
							code: -32700,
							message: format!("Parse error: {err}"),
						}),
					})
					.unwrap(),
				);
			}
		};

		// JSON-RPC notifications have no `id` and expect no reply
		let id = req.id?;

		let response = match self.dispatch(&req.method, &req.params) {
			Ok(result) => JsonRpcResponse {
				jsonrpc: "2.0",
				id,
				result: Some(result),
				error: None,
			},
			Err((code, message)) => JsonRpcResponse {
				jsonrpc: "2.0",
				id,
				result: None,
				error: Some(JsonRpcError { code, message }),
			},
		};

		Some(serde_json::to_value(response).unwrap())
	}

	fn dispatch(&self, method: &str, params: &Value) -> std::result::Result<Value, (i32, String)> {
		match method {
			"initialize" => {
				let requested = params
					.get("protocolVersion")
					.and_then(|v| v.as_str())
					.unwrap_or(MCP_PROTOCOL_VERSION);

				Ok(json!({
					"protocolVersion": requested,
					"capabilities": {
						"tools": { "listChanged": false },
						"resources": { "subscribe": false, "listChanged": false }
					},
					"serverInfo": {
						"name": "xenon",
						"version": env!("CARGO_PKG_VERSION")
					},
					"instructions": "Xenon is an agentic-first full-place Roblox Git sync, live Studio control, and Open Cloud CD server. Call xenon_status first to inspect workspace, plugin install, running sessions, and connected Studio clients. The Studio plugin runs quietly in the background with prompts disabled by default; call xenon_studio_ui(open=true) if the user wants to open the GUI or if you recommend showing it."
				}))
			}

			"ping" => Ok(json!({})),

			"tools/list" => Ok(json!({
				"tools": tools::list_filtered_tools(&self.filter)
			})),

			"tools/call" => {
				let tool_name = params
					.get("name")
					.and_then(|v| v.as_str())
					.ok_or_else(|| (-32602, "Missing required parameter 'name'".to_owned()))?;
				let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

				match tools::call_tool(tool_name, &args, self.default_project.as_deref(), &self.filter) {
					Ok(structured) => Ok(json!({
						"content": [{
							"type": "text",
							"text": serde_json::to_string_pretty(&structured).unwrap_or_else(|_| structured.to_string())
						}],
						"structuredContent": structured,
						"isError": false
					})),
					Err(err) => Ok(json!({
						"content": [{
							"type": "text",
							"text": err.to_string()
						}],
						"isError": true
					})),
				}
			}

			"resources/list" => Ok(json!({
				"resources": resources::list_resources()
			})),

			"resources/read" => {
				let uri = params
					.get("uri")
					.and_then(|v| v.as_str())
					.ok_or_else(|| (-32602, "Missing required parameter 'uri'".to_owned()))?;

				resources::read_resource(uri, self.default_project.as_deref()).map_err(|e| (-32603, e.to_string()))
			}

			_ => Err((-32601, format!("Method not found: {method}"))),
		}
	}
}
