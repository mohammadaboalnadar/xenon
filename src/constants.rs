use std::{sync::OnceLock, time::Duration};

use crate::{core::meta::SyncRule, middleware::Middleware};

// Paths that should be ignored before they are even processed
pub const BLACKLISTED_PATHS: [&str; 2] = [".DS_Store", ".xenon"];

// Current version of the project templates
pub const TEMPLATES_VERSION: u8 = 1;

// Maximum payload size that can be sent between client and server
pub const MAX_PAYLOAD_SIZE: usize = 536_870_912;

/// How long the server should wait for changes before timing out
/// the client long-poll request and sending back an empty response
pub const QUEUE_TIMEOUT: Duration = Duration::from_secs(60);

// VFS events are ignored for this duration after an automated syncback
pub const SYNCBACK_DEBOUNCE_TIME: Duration = Duration::from_millis(300);

// Quiet window to wait for Studio to finish writing the .rbxl file on Ctrl+S
pub const RBXL_SAVE_STABILIZE_TIME: Duration = Duration::from_millis(350);

// Default sync rules mapping filesystem files to Roblox instances
pub fn default_sync_rules() -> &'static Vec<SyncRule> {
	static SYNC_RULES: OnceLock<Vec<SyncRule>> = OnceLock::new();

	SYNC_RULES.get_or_init(|| {
		vec![
			// Project and metadata files
			SyncRule::new(Middleware::Project)
				.with_pattern("*.project.json")
				.with_child_pattern("default.project.json"),
			SyncRule::new(Middleware::InstanceData)
				.with_pattern("*.meta.json")
				.with_child_pattern("init.meta.json"),
			// Luau scripts
			SyncRule::new(Middleware::ServerScript)
				.with_pattern("*.server.luau")
				.with_child_pattern("init.server.luau")
				.with_suffix(".server.luau"),
			SyncRule::new(Middleware::ClientScript)
				.with_pattern("*.client.luau")
				.with_child_pattern("init.client.luau")
				.with_suffix(".client.luau"),
			SyncRule::new(Middleware::LegacyServerScript)
				.with_pattern("*.legacy.luau")
				.with_child_pattern("init.legacy.luau")
				.with_suffix(".legacy.luau"),
			SyncRule::new(Middleware::LegacyClientScript)
				.with_pattern("*.local.luau")
				.with_child_pattern("init.local.luau")
				.with_suffix(".local.luau"),
			SyncRule::new(Middleware::ModuleScript)
				.with_pattern("*.luau")
				.with_child_pattern("init.luau"),
			// Lua scripts
			SyncRule::new(Middleware::ServerScript)
				.with_pattern("*.server.lua")
				.with_child_pattern("init.server.lua")
				.with_suffix(".server.lua"),
			SyncRule::new(Middleware::ClientScript)
				.with_pattern("*.client.lua")
				.with_child_pattern("init.client.lua")
				.with_suffix(".client.lua"),
			SyncRule::new(Middleware::LegacyServerScript)
				.with_pattern("*.legacy.lua")
				.with_child_pattern("init.legacy.lua")
				.with_suffix(".legacy.lua"),
			SyncRule::new(Middleware::LegacyClientScript)
				.with_pattern("*.local.lua")
				.with_child_pattern("init.local.lua")
				.with_suffix(".local.lua"),
			SyncRule::new(Middleware::ModuleScript)
				.with_pattern("*.lua")
				.with_child_pattern("init.lua"),
			// Data and text files
			SyncRule::new(Middleware::StringValue)
				.with_pattern("*.txt")
				.with_child_pattern("init.txt"),
			SyncRule::new(Middleware::RichStringValue)
				.with_pattern("*.md")
				.with_child_pattern("init.md"),
			SyncRule::new(Middleware::LocalizationTable)
				.with_pattern("*.csv")
				.with_child_pattern("init.csv"),
			SyncRule::new(Middleware::JsonModule)
				.with_pattern("*.json")
				.with_child_pattern("init.json")
				.with_excludes(&["*.model.json", "*.meta.json", "*.project.json"]),
			SyncRule::new(Middleware::TomlModule)
				.with_pattern("*.toml")
				.with_child_pattern("init.toml"),
			SyncRule::new(Middleware::YamlModule)
				.with_pattern("*.yaml")
				.with_child_pattern("init.yaml"),
			SyncRule::new(Middleware::YamlModule)
				.with_pattern("*.yml")
				.with_child_pattern("init.yml"),
			SyncRule::new(Middleware::MsgpackModule)
				.with_pattern("*.msgpack")
				.with_child_pattern("init.msgpack"),
			// Model files
			SyncRule::new(Middleware::JsonModel)
				.with_pattern("*.model.json")
				.with_child_pattern("init.model.json")
				.with_suffix(".model.json"),
			SyncRule::new(Middleware::RbxmModel)
				.with_pattern("*.rbxm")
				.with_child_pattern("init.rbxm"),
			SyncRule::new(Middleware::RbxmxModel)
				.with_pattern("*.rbxmx")
				.with_child_pattern("init.rbxmx"),
		]
	})
}
