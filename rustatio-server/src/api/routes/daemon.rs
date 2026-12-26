//! Admin API of the built-in daemon (rules, log watcher, settings).
//!
//! The daemon runs inside the server (see `rustatio-daemon`); the Daemon view reaches its admin
//! API through `/api/daemon-admin/api/*`. This router lives behind the regular `auth_middleware`,
//! so `AUTH_TOKEN` protects it, and cross-site requests are refused there too.

use axum::{
    body::{to_bytes, Body},
    extract::{Request, State},
    http::{header, StatusCode},
    response::Response,
    routing::any,
    Router,
};
use serde_json::Value;

use crate::api::{common::ApiError, ServerState};

const MAX_BODY_BYTES: usize = 5 * 1024 * 1024;
/// Path prefix inside the `/api` router (the `/api` part is already stripped by `nest`).
const PREFIX: &str = "/daemon-admin/api";

async fn admin(State(state): State<ServerState>, request: Request) -> Response {
    let Some(daemon) = state.daemon else {
        return ApiError::response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Admin daemon is disabled (set DAEMON_ENABLED=true).",
        );
    };

    let (parts, body) = request.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_BODY_BYTES).await else {
        return ApiError::response(StatusCode::PAYLOAD_TOO_LARGE, "Request body too large.");
    };
    // An unreadable body is passed as nothing: the daemon answers "JSON invalide"
    let payload: Option<Value> = serde_json::from_slice(&bytes).ok();

    let path = parts.uri.path().strip_prefix(PREFIX).unwrap_or_default();
    let query = parts.uri.query().unwrap_or_default();
    let (status, json) = daemon.handle(parts.method.as_str(), path, query, payload).await;

    Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(json.to_string()))
        .unwrap_or_else(|_| {
            ApiError::response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to build the response.")
        })
}

pub fn router() -> Router<ServerState> {
    Router::new().route("/daemon-admin/api/{*path}", any(admin))
}
