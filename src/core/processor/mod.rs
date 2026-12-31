use anyhow::Result;
use log::{debug, error, info, trace, warn};
use std::{
	sync::{
		atomic::{AtomicBool, Ordering},
		Arc, Mutex,
	},
	thread::Builder,
};

use super::{changes::Changes, queue::Queue, tree::Tree};
use crate::{
	constants::BLACKLISTED_PATHS,
	lock,
	project::{Project, ProjectDetails},
	server,
	vfs::{Vfs, VfsEvent},
	xenon_error, xenon_warn,
};

pub mod read;

pub struct Processor;

impl Processor {
	pub fn new(
		queue: Arc<Queue>,
		tree: Arc<Mutex<Tree>>,
		vfs: Arc<Vfs>,
		project: Arc<Mutex<Project>>,
		is_managed_local: Arc<AtomicBool>,
	) -> Self {
		let handler = Arc::new(Handler {
			queue,
			tree,
			vfs: vfs.clone(),
			project,
			is_managed_local,
		});

		Builder::new()
			.name("processor".into())
			.spawn(move || -> Result<()> {
				let vfs_receiver = vfs.receiver();

				loop {
					let event = vfs_receiver.recv()?;
					handler.on_vfs_event(event);
				}
			})
			.unwrap();

		Self
	}
}

struct Handler {
	queue: Arc<Queue>,
	tree: Arc<Mutex<Tree>>,
	vfs: Arc<Vfs>,
	project: Arc<Mutex<Project>>,
	is_managed_local: Arc<AtomicBool>,
}

impl Handler {
	#[profiling::function]
	fn on_vfs_event(&self, event: VfsEvent) {
		profiling::start_frame!();

		trace!("Received VFS event: {event:?}");

		let mut tree = lock!(self.tree);
		let path = event.path();

		if BLACKLISTED_PATHS
			.iter()
			.any(|blacklisted| path.components().any(|c| c.as_os_str() == *blacklisted))
		{
			trace!("Processing of {path:?} aborted: blacklisted");
			return;
		}

		let (changes, reload_reasons) = {
			let ids = {
				let mut current_path = path;

				loop {
					if let Some(ids) = tree.get_ids(current_path) {
						break ids.to_owned();
					}

					match current_path.parent() {
						Some(parent) => current_path = parent,
						None => {
							trace!("No ID found for path {path:?}");
							return;
						}
					}
				}
			};

			let mut changes = Changes::new();
			let mut reload_reasons = Vec::new();

			for id in ids {
				if let Some(processed) = read::process_changes(id, &mut tree, &self.vfs) {
					changes.extend(processed.changes);
					reload_reasons.extend(processed.reload_reasons);
				}
			}

			(changes, reload_reasons)
		};

		if !changes.is_empty() {
			match self.queue.push(server::SyncChanges(changes), None) {
				Ok(()) => trace!("Added changes to the queue"),
				Err(err) => {
					error!("Failed to add changes to the queue: {err}");
				}
			}
		} else {
			trace!("No live changes detected when processing path: {path:?}");
		}

		if !reload_reasons.is_empty() {
			let reason = reload_reasons.join("; ");
			xenon_warn!(
				"Studio reload required: {}. Save/close Studio and reopen the local place to apply.",
				reason
			);
			let msg = server::ReloadRequired {
				reason,
				affected_paths: vec![path.display().to_string()],
			};
			if let Err(err) = self.queue.push(msg, None) {
				warn!("Failed to push ReloadRequired notification: {err}");
			}
		}

		let mut project = lock!(self.project);

		if project.path == path {
			if let VfsEvent::Write(_) = event {
				debug!("Project file was modified. Reloading project..");

				let managed = self.is_managed_local.load(Ordering::Relaxed);
				let old_details = ProjectDetails::from_project(&project, &tree, managed);

				match project.reload() {
					Ok(project) => {
						info!("Project reloaded");

						let details = ProjectDetails::from_project(project, &tree, managed);

						if details == old_details {
							return;
						}

						match self.queue.push(server::SyncDetails(details), None) {
							Ok(()) => trace!("Project details synced"),
							Err(err) => warn!("Failed to sync project details: {err}"),
						}
					}
					Err(err) => error!("Failed to reload project: {err}"),
				}
			} else if let VfsEvent::Delete(_) = event {
				xenon_error!("Top-level project file was deleted. Skipping processing of changes!");
			}
		}
	}
}
