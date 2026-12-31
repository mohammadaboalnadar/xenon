use anyhow::Result;
use log::{debug, trace};
use rbx_dom_weak::{InstanceBuilder, WeakDom};
use roblox_install::RobloxStudio;
use std::{
	fs::{self, File},
	io::BufWriter,
	path::{Path, PathBuf},
	process,
	sync::{OnceLock, RwLock},
	thread,
};

use crate::{ext::PathExt, util, Properties};

/// Classes whose geometry cannot be constructed purely from scriptable Studio properties
/// and must be loaded via `game:GetObjects("rbxasset://xenon/...")` during live sync.
pub fn is_binary_asset_class(class: &str) -> bool {
	matches!(
		class,
		"MeshPart" | "UnionOperation" | "PartOperation" | "IntersectOperation" | "NegateOperation"
	)
}

static STUDIO_CONTENT_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
static INDEX: RwLock<u32> = RwLock::new(0);

fn studio_content_dir() -> Option<&'static PathBuf> {
	STUDIO_CONTENT_DIR
		.get_or_init(|| RobloxStudio::locate().ok().map(|s| s.content_path().to_owned()))
		.as_ref()
}

/// Writes a temporary single-instance `.rbxm` into Roblox Studio's `content/xenon/<pid>/<idx>`
/// directory so the Xenon Studio plugin can instantiate `MeshPart` and CSG `PartOperation`
/// geometry live via `game:GetObjects("rbxasset://xenon/<pid>/<idx>")`.
///
/// Silently returns `None` on headless machines (such as CI runners) where Roblox Studio is not installed.
pub fn save_binary_asset(class: &str, properties: &Properties) -> Option<String> {
	if !is_binary_asset_class(class) || properties.is_empty() {
		return None;
	}

	let content_dir = match studio_content_dir() {
		Some(dir) => dir,
		None => {
			debug!("Roblox Studio not installed; skipping temporary binary asset export for {class}");
			return None;
		}
	};

	let dom = WeakDom::new(InstanceBuilder::new(class).with_properties(properties.clone()));

	trace!("Writing temporary {class} binary model for live sync");

	let result = || -> Result<String> {
		let pid = process::id().to_string();
		let path = content_dir.join("xenon").join(&pid);

		let index = *INDEX.read().unwrap();

		if index == 0 {
			let path = path.clone();

			thread::spawn(move || match clear(&path) {
				Ok(_) => debug!("Cleared stale temporary Xenon binary asset models"),
				Err(err) => debug!("Failed to clear stale temporary Xenon models: {err}"),
			});
		}

		if !path.exists() {
			fs::create_dir_all(&path)?;
		}

		let name = index.to_string();
		let writer = BufWriter::new(File::create(path.join(&name))?);

		rbx_binary::to_writer(writer, &dom, &[dom.root_ref()])?;

		Ok(format!("{pid}/{name}"))
	}();

	match result {
		Ok(name) => {
			let mut index = INDEX.write().unwrap();
			*index += 1;
			Some(name)
		}
		Err(err) => {
			debug!("Failed to write temporary {class} model: {err}");
			None
		}
	}
}

fn clear(path: &Path) -> Result<()> {
	let ignore_name = path.get_name();
	let parent = path.get_parent();

	if !parent.exists() {
		return Ok(());
	}

	for entry in fs::read_dir(parent)? {
		let path = entry?.path();
		let name = path.get_name();

		if name == ignore_name {
			continue;
		}

		if path.is_dir() && !name.parse().is_ok_and(util::process_exists) {
			fs::remove_dir_all(&path)?;
		}
	}

	Ok(())
}
