//! Authentication endpoints.

use axum::{
    response::Response,
    routing::{get, post},
    Router,
};
use serde::Serialize;
use utoipa::ToSchema;

use crate::api::{
    common::{ApiSuccess, EmptyData},
    middleware, ServerState,
};

#[derive(Serialize, ToSchema)]
pub struct AuthStatusResponse {
    pub auth_enabled: bool,
}

/// Check if authentication is enabled (no auth required)
#[utoipa::path(
    get,
    path = "/auth/status",
    tag = "auth",
    summary = "Check authentication status",
    description = "Returns whether authentication is enabled on the server. This endpoint does not require authentication.",
    responses(
        (status = 200, description = "Auth status retrieved", body = ApiSuccess<AuthStatusResponse>)
    )
)]
pub async fn auth_status() -> Response {
    ApiSuccess::response(AuthStatusResponse { auth_enabled: middleware::is_auth_enabled() })
}

/// Verify authentication token
#[utoipa::path(
    get,
    path = "/auth/verify",
    tag = "auth",
    summary = "Verify authentication token",
    description = "Verifies the provided authentication token. Returns success if the token is valid.",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Token is valid", body = ApiSuccess<EmptyData>),
        (status = 401, description = "Invalid or missing token", body = crate::api::common::ApiError)
    )
)]
pub async fn verify_auth() -> Response {
    ApiSuccess::response(EmptyData {})
}

#[derive(Serialize, ToSchema)]
pub struct StreamTicketResponse {
    /// Single-use ticket for one SSE connection (`?ticket=`), valid 30 seconds
    pub ticket: String,
    pub expires_in: u64,
}

/// Issue a single-use ticket for an SSE stream
#[utoipa::path(
    post,
    path = "/auth/stream-ticket",
    tag = "auth",
    summary = "Get a single-use SSE ticket",
    description = "Browsers cannot send an Authorization header with EventSource. Instead of putting AUTH_TOKEN in the URL, ask for a ticket with the header, then open /stream, /events or /logs with ?ticket=<ticket>. A ticket opens one connection and expires after 30 seconds.",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Ticket issued", body = ApiSuccess<StreamTicketResponse>),
        (status = 401, description = "Missing token", body = crate::api::common::ApiError)
    )
)]
pub async fn stream_ticket() -> Response {
    ApiSuccess::response(StreamTicketResponse {
        ticket: middleware::issue_stream_ticket(),
        expires_in: 30,
    })
}

pub fn public_router() -> Router<ServerState> {
    Router::new().route("/auth/status", get(auth_status))
}

pub fn router() -> Router<ServerState> {
    Router::new()
        .route("/auth/verify", get(verify_auth))
        .route("/auth/stream-ticket", post(stream_ticket))
}
