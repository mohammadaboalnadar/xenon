use rbx_dom_weak::{
	types::{
		Attributes, BinaryString, CFrame, Color3, Content, Enum, Matrix3, Ref, SharedString, Tags, UDim, UDim2,
		UniqueId, Variant, Vector3,
	},
	ustr, InstanceBuilder, Ustr, WeakDom,
};
use std::{
	fs,
	path::{Path, PathBuf},
};
use uuid::Uuid;
use xenon::{
	core::{
		syncback::{syncback_from_place, SyncbackOptions},
		Core,
	},
	project::{Project, ProjectNode, SyncbackSettings},
};

fn temp_dir(prefix: &str) -> PathBuf {
	let dir = std::env::temp_dir().join(format!("xenon_test_{prefix}_{}", Uuid::new_v4()));
	fs::create_dir_all(&dir).unwrap();
	dir
}

fn build_complex_test_place() -> WeakDom {
	let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
	let root = dom.root_ref();

	// 1. Workspace with Gravity, Terrain, pure Model with intra-file Refs, CSG Union, MeshPart,
	//    expanded Model containing a Script + cross-file Ref, and Studio Camera (should be stripped)
	let workspace = dom.insert(
		root,
		InstanceBuilder::new("Workspace")
			.with_name("Workspace")
			.with_property("Gravity", Variant::Float32(120.0))
			.with_property("UniqueId", Variant::UniqueId(UniqueId::new(1, 2, 3))),
	);

	// Studio Camera (ignored by default)
	dom.insert(
		workspace,
		InstanceBuilder::new("Camera").with_name("Camera").with_property(
			"CFrame",
			Variant::CFrame(CFrame::new(Vector3::new(10.0, 20.0, 30.0), Matrix3::identity())),
		),
	);

	// Terrain with SmoothGrid BinaryString
	dom.insert(
		workspace,
		InstanceBuilder::new("Terrain")
			.with_name("Terrain")
			.with_property(
				"SmoothGrid",
				Variant::BinaryString(BinaryString::from(vec![0xDE, 0xAD, 0xBE, 0xEF, 0x01, 0x02])),
			)
			.with_property("WaterWaveSize", Variant::Float32(0.45)),
	);

	// Pure Map Folder -> Directory
	let map_folder = dom.insert(workspace, InstanceBuilder::new("Folder").with_name("Map"));

	// Pure non-script Model -> Coalesced .rbxmx with duplicate sibling Parts + intra-file PrimaryPart & WeldConstraint
	let plaza = dom.insert(map_folder, InstanceBuilder::new("Model").with_name("SpawnPlaza"));
	let floor = dom.insert(
		plaza,
		InstanceBuilder::new("Part")
			.with_name("Part")
			.with_property("Size", Variant::Vector3(Vector3::new(50.0, 2.0, 50.0)))
			.with_property("Anchored", Variant::Bool(true))
			.with_property("UniqueId", Variant::UniqueId(UniqueId::new(4, 5, 6))),
	);
	let pillar = dom.insert(
		plaza,
		InstanceBuilder::new("Part")
			.with_name("Part")
			.with_property("Size", Variant::Vector3(Vector3::new(4.0, 16.0, 4.0)))
			.with_property("Anchored", Variant::Bool(true)),
	);
	dom.insert(
		plaza,
		InstanceBuilder::new("WeldConstraint")
			.with_name("FloorToPillar")
			.with_property("Part0", Variant::Ref(floor))
			.with_property("Part1", Variant::Ref(pillar)),
	);
	// MeshPart with MeshContent + SharedString PhysicalConfigData inside plaza
	dom.insert(
		plaza,
		InstanceBuilder::new("MeshPart")
			.with_name("Statue")
			.with_property("MeshContent", Variant::Content(Content::from("rbxassetid://123456789")))
			.with_property("InitialSize", Variant::Vector3(Vector3::new(3.0, 6.0, 3.0)))
			.with_property(
				"PhysicalConfigData",
				Variant::SharedString(SharedString::new(vec![0xFF, 0x00, 0xAA, 0x55])),
			),
	);
	dom.get_by_ref_mut(plaza)
		.unwrap()
		.properties
		.insert(ustr("PrimaryPart"), Variant::Ref(floor));

	// Standalone CSG UnionOperation -> .rbxm
	dom.insert(
		map_folder,
		InstanceBuilder::new("UnionOperation")
			.with_name("Archway")
			.with_property(
				"PhysicsData",
				Variant::BinaryString(BinaryString::from(vec![0x00, 0xFF, 0x7F, 0x80])),
			),
	);

	// InteractiveDoor: Model containing a Script -> Expanded Directory!
	// Its PrimaryPart references a child Frame (.rbxmx), AND a cross-file WeldConstraint inside Frame references `pillar` in SpawnPlaza.rbxmx!
	let door = dom.insert(map_folder, InstanceBuilder::new("Model").with_name("InteractiveDoor"));
	let mut door_attrs = Attributes::new();
	door_attrs.insert("Locked".into(), Variant::Bool(true));
	door_attrs.insert("KeyId".into(), Variant::String("gold_key".into()));
	let mut door_tags = Tags::new();
	door_tags.push("Interactable");
	door_tags.push("Door");
	{
		let door_inst = dom.get_by_ref_mut(door).unwrap();
		door_inst.properties.insert(ustr("Attributes"), door_attrs.into());
		door_inst.properties.insert(ustr("Tags"), door_tags.into());
	}

	let frame = dom.insert(
		door,
		InstanceBuilder::new("Part")
			.with_name("Frame")
			.with_property("Size", Variant::Vector3(Vector3::new(6.0, 10.0, 1.0)))
			.with_property("Anchored", Variant::Bool(true)),
	);
	// Cross-file Ref from inside Frame.rbxmx -> SpawnPlaza.rbxmx's 2nd duplicate Part!
	dom.insert(
		frame,
		InstanceBuilder::new("WeldConstraint")
			.with_name("AnchorToPlaza")
			.with_property("Part0", Variant::Ref(frame))
			.with_property("Part1", Variant::Ref(pillar)),
	);
	dom.insert(
		door,
		InstanceBuilder::new("Script")
			.with_name("DoorLogic")
			.with_property("Source", Variant::String("print('Door ready')\n".into()))
			.with_property("RunContext", Variant::Enum(Enum::from_u32(0))),
	);
	dom.get_by_ref_mut(door)
		.unwrap()
		.properties
		.insert(ustr("PrimaryPart"), Variant::Ref(frame));

	// 2. ServerScriptService with leaf script, script with children, and duplicate sibling scripts
	let sss = dom.insert(
		root,
		InstanceBuilder::new("ServerScriptService").with_name("ServerScriptService"),
	);
	let game_loop = dom.insert(
		sss,
		InstanceBuilder::new("Script")
			.with_name("GameLoop")
			.with_property("Source", Variant::String("local running = true\n".into()))
			.with_property("RunContext", Variant::Enum(Enum::from_u32(1))), // Server RunContext!
	);
	dom.insert(
		game_loop,
		InstanceBuilder::new("ModuleScript")
			.with_name("Config")
			.with_property("Source", Variant::String("return { TickRate = 60 }\n".into())),
	);
	dom.insert(
		sss,
		InstanceBuilder::new("ModuleScript")
			.with_name("Helper")
			.with_property("Source", Variant::String("return 1\n".into())),
	);
	dom.insert(
		sss,
		InstanceBuilder::new("ModuleScript")
			.with_name("Helper")
			.with_property("Source", Variant::String("return 2\n".into())),
	);
	// Cross-file ObjectValue inside ServerScriptService pointing to InteractiveDoor
	dom.insert(
		sss,
		InstanceBuilder::new("ObjectValue")
			.with_name("MainDoorRef")
			.with_property("Value", Variant::Ref(door)),
	);

	// 3. StarterGui with pure HUD ScreenGui (.rbxmx) and script-bearing ShopUI (directory)
	let starter_gui = dom.insert(root, InstanceBuilder::new("StarterGui").with_name("StarterGui"));
	let hud = dom.insert(starter_gui, InstanceBuilder::new("ScreenGui").with_name("HUD"));
	dom.insert(
		hud,
		InstanceBuilder::new("TextLabel")
			.with_name("Title")
			.with_property("Text", Variant::String("Xenon Game".into()))
			.with_property("Size", Variant::UDim2(UDim2::new(UDim::new(0.5, 0), UDim::new(0.1, 0)))),
	);
	let shop_ui = dom.insert(starter_gui, InstanceBuilder::new("ScreenGui").with_name("ShopUI"));
	dom.insert(
		shop_ui,
		InstanceBuilder::new("LocalScript")
			.with_name("ShopController")
			.with_property("Source", Variant::String("print('Shop UI')\n".into())),
	);
	dom.insert(
		shop_ui,
		InstanceBuilder::new("Frame")
			.with_name("MainFrame")
			.with_property("BackgroundColor3", Variant::Color3(Color3::new(0.1, 0.2, 0.3))),
	);

	// 4. Lighting with non-default ClockTime
	dom.insert(
		root,
		InstanceBuilder::new("Lighting")
			.with_name("Lighting")
			.with_property("ClockTime", Variant::Float32(18.5)),
	);

	// 5. Auto-discovered Players service with non-default RespawnTime
	dom.insert(
		root,
		InstanceBuilder::new("Players")
			.with_name("Players")
			.with_property("RespawnTime", Variant::Float32(2.5)),
	);

	// 6. Auto-discovered TestService with non-default property
	dom.insert(
		root,
		InstanceBuilder::new("TestService")
			.with_name("TestService")
			.with_property("ExecuteWithStudioRun", Variant::Bool(true)),
	);

	// 7. Studio-internal service (should NEVER be synced!)
	let studio_data = dom.insert(root, InstanceBuilder::new("StudioData").with_name("StudioData"));
	dom.insert(studio_data, InstanceBuilder::new("Folder").with_name("InternalJunk"));

	dom
}

fn find_child_by_name<'a>(dom: &'a WeakDom, parent: Ref, name: &str) -> Option<&'a rbx_dom_weak::Instance> {
	let p = dom.get_by_ref(parent)?;
	p.children()
		.iter()
		.filter_map(|&id| dom.get_by_ref(id))
		.find(|c| c.name == name)
}

fn find_children_by_name<'a>(dom: &'a WeakDom, parent: Ref, name: &str) -> Vec<&'a rbx_dom_weak::Instance> {
	let Some(p) = dom.get_by_ref(parent) else {
		return Vec::new();
	};
	p.children()
		.iter()
		.filter_map(|&id| dom.get_by_ref(id))
		.filter(|c| c.name == name)
		.collect()
}

fn make_empty_project(dir: &Path) -> Project {
	let project_path = dir.join("default.project.json");
	let project = Project {
		name: "TestPlace".into(),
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
		workspace_dir: dir.to_owned(),
	};
	project.save(&project_path).unwrap();
	project
}

#[test]
fn full_place_smart_hybrid_roundtrip() {
	let dir = temp_dir("roundtrip");
	let src_rbxl = dir.join("original.rbxl");
	let rebuilt_rbxl = dir.join("rebuilt.rbxl");

	// Write original .rbxl
	let original_dom = build_complex_test_place();
	{
		let mut buf = Vec::new();
		rbx_binary::to_writer(&mut buf, &original_dom, original_dom.root().children()).unwrap();
		fs::write(&src_rbxl, buf).unwrap();
	}

	// Run Smart Hybrid Syncback
	let mut project = make_empty_project(&dir);
	let report = syncback_from_place(
		&src_rbxl,
		&mut project,
		SyncbackOptions {
			dry_run: false,
			create_missing_services: true,
		},
	)
	.unwrap();

	// Assert full-DataModel discovery included Players and TestService, and skipped StudioData
	assert!(report.added_services.contains(&"Workspace".to_owned()));
	assert!(report.added_services.contains(&"Players".to_owned()));
	assert!(report.added_services.contains(&"TestService".to_owned()));
	assert!(report.added_services.contains(&"Lighting".to_owned()));
	assert!(!report.added_services.contains(&"StudioData".to_owned()));

	// Assert Smart Hybrid on-disk layout
	assert!(dir.join("src/Workspace/Terrain.rbxm").exists());
	assert!(dir.join("src/Workspace/Map/SpawnPlaza.rbxmx").exists());
	assert!(dir.join("src/Workspace/Map/Archway.rbxm").exists());
	assert!(dir
		.join("src/Workspace/Map/InteractiveDoor/DoorLogic.server.luau")
		.exists());
	assert!(dir.join("src/Workspace/Map/InteractiveDoor/Frame.rbxmx").exists());
	assert!(dir.join("src/Workspace/Map/InteractiveDoor/Frame.meta.json").exists());
	assert!(dir.join("src/Workspace/Map/InteractiveDoor/init.meta.json").exists());
	assert!(dir.join("src/ServerScriptService/GameLoop/init.server.luau").exists());
	assert!(dir.join("src/ServerScriptService/GameLoop/Config.luau").exists());
	assert!(dir.join("src/StarterGui/HUD.rbxmx").exists());
	assert!(dir.join("src/StarterGui/ShopUI/ShopController.client.luau").exists());
	assert!(dir.join("src/StarterGui/ShopUI/MainFrame.rbxmx").exists());
	assert!(!dir.join("src/Workspace/Camera.rbxmx").exists());

	// Reload from disk via Core::new and rebuild .rbxl from scratch!
	let reloaded_project = Project::load(&dir.join("default.project.json")).unwrap();
	let core = Core::new(reloaded_project, false).unwrap();
	assert!(
		core.ref_diagnostics().is_empty(),
		"Expected 0 unresolved Ref diagnostics, got: {:?}",
		core.ref_diagnostics()
	);
	core.build(&rebuilt_rbxl, false).unwrap();

	// Parse rebuilt .rbxl and verify full fidelity!
	let rebuilt = rbx_binary::from_reader(fs::read(&rebuilt_rbxl).unwrap().as_slice()).unwrap();
	let r_root = rebuilt.root_ref();

	// Services & properties
	let r_ws = find_child_by_name(&rebuilt, r_root, "Workspace").expect("Workspace present");
	assert_eq!(r_ws.properties.get(&ustr("Gravity")), Some(&Variant::Float32(120.0)));
	assert!(find_child_by_name(&rebuilt, r_ws.referent(), "Camera").is_none());

	let r_players = find_child_by_name(&rebuilt, r_root, "Players").expect("Players auto-synced");
	assert_eq!(
		r_players.properties.get(&ustr("RespawnTime")),
		Some(&Variant::Float32(2.5))
	);

	let r_test = find_child_by_name(&rebuilt, r_root, "TestService").expect("TestService auto-synced");
	assert_eq!(
		r_test.properties.get(&ustr("ExecuteWithStudioRun")),
		Some(&Variant::Bool(true))
	);

	let r_lighting = find_child_by_name(&rebuilt, r_root, "Lighting").expect("Lighting present");
	assert_eq!(
		r_lighting.properties.get(&ustr("ClockTime")),
		Some(&Variant::Float32(18.5))
	);

	// Terrain binary data preserved losslessly
	let r_terrain = find_child_by_name(&rebuilt, r_ws.referent(), "Terrain").expect("Terrain present");
	assert_eq!(
		r_terrain.properties.get(&ustr("SmoothGrid")),
		Some(&Variant::BinaryString(BinaryString::from(vec![
			0xDE, 0xAD, 0xBE, 0xEF, 0x01, 0x02
		])))
	);

	// SpawnPlaza intra-file Refs + duplicate sibling Parts + MeshPart SharedString
	let r_map = find_child_by_name(&rebuilt, r_ws.referent(), "Map").expect("Map present");
	let r_plaza = find_child_by_name(&rebuilt, r_map.referent(), "SpawnPlaza").expect("SpawnPlaza present");
	let plaza_parts = find_children_by_name(&rebuilt, r_plaza.referent(), "Part");
	assert_eq!(plaza_parts.len(), 2, "Duplicate Parts preserved inside .rbxmx");

	let r_floor_ref = plaza_parts[0].referent();
	let r_pillar_ref = plaza_parts[1].referent();
	assert_eq!(
		r_plaza.properties.get(&ustr("PrimaryPart")),
		Some(&Variant::Ref(r_floor_ref)),
		"Intra-file Model.PrimaryPart Ref preserved"
	);

	let r_weld = find_child_by_name(&rebuilt, r_plaza.referent(), "FloorToPillar").expect("Weld present");
	assert_eq!(r_weld.properties.get(&ustr("Part0")), Some(&Variant::Ref(r_floor_ref)));
	assert_eq!(r_weld.properties.get(&ustr("Part1")), Some(&Variant::Ref(r_pillar_ref)));

	let r_statue = find_child_by_name(&rebuilt, r_plaza.referent(), "Statue").expect("MeshPart present");
	assert_eq!(
		r_statue.properties.get(&ustr("PhysicalConfigData")),
		Some(&Variant::SharedString(SharedString::new(vec![0xFF, 0x00, 0xAA, 0x55])))
	);

	// CSG UnionOperation binary preserved
	let r_arch = find_child_by_name(&rebuilt, r_map.referent(), "Archway").expect("CSG Union present");
	assert_eq!(
		r_arch.properties.get(&ustr("PhysicsData")),
		Some(&Variant::BinaryString(BinaryString::from(vec![0x00, 0xFF, 0x7F, 0x80])))
	);

	// Expanded InteractiveDoor directory + Attributes + Tags + cross-file Refs!
	let r_door = find_child_by_name(&rebuilt, r_map.referent(), "InteractiveDoor").expect("Door present");
	assert_eq!(r_door.class, "Model");
	let r_frame = find_child_by_name(&rebuilt, r_door.referent(), "Frame").expect("Frame present");
	assert_eq!(
		r_door.properties.get(&ustr("PrimaryPart")),
		Some(&Variant::Ref(r_frame.referent())),
		"Cross-file Model.PrimaryPart Ref resolved"
	);

	// Cross-file WeldConstraint inside Frame.rbxmx -> SpawnPlaza.rbxmx Part[1] (pillar)!
	let r_anchor = find_child_by_name(&rebuilt, r_frame.referent(), "AnchorToPlaza").expect("AnchorToPlaza present");
	assert_eq!(
		r_anchor.properties.get(&ustr("Part0")),
		Some(&Variant::Ref(r_frame.referent())),
		"Intra-file Part0 inside Frame.rbxmx preserved"
	);
	assert_eq!(
		r_anchor.properties.get(&ustr("Part1")),
		Some(&Variant::Ref(r_pillar_ref)),
		"Cross-file Part1 pointing to SpawnPlaza/Part[1] resolved!"
	);

	// Cross-file ObjectValue in ServerScriptService pointing to Workspace/Map/InteractiveDoor
	let r_sss = find_child_by_name(&rebuilt, r_root, "ServerScriptService").expect("SSS present");
	let r_door_val = find_child_by_name(&rebuilt, r_sss.referent(), "MainDoorRef").expect("ObjectValue present");
	assert_eq!(
		r_door_val.properties.get(&ustr("Value")),
		Some(&Variant::Ref(r_door.referent())),
		"Cross-service ObjectValue.Value Ref resolved"
	);

	// Duplicate ModuleScripts in directory preserved with original names
	let helpers = find_children_by_name(&rebuilt, r_sss.referent(), "Helper");
	assert_eq!(
		helpers.len(),
		2,
		"Duplicate sibling scripts preserved via deterministic __2 + originalName"
	);

	// Script with RunContext = Server (1) preserved accurately
	let r_gameloop = find_child_by_name(&rebuilt, r_sss.referent(), "GameLoop").expect("GameLoop present");
	assert_eq!(
		r_gameloop.properties.get(&ustr("RunContext")),
		Some(&Variant::Enum(Enum::from_u32(1)))
	);

	fs::remove_dir_all(&dir).ok();
}
