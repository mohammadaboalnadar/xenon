use std::path::Path;

use log::{error, trace};
use rbx_dom_weak::types::Ref;

use crate::{
	core::{
		changes::Changes,
		meta::SourceKind,
		refs,
		snapshot::{Snapshot, UpdatedSnapshot},
		tree::Tree,
	},
	middleware::{new_snapshot, project::new_snapshot_node},
	vfs::Vfs,
};

/// Result of processing a VFS change against the in-memory `Tree`.
pub struct ProcessResult {
	pub changes: Changes,
	pub reload_reasons: Vec<String>,
}

/// Returns `true` when mutations to `class` cannot be applied cleanly live in Studio
/// and therefore require reopening a rebuilt `.rbxl` file.
pub fn requires_studio_reload(class: &str) -> bool {
	class == "Terrain"
}

pub fn process_changes(id: Ref, tree: &mut Tree, vfs: &Vfs) -> Option<ProcessResult> {
	trace!("Processing changes for instance: {id:?}");

	let mut changes = Changes::new();
	let mut reload_reasons = Vec::new();

	let meta = tree.get_meta(id)?;
	let source = meta.source.get();

	let process_path = |path: &Path| -> Option<Option<Snapshot>> {
		match new_snapshot(path, &meta.context, vfs) {
			Ok(snapshot) => Some(snapshot),
			Err(err) => {
				error!("Failed to process changes: {err}, source: {source:?}");
				None
			}
		}
	};

	let snapshot = match source {
		SourceKind::Project(name, path, node, node_path) => {
			if node_path.is_root() {
				process_path(path)?
			} else {
				match new_snapshot_node(name, path, *node.clone(), node_path.clone(), &meta.context, vfs) {
					Ok(snapshot) => Some(snapshot),
					Err(err) => {
						error!("Failed to process changes: {err}, source: {source:?}");
						return Some(ProcessResult {
							changes,
							reload_reasons,
						});
					}
				}
			}
		}
		SourceKind::Path(path) => process_path(path)?,
		SourceKind::None => panic!(
			"Fatal processing error: `SourceKind::None` should not be present in the tree! Id: {id:?}, meta: {meta:#?}"
		),
	};

	if let Some(snapshot) = snapshot {
		process_child_changes(id, snapshot, &mut changes, &mut reload_reasons, tree);
	} else {
		if let Some(inst) = tree.get_instance(id) {
			if requires_studio_reload(&inst.class) {
				reload_reasons.push(format!("{} ({}) was removed on disk", inst.class, inst.name));
			}
		}
		tree.remove_instance(id);
		changes.remove(id);
	}

	// Re-run Pass 2 cross-file Ref resolution so any newly added/moved targets or ref properties update
	let (ref_updated_ids, _) = refs::resolve_all(tree);
	for ref_id in ref_updated_ids {
		if let Some(inst) = tree.get_instance(ref_id) {
			let mut update = UpdatedSnapshot::new(ref_id);
			update.properties = Some(inst.properties.clone());
			changes.update(update);
		}
	}

	Some(ProcessResult {
		changes,
		reload_reasons,
	})
}

fn process_child_changes(
	id: Ref,
	mut snapshot: Snapshot,
	changes: &mut Changes,
	reload_reasons: &mut Vec<String>,
	tree: &mut Tree,
) {
	let mut updated_snapshot = UpdatedSnapshot::new(id);

	updated_snapshot.meta = if snapshot.meta != *tree.get_meta(id).expect("Instance meta not found") {
		tree.update_meta(id, snapshot.meta.clone());
		Some(snapshot.meta)
	} else {
		None
	};

	let instance = tree.get_instance_mut(id).unwrap();

	updated_snapshot.name = if snapshot.name != instance.name {
		instance.name.clone_from(&snapshot.name);
		Some(snapshot.name)
	} else {
		None
	};

	updated_snapshot.class = if snapshot.class != instance.class {
		instance.class.clone_from(&snapshot.class);
		Some(snapshot.class)
	} else {
		None
	};

	updated_snapshot.properties = if snapshot.properties != instance.properties {
		instance.properties.clone_from(&snapshot.properties);
		Some(snapshot.properties)
	} else {
		None
	};

	if !updated_snapshot.is_empty() {
		if requires_studio_reload(&instance.class) {
			reload_reasons.push(format!("{} ({}) changed on disk", instance.class, instance.name));
		} else {
			changes.update(updated_snapshot);
		}
	}

	let mut hydrated = vec![false; snapshot.children.len()];

	#[allow(clippy::unnecessary_to_owned)]
	for child_id in instance.children().to_owned() {
		let instance = tree.get_instance(child_id).unwrap();

		let snapshot_match = snapshot.children.iter_mut().enumerate().find(|(index, child)| {
			if hydrated[*index] {
				return false;
			}

			if child.name == instance.name && child.class == instance.class {
				hydrated[*index] = true;
				return true;
			}

			false
		});

		if let Some((_, child)) = snapshot_match {
			child.set_id(child_id);
		} else {
			if requires_studio_reload(&instance.class) {
				reload_reasons.push(format!("{} ({}) was removed on disk", instance.class, instance.name));
			}
			tree.remove_instance(child_id);
			changes.remove(child_id);
		}
	}

	for child in snapshot.children {
		if child.id.is_some() {
			process_child_changes(child.id, child, changes, reload_reasons, tree);
		} else {
			let mut child = child;
			let is_reload_class = requires_studio_reload(&child.class);
			let child_class = child.class;
			let child_name = child.name.clone();

			tree.insert_snapshot_tree_in_place(&mut child, id);

			if is_reload_class {
				reload_reasons.push(format!("{child_class} ({child_name}) was added on disk"));
			} else {
				changes.add(child, id);
			}
		}
	}
}
