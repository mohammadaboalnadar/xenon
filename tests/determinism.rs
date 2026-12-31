use rbx_dom_weak::{
	types::{BinaryString, SharedString, UniqueId, Variant, Vector3},
	ustr, InstanceBuilder, Ustr, WeakDom,
};
use std::{
	collections::BTreeMap,
	fs,
	path::{Path, PathBuf},
};
use uuid::Uuid;
use xenon::{
	core::syncback::{syncback_from_dom, SyncbackOptions},
	project::{Project, ProjectNode, SyncbackSettings},
};

fn temp_dir(prefix: &str) -> PathBuf {
	let dir = std::env::temp_dir().join(format!("xenon_test_{prefix}_{}", Uuid::new_v4()));
	fs::create_dir_all(&dir).unwrap();
	dir
}

fn build_place_with_fresh_random_refs(seed: u32) -> WeakDom {
	let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
	let root = dom.root_ref();

	let ws = dom.insert(
		root,
		InstanceBuilder::new("Workspace")
			.with_name("Workspace")
			.with_property("UniqueId", Variant::UniqueId(UniqueId::new(seed, 1, 100)))
			.with_property("HistoryId", Variant::UniqueId(UniqueId::new(seed, 2, 200)))
			.with_property(
				"DistributedGameTime",
				Variant::Float64(if seed == 1 { 12.3 } else { 99.8 }),
			),
	);

	dom.insert(ws, InstanceBuilder::new("Camera").with_name("Camera"));

	dom.insert(
		ws,
		InstanceBuilder::new("Terrain").with_name("Terrain").with_property(
			"SmoothGrid",
			Variant::BinaryString(BinaryString::from(vec![1, 2, 3, 4, 5])),
		),
	);

	let model = dom.insert(ws, InstanceBuilder::new("Model").with_name("House"));
	let a = dom.insert(
		model,
		InstanceBuilder::new("Part")
			.with_name("Wall")
			.with_property("Size", Variant::Vector3(Vector3::new(10.0, 8.0, 1.0)))
			.with_property("UniqueId", Variant::UniqueId(UniqueId::new(seed, 3, 300)))
			.with_property(
				"PhysicalConfigData",
				Variant::SharedString(SharedString::new(vec![10, 20, 30])),
			),
	);
	let b = dom.insert(
		model,
		InstanceBuilder::new("Part")
			.with_name("Roof")
			.with_property("Size", Variant::Vector3(Vector3::new(12.0, 1.0, 12.0)))
			.with_property("UniqueId", Variant::UniqueId(UniqueId::new(seed, 4, 400)))
			.with_property(
				"PhysicalConfigData",
				Variant::SharedString(SharedString::new(vec![40, 50, 60])),
			),
	);
	dom.insert(
		model,
		InstanceBuilder::new("WeldConstraint")
			.with_name("Weld")
			.with_property("Part0", Variant::Ref(a))
			.with_property("Part1", Variant::Ref(b)),
	);
	dom.get_by_ref_mut(model)
		.unwrap()
		.properties
		.insert(ustr("PrimaryPart"), Variant::Ref(a));

	dom
}

fn snapshot_dir_bytes(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
	let mut map = BTreeMap::new();
	fn walk(root: &Path, cur: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
		for entry in fs::read_dir(cur).unwrap() {
			let entry = entry.unwrap();
			let path = entry.path();
			if path.is_dir() {
				walk(root, &path, out);
			} else {
				let rel = path.strip_prefix(root).unwrap().to_owned();
				out.insert(rel, fs::read(&path).unwrap());
			}
		}
	}
	walk(dir, dir, &mut map);
	map
}

#[test]
fn repeated_syncback_produces_zero_diff_even_with_different_random_refs_and_volatile_props() {
	let dir = temp_dir("determinism");
	let project_path = dir.join("default.project.json");

	let mut project = Project {
		name: "DeterminismTest".into(),
		node: ProjectNode {
			class_name: Some(Ustr::from("DataModel")),
			..ProjectNode::default()
		},
		host: None,
		port: None,
		game_id: None,
		place_ids: Vec::new(),
		publish: None,
		ignore_globs: Vec::new(),
		sync_rules: Vec::new(),
		syncback: Some(SyncbackSettings::default()),
		legacy_scripts: None,
		path: project_path.clone(),
		workspace_dir: dir.clone(),
	};
	project.save(&project_path).unwrap();

	// First syncback with volatile seed 1
	let dom_a = build_place_with_fresh_random_refs(1);
	let report_1 = syncback_from_dom(
		&dom_a,
		&mut project,
		SyncbackOptions {
			dry_run: false,
			create_missing_services: true,
		},
	)
	.unwrap();
	assert!(!report_1.added_files.is_empty());

	let files_after_first = snapshot_dir_bytes(&dir.join("src"));

	// Check deterministic referent IDs inside House.rbxmx
	let house_xml = fs::read_to_string(dir.join("src/Workspace/House.rbxmx")).unwrap();
	assert!(
		house_xml.contains("referent=\"RBX00000001\""),
		"Expected deterministic RBX00000001 referent"
	);
	assert!(!house_xml.contains("UniqueId"), "Volatile UniqueId must be stripped");

	// Second syncback with completely fresh random Refs and volatile seed 2
	let dom_b = build_place_with_fresh_random_refs(2);
	let report_2 = syncback_from_dom(
		&dom_b,
		&mut project,
		SyncbackOptions {
			dry_run: false,
			create_missing_services: true,
		},
	)
	.unwrap();

	assert_eq!(report_2.added_files.len(), 0, "Expected 0 added files on second pass");
	assert_eq!(
		report_2.modified_files.len(),
		0,
		"Expected 0 modified files on second pass, got: {:?}",
		report_2.modified_files
	);
	assert_eq!(
		report_2.removed_files.len(),
		0,
		"Expected 0 removed files on second pass"
	);

	let files_after_second = snapshot_dir_bytes(&dir.join("src"));
	assert_eq!(
		files_after_first, files_after_second,
		"Disk output must be byte-for-byte identical"
	);

	fs::remove_dir_all(&dir).ok();
}
