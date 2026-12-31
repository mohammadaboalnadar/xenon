use actix_web::{post, web, App, HttpRequest, HttpResponse, HttpServer, Responder};
use serde::Deserialize;
use std::{
	net::TcpListener,
	sync::{Arc, Mutex},
	thread,
	time::Duration,
};
use xenon::{
	open_cloud::{publish_place, PublishRequest},
	project::VersionType,
};

#[derive(Debug, Default, Clone)]
struct CapturedUpload {
	universe_id: u64,
	place_id: u64,
	version_type: String,
	api_key: String,
	content_type: String,
	body: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionQuery {
	version_type: String,
}

#[post("/universes/v1/{universe_id}/places/{place_id}/versions")]
async fn mock_upload(
	path: web::Path<(u64, u64)>,
	query: web::Query<VersionQuery>,
	req: HttpRequest,
	body: web::Bytes,
	state: web::Data<Arc<Mutex<Option<CapturedUpload>>>>,
) -> impl Responder {
	let (universe_id, place_id) = path.into_inner();
	let api_key = req
		.headers()
		.get("x-api-key")
		.and_then(|v| v.to_str().ok())
		.unwrap_or_default()
		.to_owned();
	let content_type = req
		.headers()
		.get("content-type")
		.and_then(|v| v.to_str().ok())
		.unwrap_or_default()
		.to_owned();

	if api_key == "invalid-key" {
		return HttpResponse::Unauthorized().body(r#"{"message":"Unauthorized"}"#);
	}

	*state.lock().unwrap() = Some(CapturedUpload {
		universe_id,
		place_id,
		version_type: query.version_type.clone(),
		api_key,
		content_type,
		body: body.to_vec(),
	});

	HttpResponse::Ok()
		.content_type("application/json")
		.body(r#"{"versionNumber":42}"#)
}

fn start_mock_server() -> (String, Arc<Mutex<Option<CapturedUpload>>>) {
	let listener = TcpListener::bind("127.0.0.1:0").unwrap();
	let port = listener.local_addr().unwrap().port();
	let captured: Arc<Mutex<Option<CapturedUpload>>> = Arc::new(Mutex::new(None));
	let state = captured.clone();

	thread::spawn(move || {
		let sys = actix_web::rt::System::new();
		sys.block_on(async move {
			HttpServer::new(move || App::new().app_data(web::Data::new(state.clone())).service(mock_upload))
				.listen(listener)
				.unwrap()
				.run()
				.await
				.unwrap();
		});
	});

	thread::sleep(Duration::from_millis(80));
	(format!("http://127.0.0.1:{port}"), captured)
}

#[test]
fn open_cloud_publish_saved_and_published_and_auth_error() {
	let (base_url, captured) = start_mock_server();
	let payload = b"<roblox!fake-rbxl-bytes>".to_vec();

	// 1. Default Saved upload
	let resp = publish_place(PublishRequest {
		base_url: &base_url,
		universe_id: 111222,
		place_id: 333444,
		version_type: VersionType::Saved,
		api_key: "secret-open-cloud-key",
		rbxl_bytes: payload.clone(),
	})
	.unwrap();

	assert_eq!(resp.version_number, 42);
	{
		let cap = captured.lock().unwrap().clone().expect("request captured");
		assert_eq!(cap.universe_id, 111222);
		assert_eq!(cap.place_id, 333444);
		assert_eq!(cap.version_type, "Saved");
		assert_eq!(cap.api_key, "secret-open-cloud-key");
		assert_eq!(cap.content_type, "application/octet-stream");
		assert_eq!(cap.body, payload);
	}

	// 2. Explicit Published upload
	let resp2 = publish_place(PublishRequest {
		base_url: &base_url,
		universe_id: 111222,
		place_id: 333444,
		version_type: VersionType::Published,
		api_key: "secret-open-cloud-key",
		rbxl_bytes: payload.clone(),
	})
	.unwrap();
	assert_eq!(resp2.version_number, 42);
	assert_eq!(captured.lock().unwrap().as_ref().unwrap().version_type, "Published");

	// 3. Unauthorized error surfaces actionable diagnostic
	let err = publish_place(PublishRequest {
		base_url: &base_url,
		universe_id: 111222,
		place_id: 333444,
		version_type: VersionType::Saved,
		api_key: "invalid-key",
		rbxl_bytes: payload,
	})
	.unwrap_err();
	let err_str = err.to_string();
	assert!(err_str.contains("401"), "Expected HTTP 401 in error: {err_str}");
}
