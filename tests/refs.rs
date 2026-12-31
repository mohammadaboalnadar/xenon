use rbx_dom_weak::{types::Variant, ustr};
use std::{fs, path::PathBuf};
use uuid::Uuid;
use xenon::{core::Core, project::Project};

fn temp_dir(prefix: &str) -> PathBuf {
	let dir = std::env::temp_dir().join(format!("xenon_test_{prefix}_{}", Uuid::new_v4()));
	fs::create_dir_all(&dir).unwrap();
	dir
}

#[test]
fn cross_file_relative_root_and_dangling_refs_resolve_correctly() {
	let dir = temp_dir("refs");

	fs::create_dir_all(dir.join("src/Workspace/Rig")).unwrap();
	fs::create_dir_all(dir.join("src/ServerScriptService")).unwrap();

	fs::write(
		dir.join("default.project.json"),
		r#"{
  "name": "RefTest",
  "tree": {
    "$className": "DataModel",
    "Workspace": { "$path": "src/Workspace" },
    "ServerScriptService": { "$path": "src/ServerScriptService" }
  }
}"#,
	)
	.unwrap();

	// Rig model directory with relative PrimaryPart Ref (`./RootPart`)
	fs::write(
		dir.join("src/Workspace/Rig/init.meta.json"),
		r#"{
  "className": "Model",
  "properties": {
    "PrimaryPart": { "$ref": "./RootPart" }
  }
}"#,
	)
	.unwrap();

	fs::create_dir_all(dir.join("src/Workspace/Rig/RootPart")).unwrap();
	fs::write(
		dir.join("src/Workspace/Rig/RootPart/init.meta.json"),
		r#"{ "className": "Part" }"#,
	)
	.unwrap();

	// ObjectValue with root-anchored Ref (`$/Workspace/Rig/RootPart`)
	fs::create_dir_all(dir.join("src/ServerScriptService/TargetRef")).unwrap();
	fs::write(
		dir.join("src/ServerScriptService/TargetRef/init.meta.json"),
		r#"{
  "className": "ObjectValue",
  "properties": {
    "Value": { "$ref": "$/Workspace/Rig/RootPart" }
  }
}"#,
	)
	.unwrap();

	// ObjectValue with dangling Ref (should produce diagnostic warning without crashing)
	fs::create_dir_all(dir.join("src/ServerScriptService/BrokenRef")).unwrap();
	fs::write(
		dir.join("src/ServerScriptService/BrokenRef/init.meta.json"),
		r#"{
  "className": "ObjectValue",
  "properties": {
    "Value": { "$ref": "$/Workspace/DoesNotExist" }
  }
}"#,
	)
	.unwrap();

	let project = Project::load(&dir.join("default.project.json")).unwrap();
	let core = Core::new(project, false).unwrap();

	let diagnostics = core.ref_diagnostics();
	assert_eq!(diagnostics.len(), 1, "Exactly one dangling Ref diagnostic expected");
	assert!(diagnostics[0].target_path.contains("DoesNotExist"));

	let tree = core.tree();
	let dom = tree.inner();

	let rig = xenon::core::refs::resolve_path(dom, dom.root_ref(), "$/Workspace/Rig").unwrap();
	let root_part = xenon::core::refs::resolve_path(dom, dom.root_ref(), "$/Workspace/Rig/RootPart").unwrap();
	let target_val = xenon::core::refs::resolve_path(dom, dom.root_ref(), "$/ServerScriptService/TargetRef").unwrap();

	assert_eq!(
		dom.get_by_ref(rig).unwrap().properties.get(&ustr("PrimaryPart")),
		Some(&Variant::Ref(root_part)),
		"Relative ./RootPart Ref should resolve to RootPart"
	);
	assert_eq!(
		dom.get_by_ref(target_val).unwrap().properties.get(&ustr("Value")),
		Some(&Variant::Ref(root_part)),
		"Root-anchored $/Workspace/Rig/RootPart Ref should resolve to RootPart"
	);

	fs::remove_dir_all(&dir).ok();
}
