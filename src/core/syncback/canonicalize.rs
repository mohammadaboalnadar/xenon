use anyhow::Result;
use rbx_dom_weak::{
	types::{ContentType, Ref, Variant},
	InstanceBuilder, Ustr, UstrMap, WeakDom,
};
use rbx_reflection::PropertyKind;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::{
	core::refs::build_relative_subpath,
	middleware::{data::WritableMetaData, json_model::JsonModel},
	resolution::{RefPath, UnresolvedValue},
	util::{get_reflection_database, serialize_json},
	Properties,
};

/// Properties generated or constantly mutated by Roblox Studio internals that cause noisy Git diffs.
pub const VOLATILE_PROPERTIES: &[&str] = &["UniqueId", "HistoryId", "DistributedGameTime"];

/// Returns `true` if `property` should be stripped as Studio-only churn.
pub fn is_volatile_property(class: &str, property: &str, include_camera: bool, extra_ignored: &[String]) -> bool {
	if VOLATILE_PROPERTIES.contains(&property) {
		return true;
	}
	if !include_camera && class == "Workspace" && property == "CurrentCamera" {
		return true;
	}
	extra_ignored.iter().any(|ignored| ignored == property)
}

/// Checks whether a property value equals its Roblox reflection default (walking superclass chain).
pub fn is_default_property(class: &str, property: &str, value: &Variant) -> bool {
	// Never treat empty/non-empty Script.Source or RunContext as ignorable default here
	if property == "Source" || property == "RunContext" {
		return false;
	}

	let db = get_reflection_database();
	let mut current_class = Some(class);

	while let Some(class_name) = current_class {
		let Some(class_desc) = db.classes.get(class_name) else {
			break;
		};

		if let Some(default_val) = class_desc.default_properties.get(property) {
			return default_val == value;
		}

		current_class = class_desc.superclass.as_deref();
	}

	// Empty Attributes and empty Tags are always default
	match value {
		Variant::Attributes(attrs) if attrs.is_empty() => true,
		Variant::Tags(tags) if tags.is_empty() => true,
		Variant::Ref(r) if r.is_none() => true,
		_ => false,
	}
}

/// Returns `true` if the property is marked `ReadOnly` / unserializable in the reflection database
/// (so we avoid emitting synthetic read-only properties into `.meta.json`).
pub fn is_non_serializable_property(class: &str, property: &str) -> bool {
	let db = get_reflection_database();
	let mut current_class = Some(class);

	while let Some(class_name) = current_class {
		let Some(class_desc) = db.classes.get(class_name) else {
			break;
		};

		if let Some(prop_desc) = class_desc.properties.get(property) {
			return matches!(
				prop_desc.kind,
				PropertyKind::Canonical {
					serialization: rbx_reflection::PropertySerialization::DoesNotSerialize,
				}
			);
		}

		current_class = class_desc.superclass.as_deref();
	}

	false
}

/// Filters properties for an expanded directory or script `.meta.json`, separating regular
/// properties from cross-file `Ref` bindings.
pub fn filter_meta_properties(
	class: &str,
	properties: &Properties,
	include_camera: bool,
	ignored_properties: &[String],
	global_paths: &HashMap<Ref, String>,
) -> BTreeMap<Ustr, UnresolvedValue> {
	let mut out = BTreeMap::new();

	for (&prop, value) in properties {
		let prop_str = prop.as_str();
		if is_volatile_property(class, prop_str, include_camera, ignored_properties) {
			continue;
		}
		if is_non_serializable_property(class, prop_str) {
			continue;
		}
		if is_default_property(class, prop_str, value) {
			continue;
		}

		match value {
			Variant::Ref(target) => {
				if target.is_some() {
					if let Some(target_path) = global_paths.get(target) {
						out.insert(prop, UnresolvedValue::Ref(RefPath::new(target_path.clone())));
					}
				}
			}
			Variant::Content(content) => {
				if let ContentType::Object(target) = content.value() {
					if let Some(target_path) = global_paths.get(target) {
						out.insert(prop, UnresolvedValue::Ref(RefPath::new(target_path.clone())));
					}
				} else {
					out.insert(prop, UnresolvedValue::from_variant(value.clone(), class, prop_str));
				}
			}
			_ => {
				out.insert(prop, UnresolvedValue::from_variant(value.clone(), class, prop_str));
			}
		}
	}

	out
}

struct ExtractCtx<'a> {
	source_dom: &'a WeakDom,
	subtree_root: Ref,
	subtree_refs: HashSet<Ref>,
	include_camera: bool,
	ignored_properties: &'a [String],
	global_paths: &'a HashMap<Ref, String>,
	isolated: WeakDom,
	old_to_new: HashMap<Ref, Ref>,
	new_ids: Vec<Ref>,
	cross_file_refs: BTreeMap<String, String>,
}

impl<'a> ExtractCtx<'a> {
	fn clean_props(&mut self, inst_id: Ref, class: &str, props: &Properties) -> UstrMap<Variant> {
		let mut cleaned = UstrMap::default();
		for (&prop, val) in props {
			if is_volatile_property(class, prop.as_str(), self.include_camera, self.ignored_properties) {
				continue;
			}
			match val {
				Variant::Ref(target) if target.is_some() => {
					if self.subtree_refs.contains(target) {
						cleaned.insert(prop, val.clone());
					} else if let Some(target_path) = self.global_paths.get(target) {
						let sub =
							build_relative_subpath(self.source_dom, self.subtree_root, inst_id).unwrap_or_default();
						let key = if sub.is_empty() {
							format!(".{prop}")
						} else {
							format!("{sub}.{prop}")
						};
						self.cross_file_refs.insert(key, target_path.clone());
						cleaned.insert(prop, Variant::Ref(Ref::none()));
					}
				}
				_ => {
					cleaned.insert(prop, val.clone());
				}
			}
		}
		cleaned
	}

	fn clone_subtree(&mut self, src_id: Ref, dst_parent: Ref) {
		let Some(inst) = self.source_dom.get_by_ref(src_id) else {
			return;
		};
		let cleaned = self.clean_props(src_id, &inst.class, &inst.properties);
		let new_id = self.isolated.insert(
			dst_parent,
			InstanceBuilder::new(inst.class)
				.with_name(&inst.name)
				.with_properties(cleaned),
		);
		self.old_to_new.insert(src_id, new_id);
		self.new_ids.push(new_id);

		let children: Vec<Ref> = inst.children().to_vec();
		for child_id in children {
			self.clone_subtree(child_id, new_id);
		}
	}
}

/// Extracts an isolated sub-`WeakDom` rooted at `root_id` from `source_dom`.
///
/// - Strips volatile Studio properties (`UniqueId`, `HistoryId`, etc.).
/// - Preserves all intra-subtree `Ref` properties natively inside the extracted `WeakDom`.
/// - Extracts any cross-file `Ref` (pointing outside this subtree) into `cross_file_refs`
///   keyed as `"[Sub/Path].Property"` (or `".Property"` for the subtree root), setting the
///   in-DOM property to `Ref::none()` so `rbx_xml` / `rbx_binary` never emit broken referents.
pub fn extract_isolated_dom(
	source_dom: &WeakDom,
	root_id: Ref,
	include_camera: bool,
	ignored_properties: &[String],
	global_paths: &HashMap<Ref, String>,
) -> (WeakDom, BTreeMap<String, String>) {
	let mut subtree_refs = HashSet::new();
	fn collect_refs(dom: &WeakDom, id: Ref, out: &mut HashSet<Ref>) {
		out.insert(id);
		if let Some(inst) = dom.get_by_ref(id) {
			for &child in inst.children() {
				collect_refs(dom, child, out);
			}
		}
	}
	collect_refs(source_dom, root_id, &mut subtree_refs);

	let isolated = WeakDom::new(InstanceBuilder::new("DataModel"));
	let dom_root = isolated.root_ref();

	let mut ctx = ExtractCtx {
		source_dom,
		subtree_root: root_id,
		subtree_refs,
		include_camera,
		ignored_properties,
		global_paths,
		isolated,
		old_to_new: HashMap::new(),
		new_ids: Vec::new(),
		cross_file_refs: BTreeMap::new(),
	};

	ctx.clone_subtree(root_id, dom_root);
	crate::core::refs::remap_subtree_refs(&mut ctx.isolated, &ctx.new_ids, &ctx.old_to_new);

	(ctx.isolated, ctx.cross_file_refs)
}

/// Serializes an isolated single-root `WeakDom` into **deterministic** `.rbxmx` XML bytes.
///
/// Guarantees identical output across runs by:
/// 1. Rewriting random `RBX<uuid>` referent IDs to deterministic pre-order `RBX00000001`, `RBX00000002`, ...
/// 2. Sorting `<SharedString md5="...">` entries alphabetically inside `<SharedStrings>`.
/// 3. Normalizing line endings to `\n`.
pub fn serialize_deterministic_rbxmx(isolated: &WeakDom) -> Result<Vec<u8>> {
	let root_children = isolated.root().children();
	let mut raw_buf = Vec::new();
	rbx_xml::to_writer_default(&mut raw_buf, isolated, root_children)?;

	let xml = String::from_utf8(raw_buf)?;
	let canonical = canonicalize_rbxmx_string(&xml);
	Ok(canonical.into_bytes())
}

/// Rewrites referent IDs (`referent="..."`, `<Ref ...>...</Ref>`, `<Object>...</Object>`)
/// to sequential deterministic IDs (`RBX00000001`, ...) and sorts `<SharedStrings>`.
pub fn canonicalize_rbxmx_string(xml: &str) -> String {
	let normalized = xml.replace("\r\n", "\n");

	// 1. Discover every `referent="..."` declaration in document order
	let mut mapping: HashMap<String, String> = HashMap::new();
	let mut counter = 1u32;
	let mut scan = normalized.as_str();

	while let Some(pos) = scan.find("referent=\"") {
		let after_key = &scan[pos + "referent=\"".len()..];
		if let Some(end_quote) = after_key.find('"') {
			let token = &after_key[..end_quote];
			if !token.is_empty() && token != "null" && !mapping.contains_key(token) {
				mapping.insert(token.to_owned(), format!("RBX{counter:08X}"));
				counter += 1;
			}
			scan = &after_key[end_quote + 1..];
		} else {
			break;
		}
	}

	if mapping.is_empty() {
		return sort_shared_strings_block(&normalized);
	}

	// 2. Replace referent values ONLY inside `referent="..."`, `<Ref ...>...</Ref>`, and `<Object>...</Object>`
	let step1 = replace_attr_values(&normalized, "referent=\"", &mapping);
	let step2 = replace_element_body(&step1, "<Ref ", "</Ref>", &mapping);
	let step3 = replace_element_body(&step2, "<Object>", "</Object>", &mapping);

	// 3. Deterministically sort `<SharedString ...>...</SharedString>` entries inside `<SharedStrings>`
	sort_shared_strings_block(&step3)
}

fn replace_attr_values(input: &str, attr_prefix: &str, mapping: &HashMap<String, String>) -> String {
	let mut out = String::with_capacity(input.len());
	let mut cursor = input;

	while let Some(pos) = cursor.find(attr_prefix) {
		let value_start = pos + attr_prefix.len();
		out.push_str(&cursor[..value_start]);
		let after = &cursor[value_start..];
		if let Some(end_quote) = after.find('"') {
			let token = &after[..end_quote];
			if let Some(mapped) = mapping.get(token) {
				out.push_str(mapped);
			} else {
				out.push_str(token);
			}
			out.push('"');
			cursor = &after[end_quote + 1..];
		} else {
			out.push_str(after);
			return out;
		}
	}

	out.push_str(cursor);
	out
}

fn replace_element_body(input: &str, open_prefix: &str, close_tag: &str, mapping: &HashMap<String, String>) -> String {
	let mut out = String::with_capacity(input.len());
	let mut cursor = input;

	while let Some(open_pos) = cursor.find(open_prefix) {
		let after_open = &cursor[open_pos..];
		let Some(gt_rel) = after_open.find('>') else {
			break;
		};
		let body_start = open_pos + gt_rel + 1;
		let after_gt = &cursor[body_start..];
		let Some(close_rel) = after_gt.find(close_tag) else {
			break;
		};

		out.push_str(&cursor[..body_start]);
		let body = &after_gt[..close_rel];
		let trimmed = body.trim();
		if let Some(mapped) = mapping.get(trimmed) {
			out.push_str(mapped);
		} else {
			out.push_str(body);
		}
		out.push_str(close_tag);
		cursor = &after_gt[close_rel + close_tag.len()..];
	}

	out.push_str(cursor);
	out
}

fn sort_shared_strings_block(xml: &str) -> String {
	const OPEN_TAG: &str = "<SharedStrings>";
	const CLOSE_TAG: &str = "</SharedStrings>";

	let Some(start_idx) = xml.find(OPEN_TAG) else {
		return xml.to_owned();
	};
	let Some(end_rel) = xml[start_idx..].find(CLOSE_TAG) else {
		return xml.to_owned();
	};
	let inner_start = start_idx + OPEN_TAG.len();
	let inner_end = start_idx + end_rel;
	let inner = &xml[inner_start..inner_end];

	let mut entries: Vec<(String, String)> = Vec::new();
	let mut cursor = inner;

	while let Some(item_start) = cursor.find("<SharedString ") {
		let rest = &cursor[item_start..];
		let Some(item_end_rel) = rest.find("</SharedString>") else {
			return xml.to_owned();
		};
		let item_end = item_end_rel + "</SharedString>".len();
		let elem = rest[..item_end].to_owned();

		let key = elem
			.find("md5=\"")
			.and_then(|p| {
				let after = &elem[p + 5..];
				after.find('"').map(|e| after[..e].to_owned())
			})
			.unwrap_or_else(|| elem.clone());

		entries.push((key, elem));
		cursor = &rest[item_end..];
	}

	if entries.len() <= 1 {
		return xml.to_owned();
	}

	entries.sort_by(|a, b| a.0.cmp(&b.0));

	let mut rebuilt = String::with_capacity(xml.len());
	rebuilt.push_str(&xml[..inner_start]);
	rebuilt.push('\n');
	for (_, elem) in entries {
		rebuilt.push_str("    ");
		rebuilt.push_str(&elem);
		rebuilt.push('\n');
	}
	rebuilt.push_str("  ");
	rebuilt.push_str(&xml[inner_end..]);
	rebuilt
}

/// Serializes an isolated single-root `WeakDom` into compact binary `.rbxm` bytes.
pub fn serialize_rbxm(isolated: &WeakDom) -> Result<Vec<u8>> {
	let root_children = isolated.root().children();
	let mut buf = Vec::new();
	rbx_binary::to_writer(&mut buf, isolated, root_children)?;
	Ok(buf)
}

/// Serializes an isolated single-root `WeakDom` into readable `.model.json` bytes.
pub fn serialize_json_model(
	isolated: &WeakDom,
	include_camera: bool,
	ignored_properties: &[String],
) -> Result<Vec<u8>> {
	let root_id = isolated.root().children()[0];

	fn build_node(
		dom: &WeakDom,
		id: Ref,
		is_root: bool,
		include_camera: bool,
		ignored_properties: &[String],
	) -> JsonModel {
		let inst = dom.get_by_ref(id).unwrap();
		let mut properties = BTreeMap::new();

		for (&prop, val) in &inst.properties {
			if is_volatile_property(&inst.class, prop.as_str(), include_camera, ignored_properties) {
				continue;
			}
			if is_default_property(&inst.class, prop.as_str(), val) {
				continue;
			}
			if let Variant::Ref(target) = val {
				if target.is_some() {
					if let Some(target_path) = crate::core::refs::build_canonical_path(dom, *target) {
						properties.insert(prop, UnresolvedValue::Ref(RefPath::new(target_path)));
					}
				}
				continue;
			}
			properties.insert(
				prop,
				UnresolvedValue::from_variant(val.clone(), &inst.class, prop.as_str()),
			);
		}

		let children = inst
			.children()
			.iter()
			.map(|&child_id| build_node(dom, child_id, false, include_camera, ignored_properties))
			.collect();

		JsonModel {
			name: if is_root { None } else { Some(inst.name.clone()) },
			class_name: Some(inst.class),
			properties,
			attributes: None,
			tags: Vec::new(),
			children,
		}
	}

	let model = build_node(isolated, root_id, true, include_camera, ignored_properties);
	serialize_json(&model)
}

/// Builds a deterministic SHA-256 content digest for an instance subtree (used for stable
/// ordering when disambiguating duplicate sibling names inside directories).
pub fn subtree_content_hash(dom: &WeakDom, id: Ref) -> String {
	let mut hasher = Sha256::new();

	fn hash_node(dom: &WeakDom, id: Ref, hasher: &mut Sha256) {
		let Some(inst) = dom.get_by_ref(id) else {
			return;
		};

		hasher.update(inst.class.as_bytes());
		hasher.update(b":");
		hasher.update(inst.name.as_bytes());
		hasher.update(b"\n");

		let mut sorted_props: Vec<(&str, &Variant)> = inst
			.properties
			.iter()
			.filter(|(k, _)| !VOLATILE_PROPERTIES.contains(&k.as_str()))
			.map(|(k, v)| (k.as_str(), v))
			.collect();
		sorted_props.sort_by_key(|(k, _)| *k);

		for (k, v) in sorted_props {
			hasher.update(k.as_bytes());
			hasher.update(b"=");
			// Skip raw random Ref values so hash stays deterministic across .rbxl saves
			if !matches!(v, Variant::Ref(_)) {
				hasher.update(format!("{v:?}").as_bytes());
			}
			hasher.update(b";");
		}

		for &child in inst.children() {
			hash_node(dom, child, hasher);
		}
	}

	hash_node(dom, id, &mut hasher);
	format!("{:x}", hasher.finalize())
}

/// Checks whether two `.rbxm` binary files represent the exact same semantic `WeakDom`
/// (prevents unnecessary binary churn in Git when `rbx_binary` internal ordering varies).
pub fn rbxm_semantically_equal(existing_bytes: &[u8], new_bytes: &[u8]) -> bool {
	if existing_bytes == new_bytes {
		return true;
	}

	let Ok(dom_a) = rbx_binary::from_reader(existing_bytes) else {
		return false;
	};
	let Ok(dom_b) = rbx_binary::from_reader(new_bytes) else {
		return false;
	};

	dom_nodes_equal(&dom_a, dom_a.root_ref(), &dom_b, dom_b.root_ref())
}

fn dom_nodes_equal(dom_a: &WeakDom, id_a: Ref, dom_b: &WeakDom, id_b: Ref) -> bool {
	let (Some(a), Some(b)) = (dom_a.get_by_ref(id_a), dom_b.get_by_ref(id_b)) else {
		return false;
	};

	if a.class != b.class || a.name != b.name || a.children().len() != b.children().len() {
		return false;
	}

	let props_a: BTreeMap<Ustr, &Variant> = a
		.properties
		.iter()
		.filter(|(k, _)| !VOLATILE_PROPERTIES.contains(&k.as_str()))
		.map(|(&k, v)| (k, v))
		.collect();
	let props_b: BTreeMap<Ustr, &Variant> = b
		.properties
		.iter()
		.filter(|(k, _)| !VOLATILE_PROPERTIES.contains(&k.as_str()))
		.map(|(&k, v)| (k, v))
		.collect();

	if props_a.len() != props_b.len() {
		return false;
	}

	for ((ka, va), (kb, vb)) in props_a.iter().zip(props_b.iter()) {
		if ka != kb {
			return false;
		}
		match (va, vb) {
			(Variant::Ref(ra), Variant::Ref(rb)) => {
				if ra.is_some() != rb.is_some() {
					return false;
				}
				if ra.is_some() {
					let pa = crate::core::refs::build_canonical_path(dom_a, *ra);
					let pb = crate::core::refs::build_canonical_path(dom_b, *rb);
					if pa != pb {
						return false;
					}
				}
			}
			_ => {
				if va != vb {
					return false;
				}
			}
		}
	}

	for (&ca, &cb) in a.children().iter().zip(b.children().iter()) {
		if !dom_nodes_equal(dom_a, ca, dom_b, cb) {
			return false;
		}
	}

	true
}

/// Builds a `WritableMetaData` for a directory, script, or sidecar `.meta.json`.
pub fn build_meta_json(
	class_name: Option<Ustr>,
	properties: BTreeMap<Ustr, UnresolvedValue>,
	refs: BTreeMap<String, String>,
	original_name: Option<String>,
) -> Result<Option<Vec<u8>>> {
	let data = WritableMetaData {
		class_name,
		properties,
		refs,
		keep_unknowns: None,
		original_name,
	};

	if data.is_empty() {
		return Ok(None);
	}

	Ok(Some(data.to_json_bytes()?))
}
