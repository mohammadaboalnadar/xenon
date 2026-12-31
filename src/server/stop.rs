use actix_web::{post, HttpResponse, Responder};
use log::{info, trace};
use std::process;

use crate::util;

#[post("/stop")]
async fn main() -> impl Responder {
	trace!("Received request: stop");
	info!("Stopping Xenon!");

	util::kill_process(process::id());

	HttpResponse::Ok().body("Xenon stopped successfully")
}
