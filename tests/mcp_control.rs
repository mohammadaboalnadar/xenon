use reqwest::{blocking::Client, header::CONTENT_TYPE};
use serde_json::{json, Value};
use std::{
	collections::HashSet,
	fs,
	net::TcpListener,
	path::{Path, PathBuf},
	sync::Arc,
	thread,
	time::Duration,
};
use uuid::Uuid;
use xenon::{
	core::{
		control::{ClientStatusReport, ExecResult, PendingPromptInfo},
		Core,
	},
	mcp::{McpFilter, McpServer},
	project::Project,
	server::Server,
};

fn temp_dir(prefix: &str) -> PathBuf {
	let dir = std::env::temp_dir().join(format!("xenon_mcp_{prefix}_{}", Uuid::new_v4()));
	fs::create_dir_all(&dir).unwrap();
	dir
}

fn create_test_project(dir: &Path) -> PathBuf {
	fs::create_dir_all(dir.join("src/Workspace")).unwrap();
	fs::create_dir_all(dir.join("src/ServerScriptService")).unwrap();
	let project_path = dir.join("default.project.json");
	fs::write(
		&project_path,
		r#"{
  "name": "McpTestPlace",
  "tree": {
    "$className": "DataModel",
    "Workspace": { "$path": "src/Workspace" },
    "ServerScriptService": { "$path": "src/ServerScriptService" }
  }
}"#,
	)
	.unwrap();
	fs::write(
		dir.join("src/ServerScriptService/Hello.server.luau"),
		"print('hello from xenon')\n",
	)
	.unwrap();
	project_path
}

fn start_test_server(core: Arc<Core>) -> u16 {
	let listener = TcpListener::bind("127.0.0.1:0").unwrap();
	let port = listener.local_addr().unwrap().port();

	thread::spawn(move || {
		let sys = actix_web::rt::System::new();
		sys.block_on(async move {
			Server::run_on_listener(core, listener).await.unwrap();
		});
	});

	thread::sleep(Duration::from_millis(80));
	port
}

fn msgpack_post(http: &Client, url: &str, payload: &impl serde::Serialize) -> reqwest::blocking::Response {
	let bytes = rmp_serde::to_vec_named(payload).unwrap();
	http.post(url)
		.header(CONTENT_TYPE, "application/msgpack")
		.body(bytes)
		.send()
		.unwrap()
}

#[test]
fn mcp_protocol_initialize_filtering_and_resources() {
	let dir = temp_dir("proto");
	let project_path = create_test_project(&dir);

	// 1. Default server exposes all 22 tools with annotations
	let server = McpServer::new(Some(project_path.clone()), McpFilter::default());
	let init_resp = server
		.handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#)
		.unwrap();
	assert_eq!(init_resp["result"]["serverInfo"]["name"], "xenon");
	assert_eq!(init_resp["result"]["protocolVersion"], "2025-03-26");

	// Notification (no id) returns None
	assert!(server
		.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
		.is_none());

	let list_resp = server
		.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#)
		.unwrap();
	let tools = list_resp["result"]["tools"].as_array().unwrap();
	assert_eq!(tools.len(), 22, "Expected all 22 granular MCP tools");
	assert!(tools.iter().all(|t| t["annotations"]["readOnlyHint"].is_boolean()));

	// 2. Read-only filter exposes only read-only tools and blocks mutating tools
	let ro_server = McpServer::new(
		Some(project_path.clone()),
		McpFilter {
			read_only: true,
			..Default::default()
		},
	);
	let ro_list = ro_server
		.handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}"#)
		.unwrap();
	let ro_tools = ro_list["result"]["tools"].as_array().unwrap();
	assert_eq!(ro_tools.len(), 6);
	assert!(ro_tools.iter().all(|t| t["annotations"]["readOnlyHint"] == true));

	let blocked = ro_server
		.handle_line(
			r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"xenon_publish","arguments":{}}}"#,
		)
		.unwrap();
	assert_eq!(blocked["result"]["isError"], true);

	// 3. Individual tool disable list
	let mut disabled = HashSet::new();
	disabled.insert("xenon_publish".to_owned());
	let filtered = McpServer::new(
		Some(project_path.clone()),
		McpFilter {
			disable_tools: disabled,
			..Default::default()
		},
	);
	let f_list = filtered
		.handle_line(r#"{"jsonrpc":"2.0","id":5,"method":"tools/list","params":{}}"#)
		.unwrap();
	assert_eq!(f_list["result"]["tools"].as_array().unwrap().len(), 21);

	// 4. Resources & offline tools (`xenon_audit`, `xenon_build`, `xenon_project_config_set`)
	let audit_res = server
		.handle_line(r#"{"jsonrpc":"2.0","id":6,"method":"resources/read","params":{"uri":"xenon://audit"}}"#)
		.unwrap();
	let audit_text = audit_res["result"]["contents"][0]["text"].as_str().unwrap();
	let audit_json: Value = serde_json::from_str(audit_text).unwrap();
	assert_eq!(audit_json["ok"], true);

	let set_proj = server
		.handle_line(r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"xenon_project_config_set","arguments":{"universeId":555,"placeId":777}}}"#)
		.unwrap();
	assert_eq!(set_proj["result"]["isError"], false);
	assert_eq!(set_proj["result"]["structuredContent"]["publish"]["universeId"], 555);
	assert_eq!(set_proj["result"]["structuredContent"]["publish"]["placeId"], 777);

	let build_res = server
		.handle_line(r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"xenon_build","arguments":{"managedLocal":true}}}"#)
		.unwrap();
	assert_eq!(build_res["result"]["isError"], false);
	assert!(dir.join(".xenon/McpTestPlace.rbxl").exists());

	let status_res = server
		.handle_line(
			r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"xenon_status","arguments":{}}}"#,
		)
		.unwrap();
	assert_eq!(status_res["result"]["isError"], false);
	assert!(status_res["result"]["structuredContent"]["git"]["gitInstalled"].is_boolean());
	assert!(status_res["result"]["structuredContent"]["git"]["ghInstalled"].is_boolean());

	let launch_tool = tools.iter().find(|t| t["name"] == "xenon_studio_launch").unwrap();
	assert!(launch_tool["inputSchema"]["properties"]["startPage"].is_object());
	assert!(launch_tool["inputSchema"]["properties"]["onlyIfNotRunning"].is_object());

	fs::remove_dir_all(&dir).ok();
}

#[test]
fn mcp_live_studio_control_plane_roundtrip() {
	let dir = temp_dir("live_ctrl");
	let project_path = create_test_project(&dir);
	let project = Project::load(&project_path).unwrap();
	let core = Arc::new(Core::new_managed(project, false).unwrap());
	let port = start_test_server(core.clone());
	let base = format!("http://127.0.0.1:{port}");
	let http = Client::builder().no_proxy().build().unwrap();

	// 1. Mock Studio plugin subscribes & reports status with a pending prompt
	let sub_resp = msgpack_post(
		&http,
		&format!("{base}/subscribe"),
		&json!({ "clientId": 101, "name": "McpTestPlace.rbxl" }),
	);
	assert!(sub_resp.status().is_success());

	let status_report = ClientStatusReport {
		client_id: 101,
		place_name: "McpTestPlace.rbxl".into(),
		is_file: true,
		place_id: 0,
		game_id: 0,
		state: "Prompting".into(),
		ui_open: false,
		pending_prompt: Some(PendingPromptInfo {
			id: "prompt-abc".into(),
			kind: "TooManyChanges".into(),
			message: "25 additions compared to server".into(),
			additions: 25,
			updates: 0,
			removals: 0,
		}),
		reload_required: None,
		plugin_config: json!({
			"DisplayPrompts": { "value": "Always", "source": "Global" },
			"ShowUiOnConnect": { "value": false, "source": "Default" }
		}),
		last_sync_unix: 1_700_000_000,
		last_sync_kind: "Server".into(),
		updated_at_unix: 0,
	};
	let rep_resp = msgpack_post(&http, &format!("{base}/client/status"), &status_report);
	assert!(rep_resp.status().is_success());

	let mcp = McpServer::new(Some(project_path), McpFilter::default());

	// 2. MCP xenon_status sees the connected client and its pending prompt
	let st_resp = mcp
		.handle_line(
			&serde_json::to_string(&json!({
				"jsonrpc": "2.0",
				"id": 10,
				"method": "tools/call",
				"params": {
					"name": "xenon_status",
					"arguments": { "host": "127.0.0.1", "port": port }
				}
			}))
			.unwrap(),
		)
		.unwrap();
	assert_eq!(st_resp["result"]["isError"], false);
	let live = &st_resp["result"]["structuredContent"]["liveServer"]["status"];
	assert_eq!(live["connectedClients"][0]["state"], "Prompting");
	assert_eq!(live["connectedClients"][0]["pendingPrompt"]["id"], "prompt-abc");
	assert_eq!(live["connectedClients"][0]["uiOpen"], false);

	// 3. MCP xenon_studio_approve_prompt queues ResolvePrompt for Studio
	let approve = mcp
		.handle_line(
			&serde_json::to_string(&json!({
				"jsonrpc": "2.0",
				"id": 11,
				"method": "tools/call",
				"params": {
					"name": "xenon_studio_approve_prompt",
					"arguments": { "accept": true, "promptId": "prompt-abc", "host": "127.0.0.1", "port": port }
				}
			}))
			.unwrap(),
		)
		.unwrap();
	assert_eq!(approve["result"]["isError"], false);

	let read_1 = msgpack_post(&http, &format!("{base}/read"), &json!({ "clientId": 101 }));
	let msg_1: Value = rmp_serde::from_slice(&read_1.bytes().unwrap()).unwrap();
	assert_eq!(msg_1["ResolvePrompt"]["accept"], true);
	assert_eq!(msg_1["ResolvePrompt"]["promptId"], "prompt-abc");

	// 4. MCP xenon_studio_ui opens settings UI on demand
	let ui_resp = mcp
		.handle_line(
			&serde_json::to_string(&json!({
				"jsonrpc": "2.0",
				"id": 12,
				"method": "tools/call",
				"params": {
					"name": "xenon_studio_ui",
					"arguments": { "open": true, "widget": "settings", "host": "127.0.0.1", "port": port }
				}
			}))
			.unwrap(),
		)
		.unwrap();
	assert_eq!(ui_resp["result"]["isError"], false);

	let read_2 = msgpack_post(&http, &format!("{base}/read"), &json!({ "clientId": 101 }));
	let msg_2: Value = rmp_serde::from_slice(&read_2.bytes().unwrap()).unwrap();
	assert_eq!(msg_2["SetPluginUi"]["open"], true);
	assert_eq!(msg_2["SetPluginUi"]["widget"], "settings");

	// 5. MCP xenon_plugin_config_set updates DisplayPrompts remotely
	let cfg_resp = mcp
		.handle_line(&serde_json::to_string(&json!({
			"jsonrpc": "2.0",
			"id": 13,
			"method": "tools/call",
			"params": {
				"name": "xenon_plugin_config_set",
				"arguments": { "setting": "DisplayPrompts", "value": "Never", "level": "Global", "host": "127.0.0.1", "port": port }
			}
		}))
		.unwrap())
		.unwrap();
	assert_eq!(cfg_resp["result"]["isError"], false);

	let read_3 = msgpack_post(&http, &format!("{base}/read"), &json!({ "clientId": 101 }));
	let msg_3: Value = rmp_serde::from_slice(&read_3.bytes().unwrap()).unwrap();
	assert_eq!(msg_3["SetPluginConfig"]["setting"], "DisplayPrompts");
	assert_eq!(msg_3["SetPluginConfig"]["value"], "Never");

	// 6. MCP xenon_studio_exec executes Luau and synchronously receives Studio's captured output
	let base_clone = base.clone();
	let studio_responder = thread::spawn(move || {
		let http_bg = Client::builder().no_proxy().build().unwrap();
		let read_resp = msgpack_post(&http_bg, &format!("{base_clone}/read"), &json!({ "clientId": 101 }));
		let msg: Value = rmp_serde::from_slice(&read_resp.bytes().unwrap()).unwrap();
		let req_id = msg["ExecuteCode"]["requestId"].as_str().unwrap().to_owned();
		assert_eq!(msg["ExecuteCode"]["code"], "print('hi'); return 42");

		let exec_res = ExecResult {
			request_id: req_id,
			ok: true,
			returns: vec!["42".into()],
			logs: vec!["hi".into()],
			error: None,
		};
		let post = msgpack_post(&http_bg, &format!("{base_clone}/client/exec-result"), &exec_res);
		assert!(post.status().is_success());
	});

	let exec_resp = mcp
		.handle_line(
			&serde_json::to_string(&json!({
				"jsonrpc": "2.0",
				"id": 14,
				"method": "tools/call",
				"params": {
					"name": "xenon_studio_exec",
					"arguments": { "code": "print('hi'); return 42", "timeoutMs": 5000, "host": "127.0.0.1", "port": port }
				}
			}))
			.unwrap(),
		)
		.unwrap();

	studio_responder.join().unwrap();

	assert_eq!(exec_resp["result"]["isError"], false);
	assert_eq!(exec_resp["result"]["structuredContent"]["ok"], true);
	assert_eq!(exec_resp["result"]["structuredContent"]["logs"][0], "hi");
	assert_eq!(exec_resp["result"]["structuredContent"]["returns"][0], "42");

	fs::remove_dir_all(&dir).ok();
}
