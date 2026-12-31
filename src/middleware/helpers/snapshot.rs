use rbx_dom_weak::{types::Ref, AHashMap, Instance, WeakDom};

use crate::core::{meta::Meta, snapshot::Snapshot};

/// Extracts a `Snapshot` tree from a `WeakDom` while preserving each instance's
/// original `source_ref` so intra-file `Variant::Ref` properties (`Model.PrimaryPart`,
/// `WeldConstraint.Part0`/`Part1`, `Motor6D`, `Attachment0`/`Attachment1`, etc.)
/// can be remapped accurately when inserted into the assembled `Tree`.
pub fn snapshot_from_dom(dom: WeakDom, id: Ref) -> Snapshot {
	let (_, mut raw_dom) = dom.into_raw();

	fn walk(id: Ref, raw_dom: &mut AHashMap<Ref, Instance>) -> Snapshot {
		let instance = raw_dom
			.remove(&id)
			.expect("Provided ID does not exist in the current DOM");

		let children = instance
			.children()
			.iter()
			.map(|&child_id| walk(child_id, raw_dom))
			.collect();

		let mut meta = Meta::new();

		if super::is_binary_asset_class(&instance.class) {
			meta.set_binary_source(super::save_binary_asset(&instance.class, &instance.properties));
		}

		Snapshot::new()
			.with_source_ref(id)
			.with_meta(meta)
			.with_name(&instance.name)
			.with_class(&instance.class)
			.with_properties(instance.properties)
			.with_children(children)
	}

	walk(id, &mut raw_dom)
}
