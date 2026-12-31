use log::warn;
use rbx_dom_weak::{
	types::{ContentType, Ref, Variant},
	Ustr, WeakDom,
};
use std::collections::HashMap;

use super::tree::Tree;

/// Represents a cross-file Ref property binding awaiting Pass 2 resolution against the full `Tree`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRef {
	/// Relative descendant path inside the owning instance's subtree (`""` for the owning instance itself).
	pub sub_path: String,
	/// Property name (e.g. `PrimaryPart`, `Part0`, `Adornee`, `Value`).
	pub property: Ustr,
	/// Target path (`$/...` from DataModel root, or `./...` / `../...` relative to the source instance).
	pub target: String,
}

/// Diagnostic produced when a cross-file Ref cannot be resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefDiagnostic {
	pub source_path: String,
	pub property: String,
	pub target_path: String,
	pub message: String,
}

/// Percent-encodes reserved path delimiter characters in a single instance name segment.
pub fn encode_segment(name: &str) -> String {
	let mut out = String::with_capacity(name.len());
	for ch in name.chars() {
		match ch {
			'%' => out.push_str("%25"),
			'/' => out.push_str("%2F"),
			'[' => out.push_str("%5B"),
			']' => out.push_str("%5D"),
			'.' if name == "." || name == ".." => {
				out.push_str("%2E");
			}
			_ => out.push(ch),
		}
	}
	out
}

/// Decodes a percent-encoded path segment back to the raw instance name.
pub fn decode_segment(segment: &str) -> String {
	let bytes = segment.as_bytes();
	let mut out = Vec::with_capacity(bytes.len());
	let mut i = 0;

	while i < bytes.len() {
		if bytes[i] == b'%' && i + 2 < bytes.len() {
			if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
				if let Ok(val) = u8::from_str_radix(hex, 16) {
					out.push(val);
					i += 3;
					continue;
				}
			}
		}
		out.push(bytes[i]);
		i += 1;
	}

	String::from_utf8(out).unwrap_or_else(|_| segment.to_owned())
}

/// Parses a segment like `"Part"` -> `("Part", 0)` or `"Part[2]"` -> `("Part", 2)`.
pub fn parse_segment(segment: &str) -> (String, usize) {
	if let Some(open) = segment.rfind('[') {
		if segment.ends_with(']') {
			if let Ok(idx) = segment[open + 1..segment.len() - 1].parse::<usize>() {
				return (decode_segment(&segment[..open]), idx);
			}
		}
	}
	(decode_segment(segment), 0)
}

/// Builds an unambiguous canonical path (`$/Service/Child/Part[1]`) from `dom.root_ref()` to `target_id`.
pub fn build_canonical_path(dom: &WeakDom, target_id: Ref) -> Option<String> {
	if target_id == dom.root_ref() {
		return Some("$".to_owned());
	}

	let mut segments = Vec::new();
	let mut current = target_id;

	while current != dom.root_ref() {
		let inst = dom.get_by_ref(current)?;
		let parent_id = inst.parent();
		if parent_id.is_none() {
			return None;
		}
		let parent = dom.get_by_ref(parent_id)?;

		let mut same_name_count = 0usize;
		let mut my_index = 0usize;
		for &sibling_id in parent.children() {
			if let Some(sibling) = dom.get_by_ref(sibling_id) {
				if sibling.name == inst.name {
					if sibling_id == current {
						my_index = same_name_count;
					}
					same_name_count += 1;
				}
			}
		}

		let encoded = encode_segment(&inst.name);
		if same_name_count > 1 {
			segments.push(format!("{encoded}[{my_index}]"));
		} else {
			segments.push(encoded);
		}

		current = parent_id;
	}

	segments.reverse();
	Some(format!("$/{}", segments.join("/")))
}

/// Builds a relative canonical sub-path from `ancestor_id` down to `descendant_id` (empty string if equal).
pub fn build_relative_subpath(dom: &WeakDom, ancestor_id: Ref, descendant_id: Ref) -> Option<String> {
	if ancestor_id == descendant_id {
		return Some(String::new());
	}

	let mut segments = Vec::new();
	let mut current = descendant_id;

	while current != ancestor_id {
		let inst = dom.get_by_ref(current)?;
		let parent_id = inst.parent();
		if parent_id.is_none() {
			return None;
		}
		let parent = dom.get_by_ref(parent_id)?;

		let mut same_name_count = 0usize;
		let mut my_index = 0usize;
		for &sibling_id in parent.children() {
			if let Some(sibling) = dom.get_by_ref(sibling_id) {
				if sibling.name == inst.name {
					if sibling_id == current {
						my_index = same_name_count;
					}
					same_name_count += 1;
				}
			}
		}

		let encoded = encode_segment(&inst.name);
		if same_name_count > 1 {
			segments.push(format!("{encoded}[{my_index}]"));
		} else {
			segments.push(encoded);
		}

		current = parent_id;
	}

	segments.reverse();
	Some(segments.join("/"))
}

/// Resolves a path (`$/...`, `./...`, `../...`, or plain descendant path) against `dom` starting from `origin`.
pub fn resolve_path(dom: &WeakDom, origin: Ref, path: &str) -> Option<Ref> {
	let path = path.trim();
	if path.is_empty() {
		return Some(origin);
	}
	if path == "$" {
		return Some(dom.root_ref());
	}

	let (mut current, rest) = if let Some(stripped) = path.strip_prefix("$/") {
		(dom.root_ref(), stripped)
	} else if let Some(stripped) = path.strip_prefix("./") {
		(origin, stripped)
	} else if path == "." {
		return Some(origin);
	} else {
		(origin, path)
	};

	for raw_segment in rest.split('/').filter(|s| !s.is_empty()) {
		if raw_segment == "." {
			continue;
		}
		if raw_segment == ".." {
			let inst = dom.get_by_ref(current)?;
			let parent = inst.parent();
			if parent.is_none() {
				return None;
			}
			current = parent;
			continue;
		}

		let (name, target_idx) = parse_segment(raw_segment);
		let inst = dom.get_by_ref(current)?;

		let mut matched_count = 0usize;
		let mut found = None;
		for &child_id in inst.children() {
			if let Some(child) = dom.get_by_ref(child_id) {
				if child.name == name {
					if matched_count == target_idx {
						found = Some(child_id);
						break;
					}
					matched_count += 1;
				}
			}
		}

		current = found?;
	}

	Some(current)
}

/// Parses a sidecar `.meta.json` `refs` map entry key (`"Sub/Path.Property"` or `".Property"` or `"Property"`).
pub fn split_ref_key(key: &str) -> (&str, &str) {
	if let Some(dot) = key.rfind('.') {
		(&key[..dot], &key[dot + 1..])
	} else {
		("", key)
	}
}

/// Remaps intra-subtree `Variant::Ref` (and `ContentType::Object`) properties using `old_to_new`.
pub fn remap_subtree_refs(dom: &mut WeakDom, subtree_ids: &[Ref], old_to_new: &HashMap<Ref, Ref>) {
	if old_to_new.is_empty() {
		return;
	}

	for &id in subtree_ids {
		if let Some(inst) = dom.get_by_ref_mut(id) {
			for value in inst.properties.values_mut() {
				match value {
					Variant::Ref(old_ref) if old_ref.is_some() => {
						if let Some(&new_ref) = old_to_new.get(old_ref) {
							*old_ref = new_ref;
						}
					}
					Variant::Content(content) => {
						if let ContentType::Object(old_ref) = content.value() {
							if let Some(&new_ref) = old_to_new.get(old_ref) {
								*value = Variant::Content(rbx_dom_weak::types::Content::from_referent(new_ref));
							}
						}
					}
					_ => {}
				}
			}
		}
	}
}

/// Pass 2: Resolves all pending cross-file `Ref` bindings across `tree`.
/// Returns a tuple of `(updated_instance_ids, diagnostics)`.
pub fn resolve_all(tree: &mut Tree) -> (Vec<Ref>, Vec<RefDiagnostic>) {
	let bindings: Vec<(Ref, Vec<PendingRef>)> = tree
		.meta_map()
		.iter()
		.filter(|(_, meta)| !meta.pending_refs.is_empty())
		.map(|(&id, meta)| (id, meta.pending_refs.clone()))
		.collect();

	let mut updated_ids = Vec::new();
	let mut diagnostics = Vec::new();

	for (owner_root, refs) in bindings {
		if !tree.exists(owner_root) {
			continue;
		}

		for pending in refs {
			let source_id = if pending.sub_path.is_empty() {
				Some(owner_root)
			} else {
				resolve_path(tree.inner(), owner_root, &pending.sub_path)
			};

			let Some(source_id) = source_id else {
				let owner_path =
					build_canonical_path(tree.inner(), owner_root).unwrap_or_else(|| format!("{owner_root:?}"));
				let msg = format!(
					"Could not locate Ref owner sub-path '{}' under '{}'",
					pending.sub_path, owner_path
				);
				warn!("{msg}");
				diagnostics.push(RefDiagnostic {
					source_path: format!("{owner_path}/{}", pending.sub_path),
					property: pending.property.to_string(),
					target_path: pending.target.clone(),
					message: msg,
				});
				continue;
			};

			let resolved = if pending.target.is_empty() || pending.target == "null" {
				Some(Ref::none())
			} else {
				resolve_path(tree.inner(), source_id, &pending.target)
			};

			let target_ref = match resolved {
				Some(r) => r,
				None => {
					let source_path =
						build_canonical_path(tree.inner(), source_id).unwrap_or_else(|| format!("{source_id:?}"));
					let msg = format!(
						"Unresolved Ref on '{}.{}' pointing to '{}'",
						source_path, pending.property, pending.target
					);
					warn!("{msg}");
					diagnostics.push(RefDiagnostic {
						source_path,
						property: pending.property.to_string(),
						target_path: pending.target.clone(),
						message: msg,
					});
					Ref::none()
				}
			};

			if let Some(inst) = tree.get_instance_mut(source_id) {
				let new_val = Variant::Ref(target_ref);
				if inst.properties.get(&pending.property) != Some(&new_val) {
					inst.properties.insert(pending.property, new_val);
					if !updated_ids.contains(&source_id) {
						updated_ids.push(source_id);
					}
				}
			}
		}
	}

	(updated_ids, diagnostics)
}
