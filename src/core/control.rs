use crossbeam_channel::{bounded, Sender};
use serde::{Deserialize, Serialize};
use std::{
	collections::HashMap,
	sync::Mutex,
	time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

use crate::lock;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPromptInfo {
	pub id: String,
	pub kind: String,
	pub message: String,
	#[serde(default)]
	pub additions: usize,
	#[serde(default)]
	pub updates: usize,
	#[serde(default)]
	pub removals: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientStatusReport {
	pub client_id: u32,
	#[serde(default)]
	pub place_name: String,
	#[serde(default)]
	pub is_file: bool,
	#[serde(default)]
	pub place_id: u64,
	#[serde(default)]
	pub game_id: u64,
	#[serde(default)]
	pub state: String,
	#[serde(default)]
	pub ui_open: bool,
	#[serde(default)]
	pub pending_prompt: Option<PendingPromptInfo>,
	#[serde(default)]
	pub reload_required: Option<String>,
	#[serde(default)]
	pub plugin_config: serde_json::Value,
	#[serde(default)]
	pub last_sync_unix: u64,
	#[serde(default)]
	pub last_sync_kind: String,
	#[serde(default)]
	pub updated_at_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecResult {
	pub request_id: String,
	pub ok: bool,
	#[serde(default)]
	pub returns: Vec<String>,
	#[serde(default)]
	pub logs: Vec<String>,
	#[serde(default)]
	pub error: Option<String>,
}

/// Shared runtime control state for connected Studio clients and synchronous Luau execution calls.
pub struct ControlState {
	clients: Mutex<HashMap<u32, ClientStatusReport>>,
	pending_execs: Mutex<HashMap<String, Sender<ExecResult>>>,
}

impl ControlState {
	pub fn new() -> Self {
		Self {
			clients: Mutex::new(HashMap::new()),
			pending_execs: Mutex::new(HashMap::new()),
		}
	}

	pub fn register_client(&self, client_id: u32, name: &str) {
		let mut clients = lock!(self.clients);
		clients.entry(client_id).or_insert_with(|| ClientStatusReport {
			client_id,
			place_name: name.to_owned(),
			is_file: name.contains(".rbxl"),
			place_id: 0,
			game_id: 0,
			state: "Connected".to_owned(),
			ui_open: false,
			pending_prompt: None,
			reload_required: None,
			plugin_config: serde_json::Value::Null,
			last_sync_unix: now_unix(),
			last_sync_kind: "Initial".to_owned(),
			updated_at_unix: now_unix(),
		});
	}

	pub fn remove_client(&self, client_id: u32) {
		lock!(self.clients).remove(&client_id);
	}

	pub fn update_client_status(&self, mut status: ClientStatusReport) {
		status.updated_at_unix = now_unix();
		lock!(self.clients).insert(status.client_id, status);
	}

	pub fn list_clients(&self) -> Vec<ClientStatusReport> {
		let mut list: Vec<ClientStatusReport> = lock!(self.clients).values().cloned().collect();
		list.sort_by_key(|c| c.client_id);
		list
	}

	/// Registers a pending synchronous Luau execution request and returns `(request_id, receiver)`.
	pub fn begin_exec(&self) -> (String, crossbeam_channel::Receiver<ExecResult>) {
		let request_id = Uuid::new_v4().to_string();
		let (tx, rx) = bounded(1);
		lock!(self.pending_execs).insert(request_id.clone(), tx);
		(request_id, rx)
	}

	/// Completes a pending synchronous Luau execution request with the result posted by Studio.
	pub fn complete_exec(&self, result: ExecResult) -> bool {
		if let Some(tx) = lock!(self.pending_execs).remove(&result.request_id) {
			let _ = tx.send(result);
			true
		} else {
			false
		}
	}

	/// Waits for a pending execution result up to `timeout`, cleaning up the entry on timeout.
	pub fn wait_exec(
		&self,
		request_id: &str,
		rx: crossbeam_channel::Receiver<ExecResult>,
		timeout: Duration,
	) -> Option<ExecResult> {
		match rx.recv_timeout(timeout) {
			Ok(res) => Some(res),
			Err(_) => {
				lock!(self.pending_execs).remove(request_id);
				None
			}
		}
	}
}

fn now_unix() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|d| d.as_secs())
		.unwrap_or(0)
}
