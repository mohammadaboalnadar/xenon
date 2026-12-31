use env_logger::WriteStyle;
use log::{debug, error, info, warn};
use puffin_http::Server;
use std::{
	env,
	io::{self, IsTerminal},
	mem::ManuallyDrop,
	process::ExitCode,
	thread,
};

use xenon::{cli::Cli, config::Config, crash_handler, installer, logger, updater, xenon_error};

const PROFILER_ADDRESS: &str = "localhost:8888";

fn main() -> ExitCode {
	crash_handler::hook();

	let cli = Cli::new();
	let is_mcp = cli.is_mcp();
	let is_json = cli.json();

	let yes = cli.yes();
	let backtrace = cli.backtrace();
	let verbosity = cli.verbosity();
	let log_style = cli.log_style();

	if is_mcp || is_json {
		env::set_var("RUST_LOG_STYLE", "never");
	} else if log_style == WriteStyle::Auto && io::stdin().is_terminal() {
		env::set_var("RUST_LOG_STYLE", "always");
	} else {
		env::set_var(
			"RUST_LOG_STYLE",
			match log_style {
				WriteStyle::Always => "always",
				_ => "never",
			},
		)
	}

	env::set_var("RUST_VERBOSE", verbosity.as_str());
	env::set_var("RUST_YES", if yes { "1" } else { "0" });
	env::set_var("XENON_JSON", if is_json { "1" } else { "0" });
	env::set_var("RUST_BACKTRACE", if backtrace { "1" } else { "0" });

	logger::init(verbosity, log_style);

	let config_kind = Config::load();
	let config = Config::new().clone();

	match config_kind {
		Ok(kind) => info!("{kind:?} config loaded"),
		Err(err) => error!("Failed to load config file: {err}"),
	}

	let is_managed = installer::is_managed();
	if is_mcp || is_json {
		// Never block stdin or touch executables when running as an MCP server or JSON CLI
		let _ = installer::install_templates(false);
	} else {
		match installer::verify(is_managed, config.install_plugin) {
			Ok(()) => info!("Xenon installation verified successfully!"),
			Err(err) => warn!("Failed to verify Xenon installation: {err}"),
		}
	}

	let handle = if !is_mcp && !is_json && !is_managed && config.check_updates {
		Some(thread::spawn(move || {
			match updater::check_for_updates(config.install_plugin, config.update_templates, !config.auto_update) {
				Ok(()) => info!("Update check completed successfully!"),
				Err(err) => warn!("Update check failed: {err}"),
			}
		}))
	} else {
		None
	};

	if cfg!(debug_assertions) && cli.profile() {
		match Server::new(PROFILER_ADDRESS) {
			Ok(server) => {
				let _ = ManuallyDrop::new(server);

				info!("Profiler started at {PROFILER_ADDRESS}");
			}
			Err(err) => {
				error!("Failed to start profiler: {err}");
			}
		}

		puffin::set_scopes_on(true);
	}

	let exit_code = match cli.main() {
		Ok(()) => {
			debug!("Successfully executed command!");
			ExitCode::SUCCESS
		}
		Err(err) => {
			if is_json {
				println!("{}", serde_json::json!({ "ok": false, "error": err.to_string() }));
			} else {
				xenon_error!("{}", err);
			}
			ExitCode::FAILURE
		}
	};

	if let Some(handle) = handle {
		handle.join().ok();
	}

	exit_code
}
