use anyhow::{bail, Context, Result};
use log::debug;
use path_clean::PathClean;
use rbx_dom_weak::{
	types::{Ref, Variant},
	ustr, WeakDom,
};
use std::{
	collections::{BTreeMap, BTreeSet, HashMap, HashSet},
	fs,
	path::{Path, PathBuf},
};

use self::{
	canonicalize::{
		build_meta_json, extract_isolated_dom, filter_meta_properties, rbxm_semantically_equal,
		serialize_deterministic_rbxmx, serialize_json_model, serialize_rbxm, subtree_content_hash,
	},
	classifier::{Classifier, NodeKind},
};
use crate::{
	config::Config,
	core::refs::encode_segment,
	ext::PathExt,
	project::{ModelFormat, Project, ProjectNode, ProjectPath, SyncbackSettings},
};

pub mod canonicalize;
pub mod classifier;

#[cfg(windows)]
const FORBIDDEN_CHARACTERS: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

#[cfg(not(windows))]
const FORBIDDEN_CHARACTERS: [char; 1] = ['/'];

#[cfg(windows)]
const FORBIDDEN_FILE_NAMES: [&str; 22] = [
	"CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
	"LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Debug, Clone, Default)]
pub struct SyncbackOptions {
	pub dry_run: bool,
	pub create_missing_services: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SyncbackReport {
	pub added_files: Vec<PathBuf>,
	pub modified_files: Vec<PathBuf>,
	pub removed_files: Vec<PathBuf>,
	pub added_services: Vec<String>,
	pub unchanged_files: usize,
}

impl SyncbackReport {
	pub fn total_changes(&self) -> usize {
		self.added_files.len() + self.modified_files.len() + self.removed_files.len()
	}

	pub fn is_empty(&self) -> bool {
		self.total_changes() == 0 && self.added_services.is_empty()
	}
}

/// Parses a `.rbxl` or `.rbxlx` file into a `WeakDom`.
pub fn read_place_dom(place_path: &Path) -> Result<WeakDom> {
	let bytes = fs::read(place_path).with_context(|| format!("Failed to read place file {}", place_path.display()))?;
	let ext = place_path.get_ext().to_ascii_lowercase();

	if ext == "rbxlx" {
		Ok(rbx_xml::from_reader_default(bytes.as_slice())
			.with_context(|| format!("Failed to parse XML place {}", place_path.display()))?)
	} else if ext == "rbxl" {
		Ok(rbx_binary::from_reader(bytes.as_slice())
			.with_context(|| format!("Failed to parse binary place {}", place_path.display()))?)
	} else {
		bail!(
			"Unsupported place file extension '.{ext}' for {}. Expected .rbxl or .rbxlx",
			place_path.display()
		);
	}
}

/// Runs syncback from `rbxl_path` while pausing `core`'s VFS watcher and reconciling
/// the in-memory `Tree` afterward so Studio's own save never echoes back as `SyncChanges`.
pub fn syncback_into_core(rbxl_path: &Path, core: &crate::core::Core) -> Result<SyncbackReport> {
	let dom = read_place_dom(rbxl_path)?;
	let vfs = core.vfs();
	vfs.pause();

	let result = (|| -> Result<SyncbackReport> {
		let report = {
			let mut project = core.project();
			syncback_from_dom(
				&dom,
				&mut project,
				SyncbackOptions {
					dry_run: false,
					create_missing_services: true,
				},
			)?
		};

		if !report.is_empty() {
			core.reconcile_after_syncback()?;
		}

		Ok(report)
	})();

	vfs.resume();
	result
}

/// Runs Smart Hybrid Syncback from `place_path` (`.rbxl`/`.rbxlx`) into the workspace described by `project`.
pub fn syncback_from_place(
	place_path: &Path,
	project: &mut Project,
	options: SyncbackOptions,
) -> Result<SyncbackReport> {
	let dom = read_place_dom(place_path)?;
	syncback_from_dom(&dom, project, options)
}

/// Runs Smart Hybrid Syncback directly from an in-memory `WeakDom` (used by tests & `syncback_from_place`).
pub fn syncback_from_dom(dom: &WeakDom, project: &mut Project, options: SyncbackOptions) -> Result<SyncbackReport> {
	let settings = project.syncback.clone().unwrap_or_default();
	let legacy_scripts = project.legacy_scripts.unwrap_or(true);
	let use_lua_ext = Config::new().lua_extension;

	let classifier = Classifier::new(dom, &settings);

	// 1. Discover every service in DataModel that should be synced
	let mut service_targets: Vec<(Ref, String, PathBuf)> = Vec::new();
	let mut added_services = Vec::new();

	// Track explicit nested `$path` mounts inside `project.node` (e.g. Wally `ReplicatedStorage/Packages`)
	// so syncback never clobbers external package directories.
	let protected_dm_paths = collect_external_mount_paths(&project.node);

	for &service_id in dom.root().children() {
		let Some(service_inst) = dom.get_by_ref(service_id) else {
			continue;
		};

		let service_name = service_inst.name.clone();
		let existing_node = project.node.tree.get(&service_name);
		let already_in_project = existing_node.is_some();

		if !classifier.should_include_service(service_id, already_in_project) {
			continue;
		}

		let service_dir = if let Some(node) = existing_node {
			if let Some(p) = &node.path {
				project.path.with_file_name(p.path()).clean()
			} else {
				// Service defined inline in project.json without `$path` -> assign `src/<Service>`
				let rel = PathBuf::from("src").join(&service_name);
				project.workspace_dir.join(rel)
			}
		} else if options.create_missing_services {
			let rel = PathBuf::from("src").join(&service_name);
			added_services.push(service_name.clone());
			project.workspace_dir.join(rel)
		} else {
			continue;
		};

		service_targets.push((service_id, service_name, service_dir));
	}

	// Deterministic service ordering
	service_targets.sort_by(|a, b| a.1.cmp(&b.1));

	// 2. Plan deterministic directory filenames & build the exact global Ref -> Canonical Path map
	// matching the order `Tree` will have when reloaded from disk.
	let mut planned_dir_children: HashMap<Ref, Vec<PlannedChild>> = HashMap::new();
	let mut global_paths: HashMap<Ref, String> = HashMap::new();

	for &(service_id, ref service_name, _) in &service_targets {
		let service_dm_path = service_name.clone();
		let canonical_prefix = format!("$/{}", encode_segment(service_name));
		global_paths.insert(service_id, canonical_prefix.clone());

		plan_directory_tree(
			dom,
			service_id,
			&service_dm_path,
			&canonical_prefix,
			&classifier,
			&protected_dm_paths,
			legacy_scripts,
			use_lua_ext,
			&mut planned_dir_children,
			&mut global_paths,
		);
	}

	// 3. Emit desired virtual filesystem (`BTreeMap<PathBuf, Vec<u8>>`) and track managed roots
	let mut desired_files: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
	let mut managed_dirs: Vec<PathBuf> = Vec::new();
	let mut desired_dirs: BTreeSet<PathBuf> = BTreeSet::new();

	for &(service_id, ref service_name, ref service_dir) in &service_targets {
		managed_dirs.push(service_dir.clone());
		desired_dirs.insert(service_dir.clone());

		let service_inst = dom.get_by_ref(service_id).unwrap();
		let service_props = filter_meta_properties(
			&service_inst.class,
			&service_inst.properties,
			settings.include_camera,
			&settings.ignore_properties,
			&global_paths,
		);

		let class_override = if service_inst.class.as_str() != service_name.as_str() {
			Some(service_inst.class)
		} else {
			None
		};

		if let Some(meta_bytes) = build_meta_json(class_override, service_props, BTreeMap::new(), None)? {
			desired_files.insert(service_dir.join("init.meta.json"), meta_bytes);
		}

		emit_planned_children(
			dom,
			service_id,
			service_dir,
			&settings,
			legacy_scripts,
			&planned_dir_children,
			&global_paths,
			&mut desired_files,
			&mut desired_dirs,
		)?;
	}

	// 4. Update `project.node.tree` if new non-empty services were discovered
	let mut project_modified = false;
	for service_name in &added_services {
		let rel = PathBuf::from("src").join(service_name);
		project.node.tree.insert(
			service_name.clone(),
			ProjectNode {
				path: Some(ProjectPath::Required(rel)),
				..ProjectNode::default()
			},
		);
		project_modified = true;
	}

	// 5. Diff desired_files against existing files inside `managed_dirs` and apply minimal writes
	let mut report = SyncbackReport {
		added_services,
		..Default::default()
	};

	let mut existing_files = BTreeSet::new();
	for root_dir in &managed_dirs {
		if root_dir.exists() {
			collect_existing_files(root_dir, &mut existing_files)?;
		}
	}

	// Write added & modified files
	for (path, desired_bytes) in &desired_files {
		if existing_files.contains(path) {
			let current_bytes = fs::read(path)?;
			let is_same = if path.get_ext().eq_ignore_ascii_case("rbxm") {
				rbxm_semantically_equal(&current_bytes, desired_bytes)
			} else {
				current_bytes == *desired_bytes
			};

			if is_same {
				report.unchanged_files += 1;
			} else {
				if !options.dry_run {
					if let Some(parent) = path.parent() {
						fs::create_dir_all(parent)?;
					}
					fs::write(path, desired_bytes)?;
				}
				report.modified_files.push(path.clone());
			}
		} else {
			if !options.dry_run {
				if let Some(parent) = path.parent() {
					fs::create_dir_all(parent)?;
				}
				fs::write(path, desired_bytes)?;
			}
			report.added_files.push(path.clone());
		}
	}

	// Ensure empty service/folder directories exist even if they have no files inside
	if !options.dry_run {
		for dir in &desired_dirs {
			if !dir.exists() {
				fs::create_dir_all(dir)?;
			}
		}
	}

	// Delete stale files inside managed_dirs that are no longer in desired_files
	let move_to_bin = Config::new().move_to_bin;
	for existing_path in &existing_files {
		if !desired_files.contains_key(existing_path) {
			// Skip `.gitkeep` placeholders
			if existing_path.get_name() == ".gitkeep" {
				continue;
			}
			if !options.dry_run {
				if move_to_bin {
					trash::delete(existing_path).ok();
				} else {
					fs::remove_file(existing_path)?;
				}
			}
			report.removed_files.push(existing_path.clone());
		}
	}

	// Prune empty stale directories inside managed_dirs
	if !options.dry_run {
		for root_dir in &managed_dirs {
			if root_dir.exists() {
				prune_stale_dirs(root_dir, &desired_dirs)?;
			}
		}
	}

	if project_modified && !options.dry_run {
		project.save(&project.path)?;
		debug!("Updated project file with newly discovered services");
	}

	Ok(report)
}

#[derive(Debug, Clone)]
struct PlannedChild {
	id: Ref,
	kind: NodeKind,
	has_children: bool,
	/// Disk stem (e.g. `"Door"`, `"Door__2"`), guaranteed unique within parent directory
	disk_stem: String,
	/// Full filename/dirname inside parent directory (used to sort alphabetically to match `read_dir`)
	sort_key: String,
	/// Set when `disk_stem` differs from the Roblox `Instance.Name`
	original_name: Option<String>,
	/// Script file suffix if `kind == NodeKind::Script` (e.g. `".server.luau"`)
	script_suffix: Option<String>,
}

fn collect_external_mount_paths(root: &ProjectNode) -> HashSet<String> {
	let mut mounts = HashSet::new();

	fn walk(node: &ProjectNode, prefix: &str, depth: usize, mounts: &mut HashSet<String>) {
		for (name, child) in &node.tree {
			let path = if prefix.is_empty() {
				name.clone()
			} else {
				format!("{prefix}/{name}")
			};
			// Depth >= 1 means a sub-mount inside a service (e.g. ReplicatedStorage/Packages)
			if depth >= 1 && child.path.is_some() {
				mounts.insert(path.clone());
			}
			walk(child, &path, depth + 1, mounts);
		}
	}

	walk(root, "", 0, &mut mounts);
	mounts
}

#[allow(clippy::too_many_arguments)]
fn plan_directory_tree(
	dom: &WeakDom,
	parent_id: Ref,
	parent_dm_path: &str,
	parent_canonical_path: &str,
	classifier: &Classifier<'_>,
	protected_dm_paths: &HashSet<String>,
	legacy_scripts: bool,
	use_lua_ext: bool,
	planned_map: &mut HashMap<Ref, Vec<PlannedChild>>,
	global_paths: &mut HashMap<Ref, String>,
) {
	let Some(parent_inst) = dom.get_by_ref(parent_id) else {
		return;
	};

	// Gather non-ignored children
	let mut raw_children = Vec::new();
	for &child_id in parent_inst.children() {
		let Some(child) = dom.get_by_ref(child_id) else {
			continue;
		};
		let dm_rel_path = format!("{parent_dm_path}/{}", child.name);
		if protected_dm_paths.contains(&dm_rel_path) {
			continue;
		}
		let kind = classifier.classify(child_id, &dm_rel_path);
		if kind == NodeKind::Ignore {
			continue;
		}
		let has_children = match kind {
			NodeKind::Directory => true,
			NodeKind::Script => classifier.has_non_ignored_children(child_id, &dm_rel_path),
			_ => false,
		};
		let hash = subtree_content_hash(dom, child_id);
		raw_children.push((
			child_id,
			child.name.clone(),
			child.class,
			kind,
			has_children,
			dm_rel_path,
			hash,
		));
	}

	// Group children by sanitized stem to assign deterministic unique disk stems
	let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
	let sanitized_stems: Vec<(String, bool)> = raw_children
		.iter()
		.map(|(_, name, _, _, _, _, _)| sanitize_stem(name))
		.collect();

	for (idx, (stem, _)) in sanitized_stems.iter().enumerate() {
		groups.entry(stem.to_lowercase()).or_default().push(idx);
	}

	let mut planned: Vec<PlannedChild> = Vec::with_capacity(raw_children.len());
	let mut used_lowercase_stems: HashSet<String> = HashSet::new();

	// For each collision group, sort deterministically by (class, content_hash, original_index)
	for mut indices in groups.into_values() {
		if indices.len() > 1 {
			indices.sort_by(|&a, &b| {
				raw_children[a]
					.2
					.cmp(&raw_children[b].2)
					.then_with(|| raw_children[a].6.cmp(&raw_children[b].6))
					.then_with(|| a.cmp(&b))
			});
		}

		for (dup_i, idx) in indices.into_iter().enumerate() {
			let (child_id, ref orig_name, class, kind, has_children, _, _) = raw_children[idx];
			let (base_stem, was_sanitized) = &sanitized_stems[idx];

			let mut disk_stem = if dup_i == 0 {
				base_stem.clone()
			} else {
				format!("{base_stem}__{}", dup_i + 1)
			};

			// Ensure case-insensitive uniqueness across all siblings (Windows NTFS)
			let mut suffix_num = dup_i + 2;
			while used_lowercase_stems.contains(&disk_stem.to_lowercase()) {
				disk_stem = format!("{base_stem}__{suffix_num}");
				suffix_num += 1;
			}
			used_lowercase_stems.insert(disk_stem.to_lowercase());

			let original_name = if *was_sanitized || disk_stem != *orig_name {
				Some(orig_name.clone())
			} else {
				None
			};

			let inst = dom.get_by_ref(child_id).unwrap();
			let script_suffix = if kind == NodeKind::Script {
				Some(script_suffix_for(
					class.as_str(),
					&inst.properties,
					legacy_scripts,
					use_lua_ext,
				))
			} else {
				None
			};

			let sort_key = match kind {
				NodeKind::Directory => disk_stem.clone(),
				NodeKind::Script => {
					if has_children {
						disk_stem.clone()
					} else {
						format!("{disk_stem}{}", script_suffix.as_deref().unwrap_or(".luau"))
					}
				}
				NodeKind::BinaryModel => format!("{disk_stem}.rbxm"),
				NodeKind::CoalescedModel(ModelFormat::Rbxmx) => format!("{disk_stem}.rbxmx"),
				NodeKind::CoalescedModel(ModelFormat::JsonModel) => format!("{disk_stem}.model.json"),
				NodeKind::CoalescedModel(ModelFormat::Rbxm) => format!("{disk_stem}.rbxm"),
				NodeKind::Ignore => unreachable!(),
			};

			planned.push(PlannedChild {
				id: child_id,
				kind,
				has_children,
				disk_stem,
				sort_key,
				original_name,
				script_suffix,
			});
		}
	}

	// Sort planned children in exact alphabetical filename order so canonical paths match `dir::read_dir`
	planned.sort_by(|a, b| a.sort_key.cmp(&b.sort_key));

	// Assign canonical paths for every planned child and its descendants
	let mut name_totals: HashMap<&str, usize> = HashMap::new();
	for item in &planned {
		let name = dom.get_by_ref(item.id).unwrap().name.as_str();
		*name_totals.entry(name).or_default() += 1;
	}
	let mut name_seen: HashMap<&str, usize> = HashMap::new();

	for item in &planned {
		let inst = dom.get_by_ref(item.id).unwrap();
		let name = inst.name.as_str();
		let idx = *name_seen.get(name).unwrap_or(&0);
		name_seen.insert(name, idx + 1);

		let seg = if name_totals[name] > 1 {
			format!("{}[{idx}]", encode_segment(name))
		} else {
			encode_segment(name)
		};
		let child_canonical = format!("{parent_canonical_path}/{seg}");
		let child_dm_path = format!("{parent_dm_path}/{name}");

		global_paths.insert(item.id, child_canonical.clone());

		match item.kind {
			NodeKind::Directory | NodeKind::Script if item.has_children => {
				plan_directory_tree(
					dom,
					item.id,
					&child_dm_path,
					&child_canonical,
					classifier,
					protected_dm_paths,
					legacy_scripts,
					use_lua_ext,
					planned_map,
					global_paths,
				);
			}
			NodeKind::BinaryModel | NodeKind::CoalescedModel(_) => {
				register_coalesced_descendant_paths(dom, item.id, &child_canonical, global_paths);
			}
			_ => {}
		}
	}

	planned_map.insert(parent_id, planned);
}

fn register_coalesced_descendant_paths(
	dom: &WeakDom,
	parent_id: Ref,
	parent_canonical: &str,
	global_paths: &mut HashMap<Ref, String>,
) {
	let Some(parent) = dom.get_by_ref(parent_id) else {
		return;
	};

	let mut name_totals: HashMap<&str, usize> = HashMap::new();
	for &child_id in parent.children() {
		if let Some(child) = dom.get_by_ref(child_id) {
			*name_totals.entry(child.name.as_str()).or_default() += 1;
		}
	}
	let mut name_seen: HashMap<&str, usize> = HashMap::new();

	for &child_id in parent.children() {
		let Some(child) = dom.get_by_ref(child_id) else {
			continue;
		};
		let name = child.name.as_str();
		let idx = *name_seen.get(name).unwrap_or(&0);
		name_seen.insert(name, idx + 1);

		let seg = if name_totals[name] > 1 {
			format!("{}[{idx}]", encode_segment(name))
		} else {
			encode_segment(name)
		};
		let child_canonical = format!("{parent_canonical}/{seg}");
		global_paths.insert(child_id, child_canonical.clone());

		register_coalesced_descendant_paths(dom, child_id, &child_canonical, global_paths);
	}
}

#[allow(clippy::too_many_arguments)]
fn emit_planned_children(
	dom: &WeakDom,
	parent_id: Ref,
	parent_dir: &Path,
	settings: &SyncbackSettings,
	legacy_scripts: bool,
	planned_map: &HashMap<Ref, Vec<PlannedChild>>,
	global_paths: &HashMap<Ref, String>,
	desired_files: &mut BTreeMap<PathBuf, Vec<u8>>,
	desired_dirs: &mut BTreeSet<PathBuf>,
) -> Result<()> {
	let Some(children) = planned_map.get(&parent_id) else {
		return Ok(());
	};

	for child in children {
		let inst = dom.get_by_ref(child.id).unwrap();

		match child.kind {
			NodeKind::Directory => {
				let dir_path = parent_dir.join(&child.disk_stem);
				desired_dirs.insert(dir_path.clone());

				let props = filter_meta_properties(
					&inst.class,
					&inst.properties,
					settings.include_camera,
					&settings.ignore_properties,
					global_paths,
				);

				let class_name = if inst.class.as_str() != "Folder" {
					Some(inst.class)
				} else {
					None
				};

				if let Some(meta_bytes) =
					build_meta_json(class_name, props, BTreeMap::new(), child.original_name.clone())?
				{
					desired_files.insert(dir_path.join("init.meta.json"), meta_bytes);
				}

				emit_planned_children(
					dom,
					child.id,
					&dir_path,
					settings,
					legacy_scripts,
					planned_map,
					global_paths,
					desired_files,
					desired_dirs,
				)?;
			}

			NodeKind::Script => {
				let suffix = child.script_suffix.as_deref().unwrap_or(".luau");
				let source_text = match inst.properties.get(&ustr("Source")) {
					Some(Variant::String(s)) => s.replace("\r\n", "\n"),
					_ => String::new(),
				};

				// Remove Source and implied RunContext from extra meta properties
				let mut extra_props = inst.properties.clone();
				extra_props.remove(&ustr("Source"));
				if should_omit_run_context(inst.class.as_str(), &extra_props, legacy_scripts) {
					extra_props.remove(&ustr("RunContext"));
				}

				let filtered_props = filter_meta_properties(
					&inst.class,
					&extra_props,
					settings.include_camera,
					&settings.ignore_properties,
					global_paths,
				);

				if child.has_children {
					let dir_path = parent_dir.join(&child.disk_stem);
					desired_dirs.insert(dir_path.clone());

					desired_files.insert(dir_path.join(format!("init{suffix}")), source_text.into_bytes());

					if let Some(meta_bytes) =
						build_meta_json(None, filtered_props, BTreeMap::new(), child.original_name.clone())?
					{
						desired_files.insert(dir_path.join("init.meta.json"), meta_bytes);
					}

					emit_planned_children(
						dom,
						child.id,
						&dir_path,
						settings,
						legacy_scripts,
						planned_map,
						global_paths,
						desired_files,
						desired_dirs,
					)?;
				} else {
					let script_path = parent_dir.join(format!("{}{suffix}", child.disk_stem));
					desired_files.insert(script_path, source_text.into_bytes());

					if let Some(meta_bytes) =
						build_meta_json(None, filtered_props, BTreeMap::new(), child.original_name.clone())?
					{
						let meta_path = parent_dir.join(format!("{}.meta.json", child.disk_stem));
						desired_files.insert(meta_path, meta_bytes);
					}
				}
			}

			NodeKind::BinaryModel => {
				let (isolated, cross_refs) = extract_isolated_dom(
					dom,
					child.id,
					settings.include_camera,
					&settings.ignore_properties,
					global_paths,
				);
				let bytes = serialize_rbxm(&isolated)?;
				desired_files.insert(parent_dir.join(format!("{}.rbxm", child.disk_stem)), bytes);

				if let Some(meta_bytes) =
					build_meta_json(None, BTreeMap::new(), cross_refs, child.original_name.clone())?
				{
					desired_files.insert(parent_dir.join(format!("{}.meta.json", child.disk_stem)), meta_bytes);
				}
			}

			NodeKind::CoalescedModel(format) => {
				let (isolated, cross_refs) = extract_isolated_dom(
					dom,
					child.id,
					settings.include_camera,
					&settings.ignore_properties,
					global_paths,
				);

				let (ext, bytes) = match format {
					ModelFormat::Rbxmx => ("rbxmx", serialize_deterministic_rbxmx(&isolated)?),
					ModelFormat::JsonModel => (
						"model.json",
						serialize_json_model(&isolated, settings.include_camera, &settings.ignore_properties)?,
					),
					ModelFormat::Rbxm => ("rbxm", serialize_rbxm(&isolated)?),
				};

				desired_files.insert(parent_dir.join(format!("{}.{ext}", child.disk_stem)), bytes);

				if let Some(meta_bytes) =
					build_meta_json(None, BTreeMap::new(), cross_refs, child.original_name.clone())?
				{
					desired_files.insert(parent_dir.join(format!("{}.meta.json", child.disk_stem)), meta_bytes);
				}
			}

			NodeKind::Ignore => {}
		}
	}

	Ok(())
}

fn script_suffix_for(class: &str, properties: &crate::Properties, legacy_scripts: bool, use_lua_ext: bool) -> String {
	let ext = if use_lua_ext { "lua" } else { "luau" };
	let run_context = match properties.get(&ustr("RunContext")) {
		Some(Variant::Enum(e)) => e.to_u32(),
		_ => 0,
	};

	match class {
		"ModuleScript" => format!(".{ext}"),
		"LocalScript" => {
			if legacy_scripts {
				format!(".client.{ext}")
			} else {
				format!(".local.{ext}")
			}
		}
		"Script" => {
			if legacy_scripts {
				format!(".server.{ext}")
			} else {
				match run_context {
					1 => format!(".server.{ext}"),
					2 => format!(".client.{ext}"),
					_ => format!(".legacy.{ext}"),
				}
			}
		}
		_ => format!(".{ext}"),
	}
}

fn should_omit_run_context(class: &str, properties: &crate::Properties, legacy_scripts: bool) -> bool {
	if class != "Script" {
		return true;
	}
	let run_context = match properties.get(&ustr("RunContext")) {
		Some(Variant::Enum(e)) => e.to_u32(),
		_ => return true,
	};

	if legacy_scripts {
		// In legacy mode, `.server.luau` implies RunContext = Legacy (0).
		// Keep explicit RunContext in `.meta.json` when it is Server (1), Client (2), or Plugin (3).
		run_context == 0
	} else {
		// In non-legacy mode, suffixes map 0 -> .legacy, 1 -> .server, 2 -> .client; keep Plugin (3) explicit.
		run_context <= 2
	}
}

/// Sanitizes an instance name into a safe cross-platform filesystem stem.
/// Returns `(sanitized_stem, was_modified)`.
pub fn sanitize_stem(original: &str) -> (String, bool) {
	let mut stem = original.to_owned();

	if stem.len() > 200 {
		stem.truncate(200);
	}

	let mut cleaned = String::with_capacity(stem.len());
	for ch in stem.chars() {
		if FORBIDDEN_CHARACTERS.contains(&ch) || ch.is_control() {
			cleaned.push('_');
		} else {
			cleaned.push(ch);
		}
	}
	stem = cleaned;

	#[cfg(windows)]
	while stem.ends_with('.') || stem.ends_with(' ') {
		stem.pop();
	}

	if stem.is_empty() || stem == "." || stem == ".." {
		stem = "EmptyName".to_owned();
	}

	// Avoid colliding with reserved Xenon child filenames (`init`, `default.project`, etc.)
	let lower = stem.to_ascii_lowercase();
	if lower == "init"
		|| lower.ends_with(".server")
		|| lower.ends_with(".client")
		|| lower.ends_with(".legacy")
		|| lower.ends_with(".local")
		|| lower.ends_with(".meta")
		|| lower.ends_with(".model")
		|| lower.ends_with(".project")
	{
		stem.push_str("_inst");
	}

	#[cfg(windows)]
	{
		let upper = stem.to_ascii_uppercase();
		if FORBIDDEN_FILE_NAMES.contains(&upper.as_str()) {
			stem.push('_');
		}
	}

	let modified = stem != original;
	(stem, modified)
}

fn collect_existing_files(dir: &Path, out: &mut BTreeSet<PathBuf>) -> Result<()> {
	for entry in fs::read_dir(dir)? {
		let entry = entry?;
		let path = entry.path();
		if path.is_dir() {
			collect_existing_files(&path, out)?;
		} else {
			out.insert(path);
		}
	}
	Ok(())
}

fn prune_stale_dirs(dir: &Path, desired_dirs: &BTreeSet<PathBuf>) -> Result<bool> {
	let mut has_entries = false;

	for entry in fs::read_dir(dir)? {
		let entry = entry?;
		let path = entry.path();
		if path.is_dir() {
			if prune_stale_dirs(&path, desired_dirs)? {
				has_entries = true;
			}
		} else {
			has_entries = true;
		}
	}

	if !has_entries && !desired_dirs.contains(dir) {
		fs::remove_dir(dir)?;
		return Ok(false);
	}

	Ok(true)
}
