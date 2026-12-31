use actix_msgpack::MsgPackConfig;
use actix_web::{
	web::{self, Data},
	App, HttpServer, Responder,
};
use derive_from_one::FromOne;
use serde::{Deserialize, Serialize};
use std::{io::Result, net::TcpListener, sync::Arc};

use crate::{
	constants::MAX_PAYLOAD_SIZE,
	core::{changes::Changes, Core},
	project::ProjectDetails,
};

pub mod client_api;
pub mod control;
mod details;
mod exec;
mod home;
mod open;
mod read;
mod snapshot;
mod stop;
mod subscribe;
mod unsubscribe;

#[derive(Debug, Clone, Serialize, FromOne)]
pub enum Message {
	SyncChanges(SyncChanges),
	SyncbackChanges(SyncbackChanges),
	SyncDetails(SyncDetails),
	Rehydrate(Rehydrate),
	ReloadRequired(ReloadRequired),
	ResolvePrompt(ResolvePrompt),
	ForceSync(ForceSync),
	SetPluginConfig(SetPluginConfig),
	SetPluginUi(SetPluginUi),
	ExecuteCode(ExecuteCode),
	Disconnect(Disconnect),
}

impl Message {
	pub fn is_change(&self) -> bool {
		matches!(self, Message::SyncChanges(_) | Message::SyncbackChanges(_))
	}
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncChanges(pub Changes);

#[derive(Debug, Clone, Serialize)]
pub struct SyncbackChanges();

#[derive(Debug, Clone, Serialize)]
pub struct SyncDetails(pub ProjectDetails);

/// Tells Studio clients to re-run non-destructive ID hydration against the latest server snapshot.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rehydrate {
	pub reason: String,
}

/// Alerts Studio clients that a non-live-patchable asset (such as Terrain) changed on disk.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReloadRequired {
	pub reason: String,
	pub affected_paths: Vec<String>,
}

/// Remotely accepts or rejects a pending confirmation prompt inside the Studio plugin.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvePrompt {
	pub prompt_id: Option<String>,
	pub accept: bool,
}

/// Instructs the Studio plugin to fetch the latest snapshot and apply all differences without prompting.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForceSync {
	pub reason: String,
}

/// Remotely updates (or unsets when `value` is None) a Studio plugin configuration setting.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPluginConfig {
	pub setting: String,
	pub value: Option<serde_json::Value>,
	pub level: String,
}

/// Remotely opens or closes the Xenon Studio plugin UI widget (`main`, `settings`, or `help`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPluginUi {
	pub open: bool,
	pub widget: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecuteCode {
	pub code: String,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub request_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Disconnect {
	pub message: String,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AuthRequest {
	client_id: u32,
}

pub struct Server {
	core: Arc<Core>,
	host: String,
	port: u16,
}

impl Server {
	pub fn new(core: Arc<Core>, host: &str, port: u16) -> Self {
		Self {
			core,
			host: host.to_owned(),
			port,
		}
	}

	#[actix_web::main]
	pub async fn start(&self) -> Result<()> {
		let core = self.core.clone();

		HttpServer::new(move || configure_app(core.clone()))
			.backlog(0)
			.disable_signals()
			.bind((self.host.clone(), self.port))?
			.run()
			.await
	}

	/// Binds to an already-created `TcpListener` (useful for tests on ephemeral port `0`).
	pub async fn run_on_listener(core: Arc<Core>, listener: TcpListener) -> Result<()> {
		HttpServer::new(move || configure_app(core.clone()))
			.backlog(0)
			.disable_signals()
			.listen(listener)?
			.run()
			.await
	}

	async fn default_redirect() -> impl Responder {
		web::Redirect::to("/")
	}
}

pub fn configure_app(
	core: Arc<Core>,
) -> App<
	impl actix_web::dev::ServiceFactory<
		actix_web::dev::ServiceRequest,
		Config = (),
		Response = actix_web::dev::ServiceResponse,
		Error = actix_web::Error,
		InitError = (),
	>,
> {
	let mut msgpack_config = MsgPackConfig::default();
	msgpack_config.limit(MAX_PAYLOAD_SIZE);

	App::new()
		.app_data(Data::new(core))
		.app_data(msgpack_config)
		.service(details::main)
		.service(subscribe::main)
		.service(unsubscribe::main)
		.service(snapshot::main)
		.service(read::main)
		.service(exec::main)
		.service(open::main)
		.service(stop::main)
		.service(home::main)
		.service(client_api::report_status)
		.service(client_api::report_exec_result)
		.service(control::get_status)
		.service(control::approve_prompt)
		.service(control::force_sync)
		.service(control::rehydrate)
		.service(control::set_plugin_config)
		.service(control::set_plugin_ui)
		.service(control::exec_luau)
		.service(control::run_syncback)
		.service(control::rebuild_local)
		.default_service(web::to(Server::default_redirect))
}

pub fn is_port_free(host: &str, port: u16) -> bool {
	TcpListener::bind((host, port)).is_ok()
}

pub fn get_free_port(host: &str, port: u16) -> u16 {
	let mut port = port;

	while !is_port_free(host, port) {
		port += 1;

		if port == 65535 {
			break;
		}
	}

	port
}

pub fn format_address(host: &str, port: u16) -> String {
	format!("http://{host}:{port}")
}
