use anyhow::{bail, Result};
use log::trace;
use rbx_dom_weak::{
	types::{ContentType, Ref, Variant},
	Ustr,
};
use serde::Serialize;
use snapshot::AddedSnapshot;
use std::{
	fs::File,
	io::BufWriter,
	path::{Path, PathBuf},
	sync::{
		atomic::{AtomicBool, Ordering},
		Arc, Mutex, MutexGuard,
	},
};

use self::{
	control::ControlState,
	meta::{Meta, SourceEntry},
	processor::{read, Processor},
	queue::Queue,
	refs::RefDiagnostic,
	tree::Tree,
};
use crate::{
	core::snapshot::Snapshot,
	lock,
	middleware::new_snapshot,
	project::{Project, ProjectDetails},
	server, util,
	vfs::Vfs,
};

pub mod changes;
pub mod control;
pub mod helpers;
pub mod meta;
pub mod processor;
pub mod queue;
pub mod refs;
pub mod snapshot;
pub mod syncback;
pub mod tree;

/// Diagnostic emitted by `Core::audit_place` prior to publishing.
#[derive(Debug, Clone)]
pub struct AuditReport {
	pub unresolved_refs: Vec<RefDiagnostic>,
	pub local_asset_uris: Vec<String>,
}

impl AuditReport {
	pub fn has_issues(&self) -> bool {
		!self.unresolved_refs.is_empty() || !self.local_asset_uris.is_empty()
	}
}

pub struct Core {
	project: Arc<Mutex<Project>>,
	tree: Arc<Mutex<Tree>>,
	queue: Arc<Queue>,
	processor: Arc<Processor>,
	vfs: Arc<Vfs>,
	control: Arc<ControlState>,
	is_managed_local: Arc<AtomicBool>,
	ref_diagnostics: Mutex<Vec<RefDiagnostic>>,
}

impl Core {
	#[profiling::function]
	pub fn new(project: Project, watch: bool) -> Result<Self> {
		Self::new_with_mode(project, watch, false)
	}

	pub fn new_managed(project: Project, watch: bool) -> Result<Self> {
		Self::new_with_mode(project, watch, true)
	}

	fn new_with_mode(project: Project, watch: bool, managed_local: bool) -> Result<Self> {
		profiling::start_frame!();

		trace!("Initializing VFS");

		let vfs = Vfs::new(watch);

		trace!("Snapshotting root project");

		let meta = Meta::from_project(&project);
		let snapshot = new_snapshot(&project.path, &meta.context, &vfs)?.expect(
			"Failed to snapshot root project. \
		Note that projects cannot be empty. \
		If you are using custom sync rules make sure you have one with the `Project` type. \
		Otherwise, this is a bug.",
		);

		trace!("Building Tree, resolving Refs, and initializing Queue");

		let vfs = Arc::new(vfs);
		let mut tree_inner = Tree::new(snapshot);
		let (_, diagnostics) = refs::resolve_all(&mut tree_inner);

		let tree = Arc::new(Mutex::new(tree_inner));
		let queue = Arc::new(Queue::new());
		let control = Arc::new(ControlState::new());
		let is_managed_local = Arc::new(AtomicBool::new(managed_local));

		trace!("Starting Processor");

		let project = Arc::new(Mutex::new(project));
		let processor = Arc::new(Processor::new(
			queue.clone(),
			tree.clone(),
			vfs.clone(),
			project.clone(),
			is_managed_local.clone(),
		));

		trace!("Core initialized successfully!");

		Ok(Core {
			project,
			tree,
			queue,
			processor,
			vfs,
			control,
			is_managed_local,
			ref_diagnostics: Mutex::new(diagnostics),
		})
	}

	pub fn control(&self) -> Arc<ControlState> {
		self.control.clone()
	}

	pub fn is_managed_local(&self) -> bool {
		self.is_managed_local.load(Ordering::Relaxed)
	}

	pub fn name(&self) -> String {
		self.project().name.clone()
	}

	pub fn host(&self) -> Option<String> {
		self.project().host.clone()
	}

	pub fn port(&self) -> Option<u16> {
		self.project().port
	}

	pub fn project(&self) -> MutexGuard<'_, Project> {
		lock!(self.project)
	}

	pub fn tree(&self) -> MutexGuard<'_, Tree> {
		lock!(self.tree)
	}

	pub fn queue(&self) -> Arc<Queue> {
		self.queue.clone()
	}

	pub fn processor(&self) -> Arc<Processor> {
		self.processor.clone()
	}

	pub fn vfs(&self) -> Arc<Vfs> {
		self.vfs.clone()
	}

	pub fn ref_diagnostics(&self) -> Vec<RefDiagnostic> {
		lock!(self.ref_diagnostics).clone()
	}

	/// Audits the assembled DOM for dangling cross-file `Ref`s and local `rbxasset://` URIs
	/// that will not resolve on Roblox Cloud servers.
	pub fn audit_place(&self) -> AuditReport {
		let tree = self.tree();
		let dom = tree.inner();
		let mut local_asset_uris = Vec::new();

		fn walk_audit(dom: &rbx_dom_weak::WeakDom, id: Ref, out: &mut Vec<String>) {
			let Some(inst) = dom.get_by_ref(id) else {
				return;
			};

			for (prop, val) in &inst.properties {
				let uri = match val {
					Variant::Content(c) => match c.value() {
						ContentType::Uri(u) => Some(u.as_str()),
						_ => None,
					},
					Variant::ContentId(c) => Some(c.as_str()),
					_ => None,
				};

				if let Some(uri) = uri {
					// Ignore Roblox built-in fonts/textures under rbxasset://fonts or rbxasset://textures
					if uri.starts_with("rbxasset://")
						&& !uri.starts_with("rbxasset://fonts/")
						&& !uri.starts_with("rbxasset://textures/")
						&& !uri.starts_with("rbxasset://sounds/")
						&& !uri.starts_with("rbxasset://sky/")
					{
						let path = refs::build_canonical_path(dom, id).unwrap_or_else(|| inst.name.clone());
						out.push(format!("{path}.{prop} = {uri}"));
					}
				}
			}

			for &child in inst.children() {
				walk_audit(dom, child, out);
			}
		}

		walk_audit(dom, dom.root_ref(), &mut local_asset_uris);

		AuditReport {
			unresolved_refs: self.ref_diagnostics(),
			local_asset_uris,
		}
	}

	/// Refreshes the in-memory `Tree` and `Project` after an automated `.rbxl` syncback
	/// WITHOUT echoing `SyncChanges` back to Studio, then notifies Studio to silently
	/// rehydrate instance Refs so newly created Studio instances can immediately receive IDE edits.
	pub fn reconcile_after_syncback(&self) -> Result<()> {
		{
			let mut project = lock!(self.project);
			project.reload()?;
		}

		{
			let mut tree = lock!(self.tree);
			let root_id = tree.root_ref();
			let _ = read::process_changes(root_id, &mut tree, &self.vfs);
			let (_, diagnostics) = refs::resolve_all(&mut tree);
			*lock!(self.ref_diagnostics) = diagnostics;
		}

		let details = {
			let project = lock!(self.project);
			let tree = lock!(self.tree);
			ProjectDetails::from_project(&project, &tree, self.is_managed_local())
		};

		let _ = self.queue.push(server::SyncDetails(details), None);
		let _ = self.queue.push(
			server::Rehydrate {
				reason: "Synced from Studio save".to_owned(),
			},
			None,
		);
		let _ = self.queue.push(server::SyncbackChanges(), Some(0));

		Ok(())
	}

	/// Create snapshot of the tree or a subtree
	pub fn snapshot(&self, instance: Ref) -> Option<AddedSnapshot> {
		let tree = self.tree();

		fn walk(children: &[Ref], tree: &Tree) -> Vec<Snapshot> {
			let mut snapshot_children = Vec::new();

			for child in children {
				let meta = tree.get_meta(*child).unwrap();
				let child = tree.get_instance(*child).unwrap();

				let snapshot = Snapshot::new()
					.with_id(child.referent())
					.with_name(&child.name)
					.with_class(&child.class)
					.with_properties(child.properties.clone())
					.with_children(walk(child.children(), tree))
					.with_meta(meta.clone());

				snapshot_children.push(snapshot);
			}

			snapshot_children
		}

		let root = if instance.is_some() {
			tree.get_instance(instance)?
		} else {
			tree.root()
		};
		let meta = tree.get_meta(root.referent()).unwrap();

		Some(
			Snapshot::new()
				.with_id(root.referent())
				.with_name(&root.name)
				.with_class(&root.class)
				.with_properties(root.properties.clone())
				.with_children(walk(root.children(), &tree))
				.with_meta(meta.clone())
				.as_new(root.parent()),
		)
	}

	/// Build the tree into a file, either XML or binary
	pub fn build(&self, path: &Path, xml: bool) -> Result<()> {
		if let Some(parent) = path.parent() {
			if !parent.as_os_str().is_empty() && !parent.exists() {
				std::fs::create_dir_all(parent)?;
			}
		}

		let writer = BufWriter::new(File::create(path)?);
		let tree = lock!(&self.tree);

		let root_refs = if self.project().is_place() {
			tree.place_root_refs().to_vec()
		} else {
			vec![tree.root_ref()]
		};

		if xml {
			rbx_xml::to_writer_default(writer, tree.inner(), &root_refs)?;
		} else {
			rbx_binary::to_writer(writer, tree.inner(), &root_refs)?;
		}

		Ok(())
	}

	/// Build the tree directly into an in-memory binary `.rbxl`/`.rbxm` buffer (for Open Cloud publishing)
	pub fn build_to_vec(&self) -> Result<Vec<u8>> {
		let mut buffer = Vec::new();
		let tree = lock!(&self.tree);

		let root_refs = if self.project().is_place() {
			tree.place_root_refs().to_vec()
		} else {
			vec![tree.root_ref()]
		};

		rbx_binary::to_writer(&mut buffer, tree.inner(), &root_refs)?;

		Ok(buffer)
	}

	/// Write sourcemap of the tree
	pub fn sourcemap(&self, path: Option<PathBuf>, non_scripts: bool) -> Result<()> {
		let tree = lock!(&self.tree);
		let dom = tree.inner();

		let workspace_dir = &self.project().workspace_dir;

		fn walk(tree: &Tree, id: Ref, workspace_dir: &Path, non_scripts: bool) -> Option<SourcemapNode> {
			let instance = tree.get_instance(id).unwrap();

			let children: Vec<SourcemapNode> = instance
				.children()
				.iter()
				.filter_map(|&child_id| walk(tree, child_id, workspace_dir, non_scripts))
				.collect();

			if children.is_empty() && (!non_scripts && !util::is_script(&instance.class)) {
				return None;
			}

			let file_paths = tree.get_meta(id).map_or(Vec::new(), |meta| {
				meta.source
					.relevant()
					.iter()
					.filter_map(|entry| match entry {
						SourceEntry::File(path) | SourceEntry::Data(path) | SourceEntry::Project(path) => {
							Some(path.strip_prefix(workspace_dir).unwrap_or(path).to_owned())
						}
						_ => None,
					})
					.collect()
			});

			Some(SourcemapNode {
				name: instance.name.clone(),
				class_name: instance.class,
				file_paths,
				children,
			})
		}

		let sourcemap = walk(&tree, dom.root_ref(), workspace_dir, non_scripts);

		if let Some(path) = path {
			let writer = BufWriter::new(File::create(path)?);
			serde_json::to_writer(writer, &sourcemap)?;
		} else {
			println!("{}", serde_json::to_string(&sourcemap)?);
		}

		Ok(())
	}

	pub fn open(&self, instance: Ref) -> Result<()> {
		let tree = self.tree();

		let mut sources = if let Some(meta) = tree.get_meta(instance) {
			meta.source.relevant().to_owned()
		} else {
			Vec::new()
		};

		sources.sort_by_key(|source| source.index());

		if let Some(source) = sources.first() {
			open::that(source.path())?;
			Ok(())
		} else {
			bail!("No matching file was found")
		}
	}
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SourcemapNode {
	name: String,
	class_name: Ustr,
	#[serde(skip_serializing_if = "Vec::is_empty")]
	file_paths: Vec<PathBuf>,
	#[serde(skip_serializing_if = "Vec::is_empty")]
	children: Vec<SourcemapNode>,
}
