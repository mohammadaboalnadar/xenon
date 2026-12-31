use actix_web::{get, post, web, HttpResponse, Responder};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc, time::Duration};

use crate::{
	core::{
		control::{ClientStatusReport, ExecResult},
		syncback, Core,
	},
	server, studio,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerControlStatus {
	pub version: String,
	pub project_name: String,
	pub project_path: String,
	pub workspace_dir: String,
	pub is_place: bool,
	pub is_managed_local: bool,
	pub managed_place_path: String,
	pub studio_running: bool,
	pub connected_clients: Vec<ClientStatusReport>,
	pub unresolved_refs: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveRequest {
	pub prompt_id: Option<String>,
	pub accept: bool,
	pub client_id: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForceSyncRequest {
	pub reason: Option<String>,
	pub client_id: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RehydrateRequest {
	pub reason: Option<String>,
	pub client_id: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginConfigRequest {
	pub setting: String,
	pub value: Option<serde_json::Value>,
	pub level: Option<String>,
	pub client_id: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUiRequest {
	pub open: bool,
	pub widget: Option<String>,
	pub client_id: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlExecRequest {
	pub code: String,
	pub timeout_ms: Option<u64>,
	pub client_id: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlSyncbackRequest {
	pub place_path: Option<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlSyncbackResponse {
	pub added_files: Vec<String>,
	pub modified_files: Vec<String>,
	pub removed_files: Vec<String>,
	pub added_services: Vec<String>,
	pub unchanged_files: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlRebuildResponse {
	pub output_path: String,
	pub bytes: usize,
}

#[get("/control/status")]
pub async fn get_status(core: web::Data<Arc<Core>>) -> impl Responder {
	let (project_name, project_path, workspace_dir, is_place, managed_place_path) = {
		let proj = core.project();
		(
			proj.name.clone(),
			proj.path.display().to_string(),
			proj.workspace_dir.display().to_string(),
			proj.is_place(),
			proj.managed_local_place_path().display().to_string(),
		)
	};

	let studio_running = studio::is_running(None).unwrap_or(false);
	let connected_clients = core.control().list_clients();
	let unresolved_refs = core.ref_diagnostics().len();

	HttpResponse::Ok().json(ServerControlStatus {
		version: env!("CARGO_PKG_VERSION").to_owned(),
		project_name,
		project_path,
		workspace_dir,
		is_place,
		is_managed_local: core.is_managed_local(),
		managed_place_path,
		studio_running,
		connected_clients,
		unresolved_refs,
	})
}

#[post("/control/approve")]
pub async fn approve_prompt(body: web::Json<ApproveRequest>, core: web::Data<Arc<Core>>) -> impl Responder {
	let clients = core.control().list_clients();
	if clients.is_empty() {
		return HttpResponse::Conflict().json(serde_json::json!({
			"ok": false,
			"error": "No Roblox Studio plugin client is connected"
		}));
	}

	let msg = server::ResolvePrompt {
		prompt_id: body.prompt_id.clone(),
		accept: body.accept,
	};

	match core.queue().push(msg, body.client_id) {
		Ok(()) => HttpResponse::Ok().json(serde_json::json!({
			"ok": true,
			"accept": body.accept,
			"notifiedClients": clients.len()
		})),
		Err(err) => HttpResponse::BadRequest().json(serde_json::json!({
			"ok": false,
			"error": err.to_string()
		})),
	}
}

#[post("/control/force-sync")]
pub async fn force_sync(body: web::Json<ForceSyncRequest>, core: web::Data<Arc<Core>>) -> impl Responder {
	let clients = core.control().list_clients();
	if clients.is_empty() {
		return HttpResponse::Conflict().json(serde_json::json!({
			"ok": false,
			"error": "No Roblox Studio plugin client is connected"
		}));
	}

	let msg = server::ForceSync {
		reason: body
			.reason
			.clone()
			.unwrap_or_else(|| "Force sync requested via control API".to_owned()),
	};

	match core.queue().push(msg, body.client_id) {
		Ok(()) => HttpResponse::Ok().json(serde_json::json!({
			"ok": true,
			"notifiedClients": clients.len()
		})),
		Err(err) => HttpResponse::BadRequest().json(serde_json::json!({
			"ok": false,
			"error": err.to_string()
		})),
	}
}

#[post("/control/rehydrate")]
pub async fn rehydrate(body: web::Json<RehydrateRequest>, core: web::Data<Arc<Core>>) -> impl Responder {
	let msg = server::Rehydrate {
		reason: body
			.reason
			.clone()
			.unwrap_or_else(|| "Manual rehydrate requested via control API".to_owned()),
	};

	match core.queue().push(msg, body.client_id) {
		Ok(()) => HttpResponse::Ok().json(serde_json::json!({ "ok": true })),
		Err(err) => HttpResponse::BadRequest().json(serde_json::json!({
			"ok": false,
			"error": err.to_string()
		})),
	}
}

#[post("/control/plugin-config")]
pub async fn set_plugin_config(body: web::Json<PluginConfigRequest>, core: web::Data<Arc<Core>>) -> impl Responder {
	let clients = core.control().list_clients();
	if clients.is_empty() {
		return HttpResponse::Conflict().json(serde_json::json!({
			"ok": false,
			"error": "No Roblox Studio plugin client is connected"
		}));
	}

	let msg = server::SetPluginConfig {
		setting: body.setting.clone(),
		value: body.value.clone(),
		level: body.level.clone().unwrap_or_else(|| "Global".to_owned()),
	};

	match core.queue().push(msg, body.client_id) {
		Ok(()) => HttpResponse::Ok().json(serde_json::json!({
			"ok": true,
			"setting": body.setting,
			"level": body.level.clone().unwrap_or_else(|| "Global".to_owned())
		})),
		Err(err) => HttpResponse::BadRequest().json(serde_json::json!({
			"ok": false,
			"error": err.to_string()
		})),
	}
}

#[post("/control/plugin-ui")]
pub async fn set_plugin_ui(body: web::Json<PluginUiRequest>, core: web::Data<Arc<Core>>) -> impl Responder {
	let clients = core.control().list_clients();
	if clients.is_empty() {
		return HttpResponse::Conflict().json(serde_json::json!({
			"ok": false,
			"error": "No Roblox Studio plugin client is connected"
		}));
	}

	let msg = server::SetPluginUi {
		open: body.open,
		widget: body.widget.clone().unwrap_or_else(|| "main".to_owned()),
	};

	match core.queue().push(msg, body.client_id) {
		Ok(()) => HttpResponse::Ok().json(serde_json::json!({
			"ok": true,
			"open": body.open,
			"widget": body.widget.clone().unwrap_or_else(|| "main".to_owned())
		})),
		Err(err) => HttpResponse::BadRequest().json(serde_json::json!({
			"ok": false,
			"error": err.to_string()
		})),
	}
}

#[post("/control/exec")]
pub async fn exec_luau(body: web::Json<ControlExecRequest>, core: web::Data<Arc<Core>>) -> impl Responder {
	let clients = core.control().list_clients();
	if clients.is_empty() {
		return HttpResponse::Conflict().json(serde_json::json!({
			"ok": false,
			"error": "No Roblox Studio plugin client is connected"
		}));
	}

	let target_client = body.client_id.or_else(|| clients.first().map(|c| c.client_id));
	let (request_id, rx) = core.control().begin_exec();

	let msg = server::ExecuteCode {
		code: body.code.clone(),
		request_id: Some(request_id.clone()),
	};

	if let Err(err) = core.queue().push(msg, target_client) {
		return HttpResponse::BadRequest().json(serde_json::json!({
			"ok": false,
			"error": err.to_string()
		}));
	}

	let timeout = Duration::from_millis(body.timeout_ms.unwrap_or(15_000).clamp(500, 120_000));
	let core_clone = core.get_ref().clone();
	let req_id_clone = request_id.clone();

	let result = web::block(move || core_clone.control().wait_exec(&req_id_clone, rx, timeout))
		.await
		.ok()
		.flatten();

	match result {
		Some(exec_res) => HttpResponse::Ok().json(exec_res),
		None => HttpResponse::GatewayTimeout().json(ExecResult {
			request_id,
			ok: false,
			returns: Vec::new(),
			logs: Vec::new(),
			error: Some(format!(
				"Timed out after {}ms waiting for Studio plugin to return execution result",
				timeout.as_millis()
			)),
		}),
	}
}

#[post("/control/syncback")]
pub async fn run_syncback(body: web::Json<ControlSyncbackRequest>, core: web::Data<Arc<Core>>) -> impl Responder {
	let place_path = body
		.place_path
		.clone()
		.unwrap_or_else(|| core.project().managed_local_place_path());

	let core_clone = core.get_ref().clone();
	let res = web::block(move || syncback::syncback_into_core(&place_path, &core_clone)).await;

	match res {
		Ok(Ok(report)) => HttpResponse::Ok().json(ControlSyncbackResponse {
			added_files: report.added_files.iter().map(|p| p.display().to_string()).collect(),
			modified_files: report.modified_files.iter().map(|p| p.display().to_string()).collect(),
			removed_files: report.removed_files.iter().map(|p| p.display().to_string()).collect(),
			added_services: report.added_services,
			unchanged_files: report.unchanged_files,
		}),
		Ok(Err(err)) => HttpResponse::BadRequest().json(serde_json::json!({
			"ok": false,
			"error": err.to_string()
		})),
		Err(err) => HttpResponse::InternalServerError().json(serde_json::json!({
			"ok": false,
			"error": err.to_string()
		})),
	}
}

#[post("/control/rebuild")]
pub async fn rebuild_local(core: web::Data<Arc<Core>>) -> impl Responder {
	let output_path = core.project().managed_local_place_path();
	let out_clone = output_path.clone();
	let core_clone = core.get_ref().clone();

	let res = web::block(move || -> anyhow::Result<usize> {
		let bytes = core_clone.build_to_vec()?;
		if let Some(parent) = out_clone.parent() {
			std::fs::create_dir_all(parent)?;
		}
		std::fs::write(&out_clone, &bytes)?;
		Ok(bytes.len())
	})
	.await;

	match res {
		Ok(Ok(bytes)) => HttpResponse::Ok().json(ControlRebuildResponse {
			output_path: output_path.display().to_string(),
			bytes,
		}),
		Ok(Err(err)) => HttpResponse::InternalServerError().json(serde_json::json!({
			"ok": false,
			"error": err.to_string()
		})),
		Err(err) => HttpResponse::InternalServerError().json(serde_json::json!({
			"ok": false,
			"error": err.to_string()
		})),
	}
}
