use anyhow::Result;
use colored::Colorize;
use rbx_dom_weak::{types::Ref, Ustr, UstrMap};
use serde::{Deserialize, Serialize};
use std::{
	collections::{BTreeMap, HashMap},
	fs, mem,
	path::{Path, PathBuf},
};

use crate::{
	config::Config,
	core::{
		meta::{NodePath, SyncRule},
		tree::Tree,
	},
	ext::{PathExt, ResultExt},
	glob::Glob,
	resolution::UnresolvedValue,
	util::serialize_json,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ProjectPath {
	Required(PathBuf),
	Optional { optional: PathBuf },
}

impl ProjectPath {
	pub fn path(&self) -> &Path {
		match self {
			ProjectPath::Required(path) => path.as_ref(),
			ProjectPath::Optional { optional } => optional.as_ref(),
		}
	}
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectNode {
	#[serde(rename = "$className", skip_serializing_if = "Option::is_none")]
	pub class_name: Option<Ustr>,
	#[serde(rename = "$path", skip_serializing_if = "Option::is_none")]
	pub path: Option<ProjectPath>,
	#[serde(flatten)]
	pub tree: BTreeMap<String, ProjectNode>,

	#[serde(rename = "$properties", default, skip_serializing_if = "HashMap::is_empty")]
	pub properties: UstrMap<UnresolvedValue>,
	#[serde(rename = "$attributes", skip_serializing_if = "Option::is_none")]
	pub attributes: Option<UnresolvedValue>,
	#[serde(rename = "$tags", default, skip_serializing_if = "Vec::is_empty")]
	pub tags: Vec<String>,

	#[serde(
		rename = "$keepUnknowns",
		alias = "$ignoreUnknownInstances",
		default,
		skip_serializing_if = "Option::is_none"
	)]
	pub keep_unknowns: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelFormat {
	#[default]
	Rbxmx,
	JsonModel,
	Rbxm,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VersionType {
	#[default]
	Saved,
	Published,
}

impl VersionType {
	pub fn as_open_cloud_str(self) -> &'static str {
		match self {
			VersionType::Saved => "Saved",
			VersionType::Published => "Published",
		}
	}
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublishSettings {
	#[serde(skip_serializing_if = "Option::is_none")]
	pub universe_id: Option<u64>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub place_id: Option<u64>,
	#[serde(default, skip_serializing_if = "is_default_version_type")]
	pub default_version_type: VersionType,
}

fn is_default_version_type(vt: &VersionType) -> bool {
	*vt == VersionType::Saved
}

fn is_default_model_format(mf: &ModelFormat) -> bool {
	*mf == ModelFormat::Rbxmx
}

fn is_false(b: &bool) -> bool {
	!*b
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncbackSettings {
	#[serde(default, skip_serializing_if = "is_default_model_format")]
	pub model_format: ModelFormat,
	#[serde(default, skip_serializing_if = "is_false")]
	pub include_camera: bool,

	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub expand_paths: Vec<Glob>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub pack_paths: Vec<Glob>,

	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub ignore_services: Vec<String>,
	#[serde(alias = "excludeGlobs", default, skip_serializing_if = "Vec::is_empty")]
	pub ignore_globs: Vec<Glob>,
	#[serde(alias = "skipInstanceNames", default, skip_serializing_if = "Vec::is_empty")]
	pub ignore_names: Vec<String>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub ignore_classes: Vec<String>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub ignore_properties: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Project {
	#[serde(default = "default_project_name")]
	pub name: String,
	#[serde(rename = "tree")]
	pub node: ProjectNode,

	#[serde(alias = "serveAddress", skip_serializing_if = "Option::is_none")]
	pub host: Option<String>,
	#[serde(alias = "servePort", skip_serializing_if = "Option::is_none")]
	pub port: Option<u16>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub game_id: Option<u64>,
	#[serde(alias = "servePlaceIds", default, skip_serializing_if = "Vec::is_empty")]
	pub place_ids: Vec<u64>,

	#[serde(skip_serializing_if = "Option::is_none")]
	pub publish: Option<PublishSettings>,

	#[serde(alias = "globIgnorePaths", default, skip_serializing_if = "Vec::is_empty")]
	pub ignore_globs: Vec<Glob>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub sync_rules: Vec<SyncRule>,

	#[serde(skip_serializing_if = "Option::is_none")]
	pub syncback: Option<SyncbackSettings>,

	#[serde(alias = "emitLegacyScripts", skip_serializing_if = "Option::is_none")]
	pub legacy_scripts: Option<bool>,

	#[serde(skip)]
	pub path: PathBuf,
	#[serde(skip)]
	pub workspace_dir: PathBuf,
}

impl Project {
	pub fn load(project_path: &Path) -> Result<Self> {
		#[cfg(unix)]
		let project_path_buf = fs::canonicalize(project_path).unwrap_or_else(|_| project_path.to_path_buf());
		#[cfg(not(unix))]
		let project_path_buf = project_path.to_path_buf();
		let project_path = project_path_buf.as_path();

		let project = fs::read_to_string(project_path)?;
		let mut project: Project = serde_json::from_str(&project).with_desc(|| {
			format!(
				"Failed to parse project at {}",
				project_path.display().to_string().bold()
			)
		})?;

		let workspace_dir = project_path.get_parent();

		project_path.clone_into(&mut project.path);
		workspace_dir.clone_into(&mut project.workspace_dir);

		Ok(project)
	}

	pub fn save(&self, path: &Path) -> Result<()> {
		fs::write(path, serialize_json(self)?)?;

		Ok(())
	}

	pub fn reload(&mut self) -> Result<&Self> {
		let new = Self::load(&self.path)?;

		drop(mem::replace(self, new));

		Ok(self)
	}

	pub fn is_place(&self) -> bool {
		if let Some(class) = &self.node.class_name {
			class == "DataModel"
		} else {
			false
		}
	}

	pub fn is_ts(&self) -> bool {
		for glob in &self.ignore_globs {
			if glob.matches("**/tsconfig.json") || glob.matches("**/package.json") {
				return true;
			}
		}

		fn walk(node: &ProjectNode) -> bool {
			if node.path.as_ref().is_some_and(|p| p.path().ends_with("@rbxts")) {
				return true;
			}

			for node in node.tree.values() {
				if walk(node) {
					return true;
				}
			}

			false
		}

		walk(&self.node)
	}

	pub fn is_wally(&self) -> bool {
		fn walk(node: &ProjectNode) -> bool {
			if node.path.as_ref().is_some_and(|p| p.path() == Path::new("Packages")) {
				return true;
			}

			for node in node.tree.values() {
				if walk(node) {
					return true;
				}
			}

			false
		}

		walk(&self.node)
	}

	pub fn is_asphalt(&self) -> bool {
		self.workspace_dir.join("asphalt.toml").exists()
	}

	pub fn effective_universe_id(&self) -> Option<u64> {
		self.publish.as_ref().and_then(|p| p.universe_id).or(self.game_id)
	}

	pub fn effective_place_id(&self) -> Option<u64> {
		self.publish
			.as_ref()
			.and_then(|p| p.place_id)
			.or_else(|| self.place_ids.first().copied())
	}

	pub fn managed_local_place_path(&self) -> PathBuf {
		self.workspace_dir.join(".xenon").join(format!("{}.rbxl", self.name))
	}

	pub fn find_node_by_path(&mut self, node_path: &NodePath) -> Option<&mut ProjectNode> {
		let mut node = &mut self.node;

		for name in node_path.iter() {
			node = node.tree.get_mut(name)?;
		}

		Some(node)
	}
}

pub fn resolve(path: PathBuf) -> Result<PathBuf> {
	let path = path.resolve()?;

	if path.is_file() || path.get_name().ends_with(".project.json") {
		return Ok(path);
	}

	if Config::new().smart_paths {
		let path = path.with_file_name(path.get_name().to_owned() + ".project.json");

		if path.exists() {
			return Ok(path);
		}
	}

	let default_project = path.join("default.project.json");

	if default_project.exists() {
		return Ok(default_project);
	}

	let glob = path.clone().join("*.project.json");

	if let Some(path) = Glob::from_path(&glob)?.first() {
		Ok(path)
	} else {
		Ok(default_project)
	}
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDetails {
	pub version: String,
	pub name: String,
	pub game_id: Option<u64>,
	pub place_ids: Vec<u64>,
	pub root_refs: Vec<Ref>,
	pub is_managed_local: bool,
}

impl ProjectDetails {
	pub fn from_project(project: &Project, tree: &Tree, is_managed_local: bool) -> Self {
		Self {
			version: env!("CARGO_PKG_VERSION").to_owned(),

			name: project.name.clone(),
			game_id: project.game_id,
			place_ids: project.place_ids.clone(),

			root_refs: if project.is_place() {
				tree.place_root_refs().to_owned()
			} else {
				vec![tree.root_ref()]
			},
			is_managed_local,
		}
	}
}

fn default_project_name() -> String {
	String::from("default")
}
