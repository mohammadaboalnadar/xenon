use actix_msgpack::MsgPack;
use actix_web::{post, web::Data, HttpResponse, Responder};
use log::trace;
use std::sync::Arc;

use crate::core::{
	control::{ClientStatusReport, ExecResult},
	Core,
};

#[post("/client/status")]
pub async fn report_status(request: MsgPack<ClientStatusReport>, core: Data<Arc<Core>>) -> impl Responder {
	trace!("Received client status update from client {}", request.client_id);

	if !core.queue().is_subscribed(request.client_id) {
		return HttpResponse::Unauthorized().body("Not subscribed");
	}

	core.control().update_client_status(request.0);
	HttpResponse::Ok().body("Status updated")
}

#[post("/client/exec-result")]
pub async fn report_exec_result(request: MsgPack<ExecResult>, core: Data<Arc<Core>>) -> impl Responder {
	trace!("Received exec result for request {}", request.request_id);

	core.control().complete_exec(request.0);
	HttpResponse::Ok().body("Exec result recorded")
}
