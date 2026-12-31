use anyhow::{bail, Context, Result};
use reqwest::{
	blocking::Client,
	header::{HeaderMap, HeaderValue, CONTENT_TYPE},
};
use serde::Deserialize;

use crate::project::VersionType;

pub const DEFAULT_OPEN_CLOUD_BASE_URL: &str = "https://apis.roblox.com";

#[derive(Debug, Clone)]
pub struct PublishRequest<'a> {
	pub base_url: &'a str,
	pub universe_id: u64,
	pub place_id: u64,
	pub version_type: VersionType,
	pub api_key: &'a str,
	pub rbxl_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublishResponse {
	pub version_number: u64,
}

/// Uploads a binary `.rbxl` buffer to Roblox Open Cloud Place Publishing API.
///
/// Endpoint: `POST {base_url}/universes/v1/{universe_id}/places/{place_id}/versions?versionType={Saved|Published}`
pub fn publish_place(req: PublishRequest<'_>) -> Result<PublishResponse> {
	if req.api_key.trim().is_empty() {
		bail!("Roblox Open Cloud API key is empty. Set ROBLOX_API_KEY or pass --api-key.");
	}

	let base = req.base_url.trim_end_matches('/');
	let url = format!(
		"{base}/universes/v1/{}/places/{}/versions?versionType={}",
		req.universe_id,
		req.place_id,
		req.version_type.as_open_cloud_str()
	);

	let mut headers = HeaderMap::new();
	headers.insert(
		"x-api-key",
		HeaderValue::from_str(req.api_key.trim()).context("Invalid characters in Open Cloud API key")?,
	);
	headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));

	let mut builder = Client::builder();
	if base.starts_with("http://127.0.0.1") || base.starts_with("http://localhost") {
		builder = builder.no_proxy();
	}

	let client = builder
		.build()
		.context("Failed to initialize HTTP client for Open Cloud")?;

	let response = client
		.post(&url)
		.headers(headers)
		.body(req.rbxl_bytes)
		.send()
		.with_context(|| format!("Failed to reach Roblox Open Cloud endpoint {url}"))?;

	let status = response.status();
	let body = response.text().unwrap_or_default();

	if !status.is_success() {
		let hint = match status.as_u16() {
			401 => "Invalid or expired API key (check ROBLOX_API_KEY).",
			403 => "API key lacks `universe-places:write` permission or IP allowlist blocks this runner.",
			404 => "Universe ID or Place ID not found (verify publish.universeId / publish.placeId).",
			413 => "Place binary exceeds Roblox Open Cloud upload size limit.",
			429 => "Rate limited by Roblox Open Cloud. Retry shortly.",
			_ => "Roblox Open Cloud rejected the upload.",
		};
		bail!(
			"Open Cloud upload failed (HTTP {}): {} Response: {}",
			status.as_u16(),
			hint,
			body
		);
	}

	let parsed: PublishResponse =
		serde_json::from_str(&body).with_context(|| format!("Unexpected Open Cloud response body: {body}"))?;

	Ok(parsed)
}
