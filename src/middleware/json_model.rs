use anyhow::Result;
use log::error;
use rbx_dom_weak::{types::Tags, ustr, HashMapExt, Ustr, UstrMap};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

use super::helpers;
use crate::{
	core::{refs::PendingRef, snapshot::Snapshot},
	resolution::UnresolvedValue,
	vfs::Vfs,
};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonModel {
	#[serde(alias = "Name", skip_serializing_if = "Option::is_none")]
	pub name: Option<String>,
	#[serde(alias = "ClassName", skip_serializing_if = "Option::is_none")]
	pub class_name: Option<Ustr>,

	#[serde(alias = "Properties", default, skip_serializing_if = "BTreeMap::is_empty")]
	pub properties: BTreeMap<Ustr, UnresolvedValue>,
	#[serde(alias = "Attributes", skip_serializing_if = "Option::is_none")]
	pub attributes: Option<UnresolvedValue>,
	#[serde(alias = "Tags", default, skip_serializing_if = "Vec::is_empty")]
	pub tags: Vec<String>,

	#[serde(alias = "Children", default, skip_serializing_if = "Vec::is_empty")]
	pub children: Vec<JsonModel>,
}

#[profiling::function]
pub fn read_json_model(path: &Path, vfs: &Vfs) -> Result<Snapshot> {
	let contents = vfs.read_to_string(path)?;

	if contents.is_empty() {
		return Ok(Snapshot::new().with_class("Folder"));
	}

	let model = serde_json::from_str(&contents)?;
	let snapshot = walk(model, path)?;

	Ok(snapshot)
}

fn walk(model: JsonModel, path: &Path) -> Result<Snapshot> {
	let mut snapshot = Snapshot::new();
	let mut properties = UstrMap::new();
	let mut pending_refs = Vec::new();

	let class = model.class_name.unwrap_or(snapshot.class);
	snapshot.set_class(&class);

	if let Some(name) = model.name {
		snapshot.set_name(&name);
	}

	for (property, value) in model.properties {
		if let Some(ref_target) = value.as_ref_path() {
			pending_refs.push(PendingRef {
				sub_path: String::new(),
				property,
				target: ref_target.to_owned(),
			});
			continue;
		}

		match value.resolve(&class, &property) {
			Ok(value) => {
				properties.insert(property, value);
			}
			Err(err) => {
				error!("Failed to parse property: {} at {}", err, path.display());
			}
		}
	}

	if let Some(attributes) = model.attributes {
		match attributes.resolve(&class, "Attributes") {
			Ok(value) => {
				properties.insert(ustr("Attributes"), value);
			}
			Err(err) => {
				error!("Failed to parse attributes: {} at {}", err, path.display());
			}
		}
	}

	if !model.tags.is_empty() {
		properties.insert(ustr("Tags"), Tags::from(model.tags).into());
	}

	if helpers::is_binary_asset_class(&class) {
		snapshot
			.meta
			.set_binary_source(helpers::save_binary_asset(&class, &properties));
	}

	if !pending_refs.is_empty() {
		snapshot.meta.extend_pending_refs(pending_refs);
	}

	snapshot.set_properties(properties);

	for child in model.children {
		snapshot.add_child(walk(child, path)?);
	}

	Ok(snapshot)
}
