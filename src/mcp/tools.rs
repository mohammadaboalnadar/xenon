use anyhow::{bail, Result};
use rbx_dom_weak::Ustr;
use serde_json::{json, Value};
use std::{
	env, fs,
	path::{Path, PathBuf},
	process::{Command, Stdio},
	thread,
	time::{Duration, Instant},
};

use super::{client::ControlClient, McpFilter};
use crate::{
	config::{Config, ConfigKind},
	core::{
		syncback::{syncback_from_place, SyncbackOptions},
		Core,
	},
	ext::PathExt,
	installer, integration,
	open_cloud::{self, PublishRequest, DEFAULT_OPEN_CLOUD_BASE_URL},
	program::{Program, ProgramName},
	project::{self, ModelFormat, Project, ProjectNode, PublishSettings, SyncbackSettings, VersionType},
	sessions, studio, util, workspace,
};

#[derive(Debug, Clone)]
pub struct ToolSpec {
	pub name: &'static str,
	pub title: &'static str,
	pub description: &'static str,
	pub read_only: bool,
	pub destructive: bool,
	pub idempotent: bool,
	pub open_world: bool,
	pub input_schema: Value,
}

impl ToolSpec {
	pub fn to_mcp_json(&self) -> Value {
		json!({
			"name": self.name,
			"description": self.description,
			"inputSchema": self.input_schema,
			"annotations": {
				"title": self.title,
				"readOnlyHint": self.read_only,
				"destructiveHint": self.destructive,
				"idempotentHint": self.idempotent,
				"openWorldHint": self.open_world
			}
		})
	}
}

pub fn all_tools() -> Vec<ToolSpec> {
	vec![
		// --- Read-Only Inspection Tools ---
		ToolSpec {
			name: "xenon_status",
			title: "Get Xenon Live Status",
			description: "Inspect full Xenon environment & session state: workspace project, Studio & Xenon.rbxm plugin installation status, running dev/serve sessions, connected Roblox Studio plugin clients (including pending confirmation prompts, ReloadRequired notices, live plugin config, and whether the Studio UI widget is open), and Open Cloud readiness.",
			read_only: true,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"project": { "type": "string", "description": "Optional path to project directory or .project.json" },
					"session": { "type": "string", "description": "Optional session ID" },
					"host": { "type": "string", "description": "Optional server host override" },
					"port": { "type": "integer", "description": "Optional server port override" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_audit",
			title: "Audit Project Refs and Assets",
			description: "Build the project DOM in memory and report any dangling cross-file Ref bindings or local rbxasset:// asset URIs that would fail on Roblox Cloud.",
			read_only: true,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"project": { "type": "string", "description": "Optional project path" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_sourcemap",
			title: "Generate Project Sourcemap",
			description: "Generate the project instance sourcemap JSON (optionally writing it to a file).",
			read_only: true,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"project": { "type": "string", "description": "Optional project path" },
					"nonScripts": { "type": "boolean", "description": "Include non-script instances in sourcemap" },
					"output": { "type": "string", "description": "Optional output file path to write sourcemap.json" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_syncback_preview",
			title: "Preview Syncback Diff (Dry Run)",
			description: "Run a read-only dry-run Smart Hybrid syncback from a .rbxl/.rbxlx file (defaults to .xenon/<project>.rbxl) to see which files would be added, modified, or removed.",
			read_only: true,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"project": { "type": "string", "description": "Optional project path" },
					"place": { "type": "string", "description": "Optional .rbxl/.rbxlx path (defaults to .xenon/<project>.rbxl)" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_config_get",
			title: "Get Xenon CLI Config",
			description: "Read current Xenon CLI configuration settings (global or workspace xenon.toml).",
			read_only: true,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"setting": { "type": "string", "description": "Optional single setting name to inspect" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_plugin_config_get",
			title: "Get Connected Studio Plugin Config",
			description: "Read live settings reported by connected Roblox Studio plugin clients (DisplayPrompts, ChangesThreshold, AutoConnect, AutoReconnect, ShowUiOnConnect, KeepUnknowns, LogLevel, etc.).",
			read_only: true,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"session": { "type": "string" },
					"host": { "type": "string" },
					"port": { "type": "integer" }
				}
			}),
		},
		// --- Workspace, Setup & Build Tools ---
		ToolSpec {
			name: "xenon_import",
			title: "Import Place into Git Repo",
			description: "Bootstrap a full-place Xenon Git repository from an existing .rbxl or .rbxlx file, generating Smart Hybrid src/, default.project.json, .gitignore, and .github/workflows/deploy.yml.",
			read_only: false,
			destructive: false,
			idempotent: false,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"required": ["place"],
				"properties": {
					"place": { "type": "string", "description": "Path to source .rbxl or .rbxlx place file" },
					"output": { "type": "string", "description": "Target directory for the new project" },
					"name": { "type": "string", "description": "Optional project name" },
					"universeId": { "type": "integer", "description": "Optional Roblox Universe ID for Open Cloud CD" },
					"placeId": { "type": "integer", "description": "Optional Roblox Place ID for Open Cloud CD" },
					"git": { "type": "boolean", "description": "Initialize git repository (default true)" },
					"ci": { "type": "boolean", "description": "Scaffold .github/workflows/deploy.yml (default true)" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_build",
			title: "Build Place or Model",
			description: "Compile a Xenon project into a .rbxl, .rbxlx, .rbxm, or .rbxmx file (or into Studio's Plugins folder when plugin=true).",
			read_only: false,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"project": { "type": "string", "description": "Optional project path" },
					"output": { "type": "string", "description": "Optional output file path (defaults to .xenon/<name>.rbxl when managedLocal=true, else <name>.rbxl)" },
					"managedLocal": { "type": "boolean", "description": "Build directly to .xenon/<project>.rbxl" },
					"xml": { "type": "boolean", "description": "Emit XML (.rbxlx/.rbxmx) instead of binary" },
					"plugin": { "type": "boolean", "description": "Build plugin project into Roblox Studio Plugins folder" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_syncback",
			title: "Syncback Place into Source Tree",
			description: "Run lossless Smart Hybrid syncback from a .rbxl/.rbxlx file into the Git working tree. When a dev/serve session is running, routes through the server so VFS pauses cleanly and Studio rehydrates without echo.",
			read_only: false,
			destructive: true,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"project": { "type": "string", "description": "Optional project path" },
					"place": { "type": "string", "description": "Optional .rbxl/.rbxlx path (defaults to .xenon/<project>.rbxl)" },
					"session": { "type": "string" },
					"host": { "type": "string" },
					"port": { "type": "integer" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_config_set",
			title: "Update Xenon CLI Config",
			description: "Set or reset a Xenon CLI setting in global (~/.xenon/config.toml) or workspace (xenon.toml) config.",
			read_only: false,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"required": ["setting"],
				"properties": {
					"setting": { "type": "string", "description": "Config key name" },
					"value": { "type": "string", "description": "New value as string (omit to reset to default)" },
					"scope": { "type": "string", "enum": ["global", "workspace"], "description": "Config scope (default global)" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_project_config_set",
			title: "Update Project Configuration",
			description: "Configure default.project.json settings such as publish.universeId, publish.placeId, publish.defaultVersionType, syncback.modelFormat, or syncback.includeCamera during agent-guided setup.",
			read_only: false,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"project": { "type": "string", "description": "Optional project path" },
					"universeId": { "type": "integer" },
					"placeId": { "type": "integer" },
					"defaultVersionType": { "type": "string", "enum": ["saved", "published"] },
					"modelFormat": { "type": "string", "enum": ["rbxmx", "jsonModel", "rbxm"] },
					"includeCamera": { "type": "boolean" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_plugin_install",
			title: "Install Xenon Studio Plugin",
			description: "Install Xenon.rbxm into Roblox Studio's local Plugins folder (either built directly from a local xenon-roblox source path or downloaded from GitHub releases / bundled binary).",
			read_only: false,
			destructive: false,
			idempotent: true,
			open_world: true,
			input_schema: json!({
				"type": "object",
				"properties": {
					"sourceProject": { "type": "string", "description": "Optional path to local xenon-roblox repo to build directly into Studio Plugins" },
					"targetPath": { "type": "string", "description": "Optional custom output .rbxm path" }
				}
			}),
		},
		// --- Session & Studio Lifecycle Tools ---
		ToolSpec {
			name: "xenon_session_start",
			title: "Start Xenon Dev or Serve Session",
			description: "Start a background `xenon dev` (default: builds .xenon/<place>.rbxl, watches Ctrl+S saves, optionally launches Studio) or `xenon serve` session and wait until the HTTP server (and optionally a Studio plugin client) is ready.",
			read_only: false,
			destructive: false,
			idempotent: false,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"project": { "type": "string", "description": "Optional project path" },
					"mode": { "type": "string", "enum": ["dev", "serve"], "description": "Session mode (default dev)" },
					"host": { "type": "string" },
					"port": { "type": "integer" },
					"launchStudio": { "type": "boolean", "description": "Launch Roblox Studio with the local .rbxl (default true in dev mode)" },
					"sourcemap": { "type": "boolean", "description": "Watch and regenerate sourcemap.json" },
					"waitForClientMs": { "type": "integer", "description": "Optional ms to wait for Studio plugin auto-connect (default 0)" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_session_stop",
			title: "Stop Xenon Session",
			description: "Stop a specific Xenon dev/serve session or all active sessions.",
			read_only: false,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"session": { "type": "string", "description": "Session ID to stop" },
					"all": { "type": "boolean", "description": "Stop all running sessions" },
					"host": { "type": "string" },
					"port": { "type": "integer" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_studio_launch",
			title: "Launch Roblox Studio",
			description: "Launch Roblox Studio either to the Start Page (startPage=true, ideal before navigating/opening places with Roblox Studio MCP), to an explicit .rbxl/.rbxlx file (placePath), or to the project's managed local .xenon/<project>.rbxl (optionally rebuilding first).",
			read_only: false,
			destructive: false,
			idempotent: false,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"project": { "type": "string" },
					"placePath": { "type": "string", "description": "Explicit .rbxl/.rbxlx path to open" },
					"startPage": { "type": "boolean", "description": "Launch Roblox Studio cleanly to the Start Page with no place file (default false)" },
					"onlyIfNotRunning": { "type": "boolean", "description": "Skip launching a new Studio window if Roblox Studio is already running (default false)" },
					"rebuild": { "type": "boolean", "description": "Rebuild managed local .rbxl before launching Studio (default false)" }
				}
			}),
		},
		// --- Live Studio Plugin Control Tools ---
		ToolSpec {
			name: "xenon_studio_approve_prompt",
			title: "Approve or Reject Studio Prompt",
			description: "Remotely accept or reject a pending confirmation prompt (e.g. TooManyChanges, GameId, PlaceIds) in the connected Roblox Studio plugin without waiting for manual clicks.",
			read_only: false,
			destructive: true,
			idempotent: false,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"required": ["accept"],
				"properties": {
					"accept": { "type": "boolean", "description": "true to accept/apply, false to cancel/reject" },
					"promptId": { "type": "string", "description": "Optional prompt ID from xenon_status" },
					"clientId": { "type": "integer" },
					"session": { "type": "string" },
					"host": { "type": "string" },
					"port": { "type": "integer" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_studio_force_sync",
			title: "Force Full Sync to Studio",
			description: "Instruct the connected Roblox Studio plugin to fetch the latest server snapshot, diff against Studio, and apply all changes immediately bypassing DisplayPrompts / ChangesThreshold.",
			read_only: false,
			destructive: true,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"reason": { "type": "string" },
					"clientId": { "type": "integer" },
					"session": { "type": "string" },
					"host": { "type": "string" },
					"port": { "type": "integer" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_studio_rehydrate",
			title: "Rehydrate Studio Instance IDs",
			description: "Non-destructively re-map server Ref IDs to existing Studio instances without modifying Studio properties or hierarchy.",
			read_only: false,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"properties": {
					"reason": { "type": "string" },
					"clientId": { "type": "integer" },
					"session": { "type": "string" },
					"host": { "type": "string" },
					"port": { "type": "integer" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_plugin_config_set",
			title: "Update Studio Plugin Setting",
			description: "Remotely set or unset any Roblox Studio Xenon plugin setting (DisplayPrompts, ChangesThreshold, AutoConnect, AutoReconnect, ShowUiOnConnect, LiveHydrate, KeepUnknowns, OpenInEditor, LogLevel, OverridePackages) at Place, Game, or Global scope.",
			read_only: false,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"required": ["setting"],
				"properties": {
					"setting": { "type": "string", "description": "Plugin setting name (e.g. DisplayPrompts, ShowUiOnConnect, ChangesThreshold)" },
					"value": { "description": "New value (boolean, number, or string). Omit or pass null to unset at this level." },
					"level": { "type": "string", "enum": ["Global", "Game", "Place"], "description": "Config scope (default Global)" },
					"clientId": { "type": "integer" },
					"session": { "type": "string" },
					"host": { "type": "string" },
					"port": { "type": "integer" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_studio_ui",
			title: "Toggle Studio Plugin UI",
			description: "Open or close the Xenon Roblox Studio plugin GUI (main panel, settings window, or help window). The Studio UI stays closed by default for an unobtrusive agentic-first workflow; use this tool when the user asks to view the interface or when recommending it to the user.",
			read_only: false,
			destructive: false,
			idempotent: true,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"required": ["open"],
				"properties": {
					"open": { "type": "boolean", "description": "true to open the Studio UI widget, false to hide it" },
					"widget": { "type": "string", "enum": ["main", "settings", "help"], "description": "Which plugin window to toggle (default main)" },
					"clientId": { "type": "integer" },
					"session": { "type": "string" },
					"host": { "type": "string" },
					"port": { "type": "integer" }
				}
			}),
		},
		ToolSpec {
			name: "xenon_studio_exec",
			title: "Execute Luau in Roblox Studio",
			description: "Execute Luau code inside the connected Roblox Studio edit session and synchronously return captured return values, print/warn logs, and error tracebacks.",
			read_only: false,
			destructive: true,
			idempotent: false,
			open_world: false,
			input_schema: json!({
				"type": "object",
				"required": ["code"],
				"properties": {
					"code": { "type": "string", "description": "Luau source code to execute in Roblox Studio" },
					"timeoutMs": { "type": "integer", "description": "Execution timeout in milliseconds (default 15000)" },
					"clientId": { "type": "integer" },
					"session": { "type": "string" },
					"host": { "type": "string" },
					"port": { "type": "integer" }
				}
			}),
		},
		// --- Cloud Deployment Tool ---
		ToolSpec {
			name: "xenon_publish",
			title: "Publish Place via Open Cloud",
			description: "Audit, build binary .rbxl in memory, and upload to Roblox Open Cloud Place Publishing API. Defaults to versionType='saved' (safe save without pushing live to players).",
			read_only: false,
			destructive: true,
			idempotent: false,
			open_world: true,
			input_schema: json!({
				"type": "object",
				"properties": {
					"project": { "type": "string" },
					"universeId": { "type": "integer" },
					"placeId": { "type": "integer" },
					"versionType": { "type": "string", "enum": ["saved", "published"], "description": "Upload mode (default saved)" },
					"strict": { "type": "boolean", "description": "Fail upload if audit finds unresolved Refs or local rbxasset:// URIs (default true)" },
					"skipAssets": { "type": "boolean", "description": "Skip Asphalt sync before build" },
					"apiBaseUrl": { "type": "string", "description": "Optional custom Open Cloud API base URL (for testing)" }
				}
			}),
		},
	]
}

pub fn list_filtered_tools(filter: &McpFilter) -> Vec<Value> {
	all_tools()
		.into_iter()
		.filter(|t| filter.is_allowed(t.name, t.read_only))
		.map(|t| t.to_mcp_json())
		.collect()
}

pub fn call_tool(name: &str, args: &Value, default_project: Option<&Path>, filter: &McpFilter) -> Result<Value> {
	let Some(spec) = all_tools().into_iter().find(|t| t.name == name) else {
		bail!("Unknown MCP tool: {name}");
	};

	if !filter.is_allowed(spec.name, spec.read_only) {
		bail!("Tool '{name}' is disabled by this Xenon MCP server policy");
	}

	let proj_arg = args.get("project").and_then(|v| v.as_str()).map(PathBuf::from);
	let effective_project: Option<PathBuf> = proj_arg.or_else(|| default_project.map(|p| p.to_path_buf()));

	let session = args.get("session").and_then(|v| v.as_str()).map(str::to_owned);
	let host = args.get("host").and_then(|v| v.as_str()).map(str::to_owned);
	let port = args.get("port").and_then(|v| v.as_u64()).map(|p| p as u16);
	let client_id = args.get("clientId").and_then(|v| v.as_u64()).map(|c| c as u32);

	match name {
		"xenon_status" => collect_full_status(effective_project.as_deref(), session, host, port),

		"xenon_audit" => run_audit_json(effective_project.as_deref()),

		"xenon_sourcemap" => {
			let non_scripts = args.get("nonScripts").and_then(|v| v.as_bool()).unwrap_or(false);
			let output = args.get("output").and_then(|v| v.as_str()).map(PathBuf::from);
			if let Some(out_path) = output {
				let project_path = project::resolve(effective_project.unwrap_or_default())?;
				let project = Project::load(&project_path)?;
				let core = Core::new(project, false)?;
				core.sourcemap(Some(out_path.clone()), non_scripts)?;
				Ok(json!({ "ok": true, "output": out_path.display().to_string() }))
			} else {
				run_sourcemap_json(effective_project.as_deref(), non_scripts)
			}
		}

		"xenon_syncback_preview" => {
			let project_path = project::resolve(effective_project.unwrap_or_default())?;
			let mut project = Project::load(&project_path)?;
			let place_path = match args.get("place").and_then(|v| v.as_str()) {
				Some(p) => PathBuf::from(p).resolve()?,
				None => project.managed_local_place_path(),
			};
			let report = syncback_from_place(
				&place_path,
				&mut project,
				SyncbackOptions {
					dry_run: true,
					create_missing_services: true,
				},
			)?;
			Ok(json!({
				"dryRun": true,
				"place": place_path.display().to_string(),
				"addedFiles": report.added_files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
				"modifiedFiles": report.modified_files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
				"removedFiles": report.removed_files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
				"addedServices": report.added_services,
				"unchangedFiles": report.unchanged_files
			}))
		}

		"xenon_config_get" => {
			let config = Config::new();
			if let Some(setting) = args.get("setting").and_then(|v| v.as_str()) {
				let val = config
					.get(setting)
					.ok_or_else(|| anyhow::anyhow!("Unknown Xenon config setting '{setting}'"))?;
				Ok(json!({
					"setting": setting,
					"value": val.to_string(),
					"kind": config.kind().to_string()
				}))
			} else {
				let mut map = serde_json::Map::new();
				for (k, v) in &*config {
					map.insert(k.to_owned(), Value::String(v.to_string()));
				}
				Ok(json!({
					"kind": config.kind().to_string(),
					"settings": map
				}))
			}
		}

		"xenon_plugin_config_get" => {
			let client = ControlClient::resolve(session, host, port)?;
			let status = client.status()?;
			let configs: Vec<Value> = status
				.connected_clients
				.into_iter()
				.map(|c| {
					json!({
						"clientId": c.client_id,
						"placeName": c.place_name,
						"uiOpen": c.ui_open,
						"pluginConfig": c.plugin_config
					})
				})
				.collect();
			Ok(json!({
				"serverUrl": client.base_url(),
				"clients": configs
			}))
		}

		"xenon_import" => {
			let place = PathBuf::from(
				args.get("place")
					.and_then(|v| v.as_str())
					.ok_or_else(|| anyhow::anyhow!("Missing required 'place' argument"))?,
			)
			.resolve()?;
			if !place.exists() {
				bail!("Place file does not exist: {}", place.display());
			}
			let project_name = args
				.get("name")
				.and_then(|v| v.as_str())
				.map(str::to_owned)
				.unwrap_or_else(|| place.get_stem().to_owned());
			let output_dir = match args.get("output").and_then(|v| v.as_str()) {
				Some(o) => PathBuf::from(o).resolve()?,
				None => env::current_dir()?.join(&project_name),
			};
			let universe_id = args.get("universeId").and_then(|v| v.as_u64());
			let place_id = args.get("placeId").and_then(|v| v.as_u64());
			let do_git = args.get("git").and_then(|v| v.as_bool()).unwrap_or(true);
			let do_ci = args.get("ci").and_then(|v| v.as_bool()).unwrap_or(true);

			fs::create_dir_all(&output_dir)?;
			let project_path = output_dir.join("default.project.json");
			if project_path.exists() {
				bail!("Project already exists at {}", project_path.display());
			}

			let mut project = Project {
				name: project_name,
				node: ProjectNode {
					class_name: Some(Ustr::from("DataModel")),
					..ProjectNode::default()
				},
				host: None,
				port: None,
				game_id: universe_id,
				place_ids: place_id.into_iter().collect(),
				publish: Some(PublishSettings {
					universe_id,
					place_id,
					default_version_type: VersionType::Saved,
				}),
				ignore_globs: Vec::new(),
				sync_rules: Vec::new(),
				syncback: Some(SyncbackSettings::default()),
				legacy_scripts: None,
				path: project_path.clone(),
				workspace_dir: output_dir.clone(),
			};
			project.save(&project_path)?;

			let report = syncback_from_place(
				&place,
				&mut project,
				SyncbackOptions {
					dry_run: false,
					create_missing_services: true,
				},
			)?;

			workspace::ensure_gitignore_entry(&output_dir, "/.xenon/")?;
			if do_ci {
				workspace::write_deploy_workflow(&output_dir)?;
			}
			if do_git {
				workspace::initialize_repo(&output_dir)?;
			}

			Ok(json!({
				"ok": true,
				"projectPath": project_path.display().to_string(),
				"addedFiles": report.added_files.len(),
				"addedServices": report.added_services
			}))
		}

		"xenon_build" => {
			let project_path = project::resolve(effective_project.unwrap_or_default())?;
			if !project_path.exists() {
				bail!("No project file found at {}", project_path.display());
			}
			let project = Project::load(&project_path)?;
			let xml = args.get("xml").and_then(|v| v.as_bool()).unwrap_or(false);
			let is_plugin = args.get("plugin").and_then(|v| v.as_bool()).unwrap_or(false);
			let managed_local = args.get("managedLocal").and_then(|v| v.as_bool()).unwrap_or(false);

			let output_path = if is_plugin {
				if project.is_place() {
					bail!("Cannot build plugin from a place project");
				}
				let ext = if xml { "rbxmx" } else { "rbxm" };
				roblox_install::RobloxStudio::locate()?
					.plugins_path()
					.join(format!("{}.{ext}", project.name))
			} else if let Some(out) = args.get("output").and_then(|v| v.as_str()) {
				PathBuf::from(out).resolve()?
			} else if managed_local {
				project.managed_local_place_path()
			} else {
				let ext = match (project.is_place(), xml) {
					(true, false) => "rbxl",
					(true, true) => "rbxlx",
					(false, false) => "rbxm",
					(false, true) => "rbxmx",
				};
				project.workspace_dir.join(format!("{}.{ext}", project.name))
			};

			let core = Core::new(project, false)?;
			core.build(&output_path, xml)?;
			let bytes = fs::metadata(&output_path).map(|m| m.len()).unwrap_or(0);

			Ok(json!({
				"ok": true,
				"output": output_path.display().to_string(),
				"bytes": bytes,
				"unresolvedRefs": core.ref_diagnostics().len()
			}))
		}

		"xenon_syncback" => {
			let place_opt = args.get("place").and_then(|v| v.as_str());
			// If a dev/serve session is running, route through /control/syncback so VFS pauses and Studio rehydrates cleanly!
			if let Ok(client) = ControlClient::resolve(session, host, port) {
				let resp = client.syncback(place_opt)?;
				return Ok(json!({
					"ok": true,
					"viaActiveSession": true,
					"addedFiles": resp.added_files,
					"modifiedFiles": resp.modified_files,
					"removedFiles": resp.removed_files,
					"addedServices": resp.added_services,
					"unchangedFiles": resp.unchanged_files
				}));
			}

			let project_path = project::resolve(effective_project.unwrap_or_default())?;
			let mut project = Project::load(&project_path)?;
			let place_path = match place_opt {
				Some(p) => PathBuf::from(p).resolve()?,
				None => project.managed_local_place_path(),
			};
			let report = syncback_from_place(
				&place_path,
				&mut project,
				SyncbackOptions {
					dry_run: false,
					create_missing_services: true,
				},
			)?;
			Ok(json!({
				"ok": true,
				"viaActiveSession": false,
				"place": place_path.display().to_string(),
				"addedFiles": report.added_files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
				"modifiedFiles": report.modified_files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
				"removedFiles": report.removed_files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
				"addedServices": report.added_services,
				"unchangedFiles": report.unchanged_files
			}))
		}

		"xenon_config_set" => {
			let setting = args
				.get("setting")
				.and_then(|v| v.as_str())
				.ok_or_else(|| anyhow::anyhow!("Missing required 'setting' argument"))?;
			let scope = args.get("scope").and_then(|v| v.as_str()).unwrap_or("global");
			let kind = match scope {
				"workspace" => ConfigKind::Workspace(env::current_dir()?.join("xenon.toml")),
				_ => ConfigKind::Global(util::get_xenon_dir()?.join("config.toml")),
			};
			let path = kind.path().unwrap().to_owned();
			if let Some(parent) = path.parent() {
				fs::create_dir_all(parent)?;
			}
			Config::load_virtual(kind)?;
			let mut cfg = Config::new_mut();
			if !cfg.has_setting(setting) {
				bail!("Setting '{setting}' does not exist");
			}
			let applied_value = if let Some(val) = args.get("value").and_then(|v| v.as_str()) {
				cfg.set(setting, val).map_err(|e| anyhow::anyhow!("{e}"))?;
				val.to_owned()
			} else {
				let def = Config::default().get(setting).unwrap().to_string();
				cfg.set(setting, &def).map_err(|e| anyhow::anyhow!("{e}"))?;
				def
			};
			cfg.save(&path)?;
			Ok(json!({
				"ok": true,
				"setting": setting,
				"value": applied_value,
				"configPath": path.display().to_string()
			}))
		}

		"xenon_project_config_set" => {
			let project_path = project::resolve(effective_project.unwrap_or_default())?;
			if !project_path.exists() {
				bail!("No project file found at {}", project_path.display());
			}
			let mut project = Project::load(&project_path)?;

			if let Some(uid) = args.get("universeId").and_then(|v| v.as_u64()) {
				project.game_id = Some(uid);
				project.publish.get_or_insert_with(PublishSettings::default).universe_id = Some(uid);
			}
			if let Some(pid) = args.get("placeId").and_then(|v| v.as_u64()) {
				if !project.place_ids.contains(&pid) {
					project.place_ids.push(pid);
				}
				project.publish.get_or_insert_with(PublishSettings::default).place_id = Some(pid);
			}
			if let Some(vt) = args.get("defaultVersionType").and_then(|v| v.as_str()) {
				let parsed = match vt {
					"published" => VersionType::Published,
					_ => VersionType::Saved,
				};
				project
					.publish
					.get_or_insert_with(PublishSettings::default)
					.default_version_type = parsed;
			}
			if let Some(mf) = args.get("modelFormat").and_then(|v| v.as_str()) {
				let parsed = match mf {
					"jsonModel" => ModelFormat::JsonModel,
					"rbxm" => ModelFormat::Rbxm,
					_ => ModelFormat::Rbxmx,
				};
				project
					.syncback
					.get_or_insert_with(SyncbackSettings::default)
					.model_format = parsed;
			}
			if let Some(ic) = args.get("includeCamera").and_then(|v| v.as_bool()) {
				project
					.syncback
					.get_or_insert_with(SyncbackSettings::default)
					.include_camera = ic;
			}

			project.save(&project_path)?;
			Ok(json!({
				"ok": true,
				"projectPath": project_path.display().to_string(),
				"publish": project.publish,
				"syncback": project.syncback
			}))
		}

		"xenon_plugin_install" => {
			let target_path = match args.get("targetPath").and_then(|v| v.as_str()) {
				Some(p) => PathBuf::from(p).resolve()?,
				None => util::get_plugin_path()?,
			};

			if let Some(src_proj) = args.get("sourceProject").and_then(|v| v.as_str()) {
				let src_path = project::resolve(PathBuf::from(src_proj))?;
				let plugin_project = Project::load(&src_path)?;
				if plugin_project.is_place() {
					bail!("sourceProject must be a plugin/model project, not a DataModel place");
				}
				let core = Core::new(plugin_project, false)?;
				core.build(&target_path, false)?;
				Ok(json!({
					"ok": true,
					"source": "localBuild",
					"pluginPath": target_path.display().to_string()
				}))
			} else {
				installer::install_plugin(&target_path, false)?;
				Ok(json!({
					"ok": true,
					"source": "releaseOrBundled",
					"pluginPath": target_path.display().to_string()
				}))
			}
		}

		"xenon_session_start" => {
			let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("dev");
			let launch_studio = args
				.get("launchStudio")
				.and_then(|v| v.as_bool())
				.unwrap_or(mode == "dev");
			let sourcemap = args.get("sourcemap").and_then(|v| v.as_bool()).unwrap_or(false);
			let wait_client_ms = args.get("waitForClientMs").and_then(|v| v.as_u64()).unwrap_or(0);

			let project_path = project::resolve(effective_project.unwrap_or_default())?;
			if !project_path.exists() {
				bail!("No project file found at {}", project_path.display());
			}

			let mut cmd_args = vec![mode.to_owned(), project_path.display().to_string()];
			if let Some(ref h) = host {
				cmd_args.push("--host".into());
				cmd_args.push(h.clone());
			}
			if let Some(p) = port {
				cmd_args.push("--port".into());
				cmd_args.push(p.to_string());
			}
			if mode == "dev" && !launch_studio {
				cmd_args.push("--no-studio".into());
			}
			if sourcemap {
				cmd_args.push("--sourcemap".into());
			}

			let child = Program::new(ProgramName::Xenon)
				.args(cmd_args)
				.spawn()?
				.ok_or_else(|| anyhow::anyhow!("Failed to spawn background Xenon session"))?;
			let pid = child.id();

			// Poll until the session registers and responds to /control/status (up to 10s)
			let deadline = Instant::now() + Duration::from_secs(10);
			let mut server_status = None;
			let mut server_url = None;

			while Instant::now() < deadline {
				if let Ok(all) = sessions::get_all() {
					if let Some(sess) = all.values().find(|s| s.pid == pid) {
						if let Some(addr) = sess.get_address() {
							if let Ok(client) = ControlClient::new(addr.clone()) {
								if let Ok(st) = client.status() {
									server_url = Some(addr);
									server_status = Some(st);
									break;
								}
							}
						}
					}
				}
				thread::sleep(Duration::from_millis(150));
			}

			// Optionally wait for a Roblox Studio plugin client to auto-connect
			if wait_client_ms > 0 {
				if let Some(ref url) = server_url {
					if let Ok(client) = ControlClient::new(url.clone()) {
						let client_deadline = Instant::now() + Duration::from_millis(wait_client_ms.min(60_000));
						while Instant::now() < client_deadline {
							if let Ok(st) = client.status() {
								if !st.connected_clients.is_empty() {
									server_status = Some(st);
									break;
								}
							}
							thread::sleep(Duration::from_millis(250));
						}
					}
				}
			}

			Ok(json!({
				"ok": true,
				"pid": pid,
				"mode": mode,
				"serverUrl": server_url,
				"status": server_status
			}))
		}

		"xenon_session_stop" => {
			let stop_all = args.get("all").and_then(|v| v.as_bool()).unwrap_or(false);
			let mut stopped = Vec::new();

			if stop_all {
				for (id, sess) in sessions::get_all()? {
					if let Some(addr) = sess.get_address() {
						if let Ok(client) = ControlClient::new(addr) {
							let _ = client.stop();
						}
					}
					util::kill_process(sess.pid);
					stopped.push(id);
				}
				sessions::remove_all()?;
			} else if let Some(sess) = sessions::get(session, host, port)? {
				if let Some(addr) = sess.get_address() {
					if let Ok(client) = ControlClient::new(addr) {
						let _ = client.stop();
					}
				}
				util::kill_process(sess.pid);
				let _ = sessions::remove(&sess);
				stopped.push(sess.pid.to_string());
			}

			Ok(json!({ "ok": true, "stopped": stopped }))
		}

		"xenon_studio_launch" => {
			let start_page = args.get("startPage").and_then(|v| v.as_bool()).unwrap_or(false);
			let only_if_not_running = args.get("onlyIfNotRunning").and_then(|v| v.as_bool()).unwrap_or(false);
			let rebuild = args.get("rebuild").and_then(|v| v.as_bool()).unwrap_or(false);

			if only_if_not_running && studio::is_running(None).unwrap_or(false) {
				return Ok(json!({
					"ok": true,
					"alreadyRunning": true,
					"launched": null
				}));
			}

			if start_page {
				studio::launch(None)?;
				return Ok(json!({
					"ok": true,
					"alreadyRunning": false,
					"launched": "startPage"
				}));
			}

			let place_path = if let Some(explicit) = args.get("placePath").and_then(|v| v.as_str()) {
				PathBuf::from(explicit).resolve()?
			} else {
				let project_path = project::resolve(effective_project.unwrap_or_default())?;
				let project = Project::load(&project_path)?;
				let local_rbxl = project.managed_local_place_path();
				if rebuild || !local_rbxl.exists() {
					let core = Core::new(project, false)?;
					core.build(&local_rbxl, false)?;
				}
				local_rbxl
			};

			studio::launch(Some(place_path.clone()))?;
			Ok(json!({
				"ok": true,
				"alreadyRunning": false,
				"launched": place_path.display().to_string()
			}))
		}

		"xenon_studio_approve_prompt" => {
			let accept = args
				.get("accept")
				.and_then(|v| v.as_bool())
				.ok_or_else(|| anyhow::anyhow!("Missing required 'accept' boolean"))?;
			let prompt_id = args.get("promptId").and_then(|v| v.as_str());
			let client = ControlClient::resolve(session, host, port)?;
			client.post_json(
				"/control/approve",
				&json!({ "promptId": prompt_id, "accept": accept, "clientId": client_id }),
			)
		}

		"xenon_studio_force_sync" => {
			let reason = args.get("reason").and_then(|v| v.as_str());
			let client = ControlClient::resolve(session, host, port)?;
			client.post_json(
				"/control/force-sync",
				&json!({ "reason": reason, "clientId": client_id }),
			)
		}

		"xenon_studio_rehydrate" => {
			let reason = args.get("reason").and_then(|v| v.as_str());
			let client = ControlClient::resolve(session, host, port)?;
			client.post_json(
				"/control/rehydrate",
				&json!({ "reason": reason, "clientId": client_id }),
			)
		}

		"xenon_plugin_config_set" => {
			let setting = args
				.get("setting")
				.and_then(|v| v.as_str())
				.ok_or_else(|| anyhow::anyhow!("Missing required 'setting' argument"))?;
			let value = args.get("value").filter(|v| !v.is_null()).cloned();
			let level = args.get("level").and_then(|v| v.as_str()).unwrap_or("Global");
			let client = ControlClient::resolve(session, host, port)?;
			client.post_json(
				"/control/plugin-config",
				&json!({
					"setting": setting,
					"value": value,
					"level": level,
					"clientId": client_id
				}),
			)
		}

		"xenon_studio_ui" => {
			let open = args
				.get("open")
				.and_then(|v| v.as_bool())
				.ok_or_else(|| anyhow::anyhow!("Missing required 'open' boolean"))?;
			let widget = args.get("widget").and_then(|v| v.as_str()).unwrap_or("main");
			let client = ControlClient::resolve(session, host, port)?;
			client.post_json(
				"/control/plugin-ui",
				&json!({
					"open": open,
					"widget": widget,
					"clientId": client_id
				}),
			)
		}

		"xenon_studio_exec" => {
			let code = args
				.get("code")
				.and_then(|v| v.as_str())
				.ok_or_else(|| anyhow::anyhow!("Missing required 'code' string"))?;
			let timeout_ms = args.get("timeoutMs").and_then(|v| v.as_u64()).unwrap_or(15_000);
			let client = ControlClient::resolve(session, host, port)?;
			client.post_json(
				"/control/exec",
				&json!({
					"code": code,
					"timeoutMs": timeout_ms,
					"clientId": client_id
				}),
			)
		}

		"xenon_publish" => {
			let project_path = project::resolve(effective_project.unwrap_or_default())?;
			let project = Project::load(&project_path)?;
			if !project.is_place() {
				bail!("Only place projects (DataModel root) can be published");
			}
			let universe_id = args
				.get("universeId")
				.and_then(|v| v.as_u64())
				.or_else(|| project.effective_universe_id())
				.ok_or_else(|| anyhow::anyhow!("Missing universeId in project config or tool arguments"))?;
			let place_id = args
				.get("placeId")
				.and_then(|v| v.as_u64())
				.or_else(|| project.effective_place_id())
				.ok_or_else(|| anyhow::anyhow!("Missing placeId in project config or tool arguments"))?;
			let version_type = match args.get("versionType").and_then(|v| v.as_str()) {
				Some("published") => VersionType::Published,
				Some("saved") => VersionType::Saved,
				_ => project
					.publish
					.as_ref()
					.map(|p| p.default_version_type)
					.unwrap_or(VersionType::Saved),
			};
			let strict = args.get("strict").and_then(|v| v.as_bool()).unwrap_or(true);
			let skip_assets = args.get("skipAssets").and_then(|v| v.as_bool()).unwrap_or(false);
			let api_key = env::var("ROBLOX_API_KEY")
				.or_else(|_| env::var("XENON_API_KEY"))
				.map_err(|_| anyhow::anyhow!("ROBLOX_API_KEY environment variable is not set"))?;

			if !skip_assets && project.is_asphalt() {
				integration::sync_asphalt_assets(&project.workspace_dir, None)?;
			}

			let core = Core::new(project, false)?;
			let audit = core.audit_place();
			if strict && audit.has_issues() {
				bail!(
					"Publish aborted by strict audit ({} unresolved refs, {} local asset URIs)",
					audit.unresolved_refs.len(),
					audit.local_asset_uris.len()
				);
			}

			let rbxl_bytes = core.build_to_vec()?;
			let bytes_len = rbxl_bytes.len();
			let base_url = args
				.get("apiBaseUrl")
				.and_then(|v| v.as_str())
				.unwrap_or(DEFAULT_OPEN_CLOUD_BASE_URL);

			let resp = open_cloud::publish_place(PublishRequest {
				base_url,
				universe_id,
				place_id,
				version_type,
				api_key: &api_key,
				rbxl_bytes,
			})?;

			Ok(json!({
				"ok": true,
				"universeId": universe_id,
				"placeId": place_id,
				"versionType": version_type.as_open_cloud_str(),
				"versionNumber": resp.version_number,
				"uploadedBytes": bytes_len
			}))
		}

		_ => bail!("Unhandled tool: {name}"),
	}
}

pub fn collect_full_status(
	project_opt: Option<&Path>,
	session: Option<String>,
	host: Option<String>,
	port: Option<u16>,
) -> Result<Value> {
	let studio_installed = roblox_install::RobloxStudio::locate().is_ok();
	let plugin_path = util::get_plugin_path().ok();
	let plugin_installed = plugin_path.as_ref().is_some_and(|p| p.exists());
	let studio_running = studio::is_running(None).unwrap_or(false);

	let project_info = project::resolve(project_opt.map(|p| p.to_path_buf()).unwrap_or_default())
		.ok()
		.and_then(|path| {
			if path.exists() {
				Project::load(&path).ok().map(|p| {
					json!({
						"name": p.name,
						"path": p.path.display().to_string(),
						"isPlace": p.is_place(),
						"managedLocalPlace": p.managed_local_place_path().display().to_string(),
						"managedLocalPlaceExists": p.managed_local_place_path().exists(),
						"universeId": p.effective_universe_id(),
						"placeId": p.effective_place_id(),
						"hasWally": p.is_wally(),
						"hasAsphalt": p.is_asphalt(),
						"hasTypeScript": p.is_ts(),
					})
				})
			} else {
				None
			}
		});

	let active_sessions: Vec<Value> = sessions::get_all()
		.unwrap_or_default()
		.into_iter()
		.filter(|(_, s)| util::process_exists(s.pid))
		.map(|(id, s)| {
			json!({
				"id": id,
				"pid": s.pid,
				"address": s.get_address(),
			})
		})
		.collect();

	let live_server = ControlClient::resolve(session, host, port).ok().and_then(|client| {
		client.status().ok().map(|st| {
			json!({
				"url": client.base_url(),
				"status": st
			})
		})
	});

	let open_cloud_key_present = env::var("ROBLOX_API_KEY").is_ok() || env::var("XENON_API_KEY").is_ok();
	let workspace_dir = project_info
		.as_ref()
		.and_then(|p| p.get("path"))
		.and_then(|v| v.as_str())
		.and_then(|p| Path::new(p).parent().map(Path::to_path_buf))
		.or_else(|| env::current_dir().ok());
	let git_env = probe_git_environment(workspace_dir.as_deref());

	Ok(json!({
		"xenonVersion": env!("CARGO_PKG_VERSION"),
		"studioInstalled": studio_installed,
		"studioRunning": studio_running,
		"pluginInstalled": plugin_installed,
		"pluginPath": plugin_path.map(|p| p.display().to_string()),
		"openCloudKeyPresent": open_cloud_key_present,
		"git": git_env,
		"project": project_info,
		"activeSessions": active_sessions,
		"liveServer": live_server,
		"uiHint": "The Xenon Studio plugin runs quietly in the background by default; call xenon_studio_ui(open=true) if the user wants to open the GUI."
	}))
}

fn probe_git_environment(dir: Option<&Path>) -> Value {
	let git_installed = Command::new("git")
		.arg("--version")
		.stdin(Stdio::null())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.status()
		.is_ok_and(|s| s.success());

	let git_user_configured = if git_installed {
		let has_name = Command::new("git")
			.args(["config", "user.name"])
			.stdin(Stdio::null())
			.stderr(Stdio::null())
			.output()
			.is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty());
		let has_email = Command::new("git")
			.args(["config", "user.email"])
			.stdin(Stdio::null())
			.stderr(Stdio::null())
			.output()
			.is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty());
		has_name && has_email
	} else {
		false
	};

	let (is_git_repo, has_remote) = if git_installed {
		if let Some(d) = dir {
			let in_repo = Command::new("git")
				.args(["rev-parse", "--is-inside-work-tree"])
				.current_dir(d)
				.stdin(Stdio::null())
				.stderr(Stdio::null())
				.output()
				.is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true");
			let remote = if in_repo {
				Command::new("git")
					.arg("remote")
					.current_dir(d)
					.stdin(Stdio::null())
					.stderr(Stdio::null())
					.output()
					.is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
			} else {
				false
			};
			(in_repo, remote)
		} else {
			(false, false)
		}
	} else {
		(false, false)
	};

	let gh_installed = Command::new("gh")
		.arg("--version")
		.stdin(Stdio::null())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.status()
		.is_ok_and(|s| s.success());

	let gh_authenticated = if gh_installed {
		Command::new("gh")
			.args(["auth", "token"])
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::null())
			.status()
			.is_ok_and(|s| s.success())
	} else {
		false
	};

	json!({
		"gitInstalled": git_installed,
		"gitUserConfigured": git_user_configured,
		"isGitRepo": is_git_repo,
		"hasRemote": has_remote,
		"ghInstalled": gh_installed,
		"ghAuthenticated": gh_authenticated
	})
}

pub fn run_audit_json(project_opt: Option<&Path>) -> Result<Value> {
	let project_path = project::resolve(project_opt.map(|p| p.to_path_buf()).unwrap_or_default())?;
	if !project_path.exists() {
		bail!("No project file found at {}", project_path.display());
	}
	let project = Project::load(&project_path)?;
	let core = Core::new(project, false)?;
	let audit = core.audit_place();

	Ok(json!({
		"ok": !audit.has_issues(),
		"projectPath": project_path.display().to_string(),
		"unresolvedRefs": audit.unresolved_refs.iter().map(|d| json!({
			"sourcePath": d.source_path,
			"property": d.property,
			"targetPath": d.target_path,
			"message": d.message
		})).collect::<Vec<_>>(),
		"localAssetUris": audit.local_asset_uris
	}))
}

pub fn run_sourcemap_json(project_opt: Option<&Path>, non_scripts: bool) -> Result<Value> {
	let project_path = project::resolve(project_opt.map(|p| p.to_path_buf()).unwrap_or_default())?;
	if !project_path.exists() {
		bail!("No project file found at {}", project_path.display());
	}
	let project = Project::load(&project_path)?;
	let core = Core::new(project, false)?;
	let tmp = env::temp_dir().join(format!("xenon_sm_{}.json", uuid::Uuid::new_v4()));
	core.sourcemap(Some(tmp.clone()), non_scripts)?;
	let text = fs::read_to_string(&tmp)?;
	let _ = fs::remove_file(&tmp);
	Ok(serde_json::from_str(&text)?)
}
