use rbx_dom_weak::{
	types::{BinaryString, Variant, Vector3},
	ustr, InstanceBuilder, WeakDom,
};
use std::{fs, path::PathBuf, thread, time::Duration};
use uuid::Uuid;
use xenon::{
	core::{syncback::syncback_into_core, Core},
	project::Project,
	server::Message,
};

fn temp_dir(prefix: &str) -> PathBuf {
	let dir = std::env::temp_dir().join(format!("xenon_test_{prefix}_{}", Uuid::new_v4()));
	fs::create_dir_all(&dir).unwrap();
	#[cfg(unix)]
	let dir = fs::canonicalize(&dir).unwrap_or(dir);
	dir
}

#[test]
fn syncback_into_core_does_not_echo_sync_changes_and_emits_rehydrate() {
	let dir = temp_dir("dev_syncback");
	fs::create_dir_all(dir.join("src/Workspace")).unwrap();
	fs::create_dir_all(dir.join("src/ServerScriptService")).unwrap();

	fs::write(
		dir.join("default.project.json"),
		r#"{
  "name": "DevLoopTest",
  "tree": {
    "$className": "DataModel",
    "Workspace": { "$path": "src/Workspace" },
    "ServerScriptService": { "$path": "src/ServerScriptService" }
  }
}"#,
	)
	.unwrap();
	fs::write(dir.join("src/ServerScriptService/Main.server.luau"), "print('v1')\n").unwrap();

	let project = Project::load(&dir.join("default.project.json")).unwrap();
	let local_rbxl = project.managed_local_place_path();

	let core = Core::new_managed(project, true).unwrap();
	assert!(core.is_managed_local());
	core.build(&local_rbxl, false).unwrap();

	// Subscribe a mock Studio client
	core.queue().subscribe(1, "TestStudio").unwrap();

	// Simulate Studio user editing Main script and adding a new Part, then pressing Ctrl+S
	let mut dom = rbx_binary::from_reader(fs::read(&local_rbxl).unwrap().as_slice()).unwrap();
	let root = dom.root_ref();
	let ws_id = dom
		.get_by_ref(root)
		.unwrap()
		.children()
		.iter()
		.copied()
		.find(|&id| dom.get_by_ref(id).unwrap().name == "Workspace")
		.unwrap();
	dom.insert(
		ws_id,
		InstanceBuilder::new("Part")
			.with_name("StudioBlock")
			.with_property("Size", Variant::Vector3(Vector3::new(8.0, 8.0, 8.0))),
	);
	let sss_id = dom
		.get_by_ref(root)
		.unwrap()
		.children()
		.iter()
		.copied()
		.find(|&id| dom.get_by_ref(id).unwrap().name == "ServerScriptService")
		.unwrap();
	let main_id = dom
		.get_by_ref(sss_id)
		.unwrap()
		.children()
		.iter()
		.copied()
		.find(|&id| dom.get_by_ref(id).unwrap().name == "Main")
		.unwrap();
	dom.get_by_ref_mut(main_id)
		.unwrap()
		.properties
		.insert(ustr("Source"), Variant::String("print('v2 from studio')\n".into()));

	let mut buf = Vec::new();
	rbx_binary::to_writer(&mut buf, &dom, dom.root().children()).unwrap();
	fs::write(&local_rbxl, buf).unwrap();

	// Trigger syncback_into_core
	let report = syncback_into_core(&local_rbxl, &core).unwrap();
	assert_eq!(report.added_files.len(), 1, "StudioBlock.rbxmx should be added");
	assert_eq!(report.modified_files.len(), 1, "Main.server.luau should be modified");
	assert!(dir.join("src/Workspace/StudioBlock.rbxmx").exists());
	assert_eq!(
		fs::read_to_string(dir.join("src/ServerScriptService/Main.server.luau")).unwrap(),
		"print('v2 from studio')\n"
	);

	// Wait past VFS debounce window to verify ZERO SyncChanges echoed back to Studio
	thread::sleep(Duration::from_millis(450));

	let mut saw_rehydrate = false;
	let mut saw_sync_changes = false;

	// Drain queued messages for client 1 non-blockingly via short polls
	while let Ok(Some(msg)) = {
		// Re-check with a tiny receiver drain helper via thread timeout
		let q = core.queue();
		let (tx, rx) = std::sync::mpsc::channel();
		thread::spawn(move || {
			let _ = tx.send(q.get_timeout(1));
		});
		rx.recv_timeout(Duration::from_millis(120)).unwrap_or(Ok(None))
	} {
		match msg {
			Message::Rehydrate(_) => saw_rehydrate = true,
			Message::SyncChanges(_) => saw_sync_changes = true,
			_ => {}
		}
	}

	assert!(saw_rehydrate, "Expected Rehydrate message after Ctrl+S syncback");
	assert!(
		!saw_sync_changes,
		"Studio's own Ctrl+S save must NOT echo back as SyncChanges"
	);

	fs::remove_dir_all(&dir).ok();
}

#[test]
fn terrain_rbxm_disk_change_emits_reload_required() {
	let dir = temp_dir("terrain_reload");
	fs::create_dir_all(dir.join("src/Workspace")).unwrap();

	fs::write(
		dir.join("default.project.json"),
		r#"{
  "name": "TerrainReloadTest",
  "tree": {
    "$className": "DataModel",
    "Workspace": { "$path": "src/Workspace" }
  }
}"#,
	)
	.unwrap();

	let write_terrain = |bytes: Vec<u8>| {
		let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
		let root = dom.root_ref();
		dom.insert(
			root,
			InstanceBuilder::new("Terrain")
				.with_name("Terrain")
				.with_property("SmoothGrid", Variant::BinaryString(BinaryString::from(bytes))),
		);
		let mut buf = Vec::new();
		rbx_binary::to_writer(&mut buf, &dom, dom.root().children()).unwrap();
		fs::write(dir.join("src/Workspace/Terrain.rbxm"), buf).unwrap();
	};

	write_terrain(vec![1, 2, 3]);

	let project = Project::load(&dir.join("default.project.json")).unwrap();
	let core = Core::new_managed(project, true).unwrap();
	core.queue().subscribe(2, "TestStudio").unwrap();

	// Wait past initial debouncer startup window, then overwrite Terrain.rbxm (simulating `git pull`)
	thread::sleep(Duration::from_millis(450));
	write_terrain(vec![9, 8, 7, 6]);

	// Wait for ReloadRequired notification
	let mut saw_reload = false;
	let deadline = std::time::Instant::now() + Duration::from_secs(4);
	while std::time::Instant::now() < deadline {
		let q = core.queue();
		let (tx, rx) = std::sync::mpsc::channel();
		thread::spawn(move || {
			let _ = tx.send(q.get_timeout(2));
		});
		if let Ok(Ok(Some(Message::ReloadRequired(rr)))) = rx.recv_timeout(Duration::from_millis(300)) {
			assert!(rr.reason.contains("Terrain"));
			saw_reload = true;
			break;
		}
	}

	assert!(
		saw_reload,
		"Expected ReloadRequired notification when Terrain.rbxm changed on disk"
	);

	fs::remove_dir_all(&dir).ok();
}
