use anyhow::Result;
use log::error;
use rbx_dom_weak::{types::Tags, ustr, HashMapExt, Ustr, UstrMap};
use serde::{Deserialize, Serialize};
use std::{
	collections::{BTreeMap, HashMap},
	path::{Path, PathBuf},
};

use crate::{
	core::refs::{split_ref_key, PendingRef},
	ext::PathExt,
	middleware::helpers,
	resolution::UnresolvedValue,
	util::{self, serialize_json},
	vfs::Vfs,
	Properties,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Data {
	class_name: Option<Ustr>,

	#[serde(default)]
	properties: HashMap<Ustr, UnresolvedValue>,
	attributes: Option<UnresolvedValue>,
	#[serde(default)]
	tags: Vec<String>,

	/// Sidecar cross-file Ref map (used for `.rbxmx` / `.rbxm` files and directories).
	/// Keys follow `"[Sub/Path].Property"` or `"Property"`; values are target paths (`$/...` or `./...`).
	#[serde(default)]
	refs: BTreeMap<String, String>,

	#[serde(alias = "ignoreUnknownInstances", default)]
	keep_unknowns: Option<bool>,
	#[serde(default)]
	original_name: Option<String>,
}

#[derive(Debug, Default)]
pub struct DataSnapshot {
	pub path: PathBuf,
	pub class: Option<Ustr>,
	pub properties: Properties,
	pub keep_unknowns: Option<bool>,
	pub original_name: Option<String>,
	pub binary_source: Option<String>,
	pub pending_refs: Vec<PendingRef>,
}

#[profiling::function]
pub fn read_data(path: &Path, class: Option<&str>, vfs: &Vfs) -> Result<DataSnapshot> {
	let data = vfs.read_to_string(path)?;

	if data.is_empty() {
		return Ok(DataSnapshot::default());
	}

	let data: Data = serde_json::from_str(&data)?;

	let mut properties = UstrMap::new();
	let mut pending_refs = Vec::new();

	let class = if let Some(class) = class.or(data.class_name.as_deref()) {
		class.to_owned()
	} else {
		let name = path.get_name();

		if util::is_service(name) {
			name.to_owned()
		} else {
			let parent_name = path.get_parent().get_name();

			if util::is_service(parent_name) {
				parent_name.to_owned()
			} else {
				String::from("Folder")
			}
		}
	};

	// Resolve properties (deferring cross-file `$ref` entries to Pass 2)
	for (property, value) in data.properties {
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

	// Collect sidecar cross-file refs
	for (key, target) in data.refs {
		let (sub_path, property) = split_ref_key(&key);
		pending_refs.push(PendingRef {
			sub_path: sub_path.to_owned(),
			property: Ustr::from(property),
			target,
		});
	}

	// Resolve attributes
	if let Some(attributes) = data.attributes {
		match attributes.resolve(&class, "Attributes") {
			Ok(value) => {
				properties.insert(ustr("Attributes"), value);
			}
			Err(err) => {
				error!("Failed to parse attributes: {} at {}", err, path.display());
			}
		}
	}

	// Resolve tags
	if !data.tags.is_empty() {
		properties.insert(ustr("Tags"), Tags::from(data.tags).into());
	}

	let binary_source = if helpers::is_binary_asset_class(&class) {
		helpers::save_binary_asset(&class, &properties)
	} else {
		None
	};

	Ok(DataSnapshot {
		path: path.to_owned(),
		class: data.class_name,
		properties,
		keep_unknowns: data.keep_unknowns,
		original_name: data.original_name,
		binary_source,
		pending_refs,
	})
}

#[derive(Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WritableMetaData {
	#[serde(skip_serializing_if = "Option::is_none")]
	pub class_name: Option<Ustr>,
	#[serde(skip_serializing_if = "BTreeMap::is_empty")]
	pub properties: BTreeMap<Ustr, UnresolvedValue>,
	#[serde(skip_serializing_if = "BTreeMap::is_empty")]
	pub refs: BTreeMap<String, String>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub keep_unknowns: Option<bool>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub original_name: Option<String>,
}

impl WritableMetaData {
	pub fn is_empty(&self) -> bool {
		*self == Self::default()
	}

	pub fn to_json_bytes(&self) -> Result<Vec<u8>> {
		serialize_json(self)
	}
}
