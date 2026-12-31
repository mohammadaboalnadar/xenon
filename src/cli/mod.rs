use anyhow::Result;
use clap::{ColorChoice, Parser, Subcommand};
use clap_verbosity_flag::Verbosity;
use env_logger::fmt::WriteStyle;
use log::LevelFilter;
use std::env;

use crate::util;

mod audit;
mod build;
mod config;
mod control;
mod debug;
mod dev;
mod exec;
mod import;
mod init;
mod mcp;
mod plugin;
mod publish;
mod serve;
mod sourcemap;
mod status;
mod stop;
mod studio;
mod syncback;
mod update;

macro_rules! about {
	() => {
		concat!("Xenon ", env!("CARGO_PKG_VERSION"))
	};
}

macro_rules! long_about {
	() => {
		concat!("Xenon ", env!("CARGO_PKG_VERSION"), "\n", env!("CARGO_PKG_DESCRIPTION"))
	};
}

#[derive(Parser)]
#[clap(about = about!(), long_about = long_about!(), version)]
pub struct Cli {
	#[command(subcommand)]
	command: Commands,

	#[command(flatten)]
	verbose: Verbosity,

	/// Automatically answer any prompts (non-interactive mode)
	#[arg(short, long, global = true)]
	yes: bool,

	/// Emit structured JSON output on stdout (implies non-interactive mode)
	#[arg(long, global = true)]
	json: bool,

	/// Print full backtrace on panic
	#[arg(short = 'B', long, global = true)]
	backtrace: bool,

	#[arg(long, hide = true, global = true)]
	profile: bool,

	/// Output coloring: auto, always, never
	#[arg(
		long,
		short = 'C',
		global = true,
		value_name = "WHEN",
		default_value = "auto",
		hide_default_value = true,
		hide_possible_values = true
	)]
	pub color: ColorChoice,
}

impl Cli {
	pub fn new() -> Cli {
		Cli::parse()
	}

	pub fn is_mcp(&self) -> bool {
		matches!(self.command, Commands::Mcp(_))
	}

	pub fn json(&self) -> bool {
		self.json || util::env_json()
	}

	pub fn profile(&self) -> bool {
		self.profile
	}

	pub fn yes(&self) -> bool {
		if self.is_mcp() || self.json {
			return true;
		}
		if env::var("RUST_YES").is_ok() {
			return util::env_yes();
		}

		self.yes
	}

	pub fn backtrace(&self) -> bool {
		if env::var("RUST_BACKTRACE").is_ok() {
			return util::env_backtrace();
		}

		self.backtrace
	}

	pub fn verbosity(&self) -> LevelFilter {
		if env::var("RUST_VERBOSE").is_ok() {
			return util::env_verbosity();
		}

		self.verbose.log_level_filter()
	}

	pub fn log_style(&self) -> WriteStyle {
		if self.is_mcp() || self.json {
			return WriteStyle::Never;
		}

		if env::var("RUST_LOG_STYLE").is_ok() {
			return util::env_log_style();
		}

		match self.color {
			ColorChoice::Always => WriteStyle::Always,
			ColorChoice::Never => WriteStyle::Never,
			_ => WriteStyle::Auto,
		}
	}

	pub fn main(self) -> Result<()> {
		match self.command {
			Commands::Mcp(command) => command.main(),
			Commands::Status(command) => command.main(),
			Commands::Audit(command) => command.main(),
			Commands::Control(command) => command.main(),
			Commands::Dev(command) => command.main(),
			Commands::Import(command) => command.main(),
			Commands::Syncback(command) => command.main(),
			Commands::Publish(command) => command.main(),
			Commands::Init(command) => command.main(),
			Commands::Serve(command) => command.main(),
			Commands::Build(command) => command.main(),
			Commands::Sourcemap(command) => command.main(),
			Commands::Stop(command) => command.main(),
			Commands::Studio(command) => command.main(),
			Commands::Debug(command) => command.main(),
			Commands::Exec(command) => command.main(),
			Commands::Update(command) => command.main(),
			Commands::Plugin(command) => command.main(),
			Commands::Config(command) => command.main(),
		}
	}
}

#[derive(Subcommand)]
pub enum Commands {
	Mcp(mcp::Mcp),
	Status(status::Status),
	Audit(audit::Audit),
	Control(control::Control),
	Dev(dev::Dev),
	Import(import::Import),
	Syncback(syncback::Syncback),
	Publish(publish::Publish),
	Init(init::Init),
	Serve(serve::Serve),
	Build(build::Build),
	Sourcemap(sourcemap::Sourcemap),
	Stop(stop::Stop),
	Studio(studio::Studio),
	Debug(debug::Debug),
	Exec(exec::Exec),
	Update(update::Update),
	Plugin(plugin::Plugin),
	Config(config::Config),
}
