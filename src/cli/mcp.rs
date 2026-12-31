use anyhow::Result;
use clap::Parser;
use std::{collections::HashSet, path::PathBuf};

use crate::mcp::{McpFilter, McpServer};

/// Start the native Model Context Protocol (MCP) server over stdio for AI agents
#[derive(Parser)]
pub struct Mcp {
	/// Default project path used when tool arguments omit `project`
	#[arg(short, long)]
	project: Option<PathBuf>,

	/// Expose only read-only inspection tools
	#[arg(long)]
	read_only: bool,

	/// Comma-separated list of allowed tool names (if set, only these tools are exposed)
	#[arg(long, value_delimiter = ',')]
	allow_tools: Option<Vec<String>>,

	/// Comma-separated list of tool names to disable
	#[arg(long, value_delimiter = ',')]
	disable_tools: Vec<String>,
}

impl Mcp {
	pub fn main(self) -> Result<()> {
		let filter = McpFilter {
			read_only: self.read_only,
			allow_tools: self.allow_tools.map(|v| v.into_iter().collect::<HashSet<_>>()),
			disable_tools: self.disable_tools.into_iter().collect(),
		};

		let server = McpServer::new(self.project, filter);
		server.run_stdio()
	}
}
