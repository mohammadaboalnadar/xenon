use rbx_dom_weak::{types::Ref, WeakDom};
use std::collections::HashSet;

use super::canonicalize::{is_default_property, is_non_serializable_property, is_volatile_property};
use crate::{
	project::{ModelFormat, SyncbackSettings},
	util,
};

/// Studio-internal engine plumbing services that should never be synced into Git.
/// Every other Roblox service is discovered automatically whenever it has any children
/// or any non-default properties.
pub const DEFAULT_IGNORED_SERVICES: &[&str] = &[
	"CoreGui",
	"CorePackages",
	"StudioData",
	"StudioService",
	"Selection",
	"ChangeHistoryService",
	"ScriptEditorService",
	"CSGDictionaryService",
	"NonReplicatedCSGDictionaryService",
	"Geometry",
	"ProcessInstancePhysicsService",
	"PluginGuiService",
	"PluginDebugService",
	"RobloxPluginGuiService",
	"DraggerService",
	"MemStorageService",
	"StartPageService",
	"ScriptRegistrationService",
	"VersionControlService",
	"TouchInputService",
	"VirtualInputManager",
	"VirtualUser",
	"AssetImportService",
	"StudioAssetService",
	"FilteredSelection",
	"SelectionHighlightManager",
	"DataModelSession",
	"GuidRegistryService",
	"MeshContentProvider",
	"SolidModelContentProvider",
	"HSRDataContentProvider",
	"ScriptContext",
	"TimerService",
	"Visit",
];

/// How an instance in the `.rbxl` DataModel should be materialized on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
	/// Skipped completely (ignored service, class, camera, or empty default service).
	Ignore,
	/// Directory on disk (+ `init.meta.json` if class != Folder or properties/refs exist).
	Directory,
	/// First-class `.luau` script file (or directory + `init.<kind>.luau` if it has children).
	Script,
	/// Compact binary `.rbxm` file (used for `Terrain` and standalone CSG operations).
	BinaryModel,
	/// Coalesced text/model file (`.rbxmx` by default, or `.model.json` / `.rbxm` per config).
	CoalescedModel(ModelFormat),
}

pub struct Classifier<'a> {
	dom: &'a WeakDom,
	settings: &'a SyncbackSettings,
	has_script_descendant: HashSet<Ref>,
}

impl<'a> Classifier<'a> {
	pub fn new(dom: &'a WeakDom, settings: &'a SyncbackSettings) -> Self {
		let mut has_script_descendant = HashSet::new();
		Self::compute_script_ancestors(dom, dom.root_ref(), settings, &mut has_script_descendant);

		Self {
			dom,
			settings,
			has_script_descendant,
		}
	}

	fn compute_script_ancestors(dom: &WeakDom, id: Ref, settings: &SyncbackSettings, out: &mut HashSet<Ref>) -> bool {
		let Some(inst) = dom.get_by_ref(id) else {
			return false;
		};

		let mut contains_script = false;

		for &child_id in inst.children() {
			let Some(child) = dom.get_by_ref(child_id) else {
				continue;
			};

			if Self::is_ignored_basic(child.class.as_str(), &child.name, settings) {
				continue;
			}

			let child_has = Self::compute_script_ancestors(dom, child_id, settings, out);
			if util::is_script(&child.class) || child_has {
				contains_script = true;
			}
		}

		if contains_script {
			out.insert(id);
		}

		contains_script
	}

	fn is_ignored_basic(class: &str, name: &str, settings: &SyncbackSettings) -> bool {
		if !settings.include_camera && class == "Camera" {
			return true;
		}
		if settings.ignore_classes.iter().any(|c| c == class) {
			return true;
		}
		if settings.ignore_names.iter().any(|n| n == name) {
			return true;
		}
		false
	}

	pub fn is_service_ignored(&self, service_class: &str, service_name: &str) -> bool {
		if DEFAULT_IGNORED_SERVICES.contains(&service_class) || DEFAULT_IGNORED_SERVICES.contains(&service_name) {
			return true;
		}
		if self
			.settings
			.ignore_services
			.iter()
			.any(|s| s == service_class || s == service_name)
		{
			return true;
		}
		Self::is_ignored_basic(service_class, service_name, self.settings)
	}

	/// Determines whether a top-level DataModel service should be included during Full-DataModel discovery:
	/// included if it is not ignored AND has at least one non-ignored child OR at least one non-default property.
	pub fn should_include_service(&self, service_id: Ref, already_in_project: bool) -> bool {
		let Some(inst) = self.dom.get_by_ref(service_id) else {
			return false;
		};

		if self.is_service_ignored(&inst.class, &inst.name) {
			return false;
		}

		// Always keep services already explicitly listed in default.project.json
		if already_in_project {
			return true;
		}

		// Has any non-ignored child?
		let has_non_ignored_child = inst.children().iter().any(|&child_id| {
			self.dom
				.get_by_ref(child_id)
				.is_some_and(|child| !Self::is_ignored_basic(&child.class, &child.name, self.settings))
		});

		if has_non_ignored_child {
			return true;
		}

		// Has any non-default, non-volatile, serializable property?
		inst.properties.iter().any(|(&prop, val)| {
			let prop_str = prop.as_str();
			!is_volatile_property(
				&inst.class,
				prop_str,
				self.settings.include_camera,
				&self.settings.ignore_properties,
			) && !is_non_serializable_property(&inst.class, prop_str)
				&& !is_default_property(&inst.class, prop_str, val)
		})
	}

	/// Classifies any non-root instance inside a synced tree given its DataModel path (e.g. `Workspace/Map/Door`).
	pub fn classify(&self, id: Ref, dm_rel_path: &str) -> NodeKind {
		let Some(inst) = self.dom.get_by_ref(id) else {
			return NodeKind::Ignore;
		};

		let class = inst.class.as_str();
		let name = inst.name.as_str();

		if Self::is_ignored_basic(class, name, self.settings) {
			return NodeKind::Ignore;
		}

		if self.settings.ignore_globs.iter().any(|g| g.matches(dm_rel_path)) {
			return NodeKind::Ignore;
		}

		// 1. Opaque binary-heavy classes -> compact .rbxm (unless containing scripts!)
		if is_binary_heavy_class(class) && !self.has_script_descendant.contains(&id) {
			return NodeKind::BinaryModel;
		}

		// 2. Scripts are always first-class .luau files
		if util::is_script(class) {
			return NodeKind::Script;
		}

		// 3. Explicit packPaths override (only safe if no script descendants)
		if !self.has_script_descendant.contains(&id) && self.settings.pack_paths.iter().any(|g| g.matches(dm_rel_path))
		{
			return NodeKind::CoalescedModel(self.settings.model_format);
		}

		// 4. Explicit expandPaths override, Services, Folders, or containers holding Scripts -> Directory
		if util::is_service(class)
			|| class == "Folder"
			|| self.has_script_descendant.contains(&id)
			|| self.settings.expand_paths.iter().any(|g| g.matches(dm_rel_path))
		{
			return NodeKind::Directory;
		}

		// 5. Pure non-script subtrees (Models, ScreenGuis, Parts, Tools, Effects) -> Coalesced text model
		NodeKind::CoalescedModel(self.settings.model_format)
	}

	pub fn has_non_ignored_children(&self, id: Ref, dm_rel_path: &str) -> bool {
		let Some(inst) = self.dom.get_by_ref(id) else {
			return false;
		};

		inst.children().iter().any(|&child_id| {
			let Some(child) = self.dom.get_by_ref(child_id) else {
				return false;
			};
			let child_path = format!("{dm_rel_path}/{}", child.name);
			self.classify(child_id, &child_path) != NodeKind::Ignore
		})
	}
}

pub fn is_binary_heavy_class(class: &str) -> bool {
	matches!(
		class,
		"Terrain" | "UnionOperation" | "PartOperation" | "IntersectOperation" | "NegateOperation"
	)
}
