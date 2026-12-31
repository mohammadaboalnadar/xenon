use anyhow::{bail, Result};
use clap::Parser;
use colored::Colorize;
use std::path::PathBuf;

use crate::{mcp::tools, util, xenon_error, xenon_info, xenon_warn};

/// Audit the project DOM for dangling cross-file Refs and local rbxasset:// asset URIs
#[derive(Parser)]
pub struct Audit {
	/// Project path
	#[arg()]
	project: Option<PathBuf>,

	/// Exit with non-zero status if any audit issues are detected
	#[arg(long)]
	strict: bool,
}

impl Audit {
	pub fn main(self) -> Result<()> {
		let report = tools::run_audit_json(self.project.as_deref())?;
		let ok = report["ok"].as_bool().unwrap_or(false);

		if util::env_json() {
			println!("{}", serde_json::to_string_pretty(&report)?);
			if self.strict && !ok {
				bail!("Audit failed under --strict");
			}
			return Ok(());
		}

		let refs = report["unresolvedRefs"].as_array().map(|a| a.len()).unwrap_or(0);
		let uris = report["localAssetUris"].as_array().map(|a| a.len()).unwrap_or(0);

		if ok {
			xenon_info!("Audit passed: 0 unresolved Refs, 0 local asset URIs.");
			return Ok(());
		}

		if let Some(arr) = report["unresolvedRefs"].as_array() {
			for item in arr {
				let msg = item["message"].as_str().unwrap_or_default();
				if self.strict {
					xenon_error!("Ref: {}", msg);
				} else {
					xenon_warn!("Ref: {}", msg);
				}
			}
		}
		if let Some(arr) = report["localAssetUris"].as_array() {
			for item in arr {
				let uri = item.as_str().unwrap_or_default();
				if self.strict {
					xenon_error!("Local URI: {}", uri);
				} else {
					xenon_warn!("Local URI: {}", uri);
				}
			}
		}

		if self.strict {
			bail!(
				"Audit failed: {} unresolved Refs, {} local asset URIs",
				refs.to_string().bold(),
				uris.to_string().bold()
			);
		}

		Ok(())
	}
}
