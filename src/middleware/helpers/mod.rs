use rbx_dom_weak::{types::Ref, WeakDom};

use crate::{
	core::{helpers::apply_migrations, snapshot::Snapshot},
	Properties,
};

mod binary_asset;
mod markdown;
mod snapshot;

pub use binary_asset::is_binary_asset_class;

#[inline]
pub fn save_binary_asset(class: &str, properties: &Properties) -> Option<String> {
	let mut properties = properties.clone();
	apply_migrations(class, &mut properties);

	binary_asset::save_binary_asset(class, &properties)
}

#[inline]
pub fn snapshot_from_dom(dom: WeakDom, id: Ref) -> Snapshot {
	snapshot::snapshot_from_dom(dom, id)
}

#[inline]
pub fn markdown_to_rich_text(text: &str) -> String {
	markdown::parse(text)
}
