//! Authentication middleware for API token validation.

use axum::{
    extract::Request,
    http::{header, header::AUTHORIZATION, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static AUTH_TOKEN: OnceLock<Option<String>> = OnceLock::new();

pub fn get_auth_token() -> Option<&'static str> {
    AUTH_TOKEN.get_or_init(|| std::env::var("AUTH_TOKEN").ok().filter(|s| !s.is_empty())).as_deref()
}

pub fn is_auth_enabled() -> bool {
    get_auth_token().is_some()
}

#[derive(Serialize)]
struct AuthError {
    success: bool,
    error: String,
    auth_required: bool,
}

impl AuthError {
    fn unauthorized() -> Response {
        (
            StatusCode::UNAUTHORIZED,
            Json(Self {
                success: false,
                error: "Authentication required. Provide Authorization: Bearer <token> header."
                    .into(),
                auth_required: true,
            }),
        )
            .into_response()
    }

    fn cross_site() -> Response {
        (
            StatusCode::FORBIDDEN,
            Json(Self {
                success: false,
                error: "Cross-site request refused (set CORS_ALLOWED_ORIGINS to allow it).".into(),
                auth_required: false,
            }),
        )
            .into_response()
    }

    fn forbidden() -> Response {
        (
            StatusCode::FORBIDDEN,
            Json(Self {
                success: false,
                error: "Invalid authentication token.".into(),
                auth_required: true,
            }),
        )
            .into_response()
    }
}

/// Validates Authorization header or query token against `AUTH_TOKEN`.
/// If `AUTH_TOKEN` is not set, all requests are allowed.
pub async fn auth_middleware(request: Request, next: Next) -> Response {
    if is_blocked_cross_site(request.headers()) {
        return AuthError::cross_site();
    }

    let Some(expected_token) = get_auth_token() else {
        return next.run(request).await;
    };

    let auth_header = request.headers().get(AUTHORIZATION).and_then(|value| value.to_str().ok());

    if let Some(header) = auth_header {
        if let Some(provided_token) = header.strip_prefix("Bearer ") {
            if constant_time_eq(provided_token.as_bytes(), expected_token.as_bytes()) {
                return next.run(request).await;
            }
            return AuthError::forbidden();
        }
    }

    if is_sse_request(request.method(), request.uri().path()) {
        match query_credential(request.uri().query()) {
            Some(QueryCredential::Ticket(ticket)) => {
                if consume_stream_ticket(&ticket) {
                    return next.run(request).await;
                }
                return AuthError::forbidden();
            }
            Some(QueryCredential::Token(token)) if legacy_query_token_allowed() => {
                if constant_time_eq(token.as_bytes(), expected_token.as_bytes()) {
                    return next.run(request).await;
                }
                return AuthError::forbidden();
            }
            _ => {}
        }
    }

    AuthError::unauthorized()
}

/// Headers added to every response.
///
/// - `Referrer-Policy: no-referrer`: no URL of the UI leaks to trackers or other sites.
/// - `X-Content-Type-Options: nosniff`: a served file is never run as another type.
/// - `Cache-Control: no-store` on `/api/*`: answers (instances, proxy settings, logs...) are
///   not kept by the browser or a shared cache.
pub async fn security_headers(request: Request, next: Next) -> Response {
    let is_api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.entry(header::REFERRER_POLICY).or_insert(HeaderValue::from_static("no-referrer"));
    headers.entry(header::X_CONTENT_TYPE_OPTIONS).or_insert(HeaderValue::from_static("nosniff"));
    if is_api {
        headers.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    }
    response
}

// =============================================================================
// SSE stream tickets
// =============================================================================

/// How long a stream ticket stays valid before it is used.
const STREAM_TICKET_TTL: Duration = Duration::from_secs(30);
/// Upper bound of unused tickets kept in memory (oldest dropped first).
const MAX_STREAM_TICKETS: usize = 256;

fn stream_tickets() -> &'static Mutex<HashMap<String, Instant>> {
    static TICKETS: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    TICKETS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Issues a random single-use ticket for one SSE connection.
///
/// `EventSource` cannot send an `Authorization` header, so the browser used to put the
/// long-lived `AUTH_TOKEN` in the URL (`?token=`), where it ends up in reverse proxy logs,
/// browser history and devtools. The UI now trades its token (sent in the header) for a
/// ticket that only opens one stream and expires after a few seconds.
pub fn issue_stream_ticket() -> String {
    // 43 characters of the nanoid alphabet (64 symbols) = 258 bits from a CSPRNG
    let ticket = nanoid::nanoid!(43);
    let now = Instant::now();
    let Ok(mut tickets) = stream_tickets().lock() else {
        return ticket;
    };
    tickets.retain(|_, issued| now.duration_since(*issued) < STREAM_TICKET_TTL);
    if tickets.len() >= MAX_STREAM_TICKETS {
        if let Some(oldest) =
            tickets.iter().min_by_key(|(_, issued)| **issued).map(|(key, _)| key.clone())
        {
            tickets.remove(&oldest);
        }
    }
    tickets.insert(ticket.clone(), now);
    ticket
}

/// Removes the ticket and tells whether it was valid (known and not expired).
fn consume_stream_ticket(ticket: &str) -> bool {
    let Ok(mut tickets) = stream_tickets().lock() else {
        return false;
    };
    tickets.remove(ticket).is_some_and(|issued| issued.elapsed() < STREAM_TICKET_TTL)
}

/// `?token=<AUTH_TOKEN>` on SSE endpoints is refused unless `ALLOW_QUERY_TOKEN=true`
/// (kept for old scripts; prefer the `Authorization` header or a stream ticket).
fn legacy_query_token_allowed() -> bool {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| {
        std::env::var("ALLOW_QUERY_TOKEN")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
    })
}

#[derive(Debug, PartialEq, Eq)]
enum QueryCredential {
    Ticket(String),
    Token(String),
}

/// First `ticket=` or `token=` parameter of the query string (a ticket wins).
fn query_credential(query: Option<&str>) -> Option<QueryCredential> {
    let mut token = None;
    for param in query?.split('&') {
        if let Some(value) = param.strip_prefix("ticket=") {
            let decoded = urlencoding::decode(value).ok()?;
            return Some(QueryCredential::Ticket(decoded.into_owned()));
        }
        if token.is_none() {
            if let Some(value) = param.strip_prefix("token=") {
                token =
                    urlencoding::decode(value).ok().map(|v| QueryCredential::Token(v.into_owned()));
            }
        }
    }
    token
}

/// Blocks `Sec-Fetch-Site: cross-site` requests unless `CORS_ALLOWED_ORIGINS` is set.
fn is_blocked_cross_site(headers: &HeaderMap) -> bool {
    static CORS_OPEN: OnceLock<bool> = OnceLock::new();
    let cors_open = *CORS_OPEN.get_or_init(|| {
        std::env::var("CORS_ALLOWED_ORIGINS").is_ok_and(|origins| !origins.trim().is_empty())
    });
    !cors_open && is_cross_site(headers)
}

fn is_cross_site(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("cross-site"))
}

/// Query-string credentials (stream tickets) are only accepted for the SSE
/// endpoints, because `EventSource` cannot set an `Authorization` header. All
/// other routes must use the header.
fn is_sse_request(method: &Method, path: &str) -> bool {
    *method == Method::GET
        && matches!(
            path,
            "/logs" | "/events" | "/stream" | "/api/logs" | "/api/events" | "/api/stream"
        )
}

/// Compares two secrets without stopping at the first different byte, so the response time
/// does not reveal how much of the token was guessed. A length mismatch is folded into the
/// result instead of returning early.
fn constant_time_eq(expected: &[u8], actual: &[u8]) -> bool {
    let len = expected.len().max(actual.len());
    let mut result = u8::from(expected.len() != actual.len());
    for index in 0..len {
        let left = expected.get(index).copied().unwrap_or(0);
        let right = actual.get(index).copied().unwrap_or(0);
        result |= left ^ right;
    }
    std::hint::black_box(result) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_constant_time_eq() {
        assert!(constant_time_eq(b"hello", b"hello"));
        assert!(!constant_time_eq(b"hello", b"world"));
        assert!(!constant_time_eq(b"hello", b"hell"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn test_cross_site_detection() {
        let mut headers = HeaderMap::new();
        assert!(!is_cross_site(&headers));
        headers.insert("sec-fetch-site", "same-origin".parse().unwrap_or_else(|_| unreachable!()));
        assert!(!is_cross_site(&headers));
        headers.insert("sec-fetch-site", "cross-site".parse().unwrap_or_else(|_| unreachable!()));
        assert!(is_cross_site(&headers));
    }

    #[test]
    fn test_query_credentials_allowed_only_for_sse_get() {
        assert!(is_sse_request(&Method::GET, "/logs"));
        assert!(is_sse_request(&Method::GET, "/events"));
        assert!(is_sse_request(&Method::GET, "/stream"));
        assert!(is_sse_request(&Method::GET, "/api/logs"));
        assert!(is_sse_request(&Method::GET, "/api/events"));
        assert!(is_sse_request(&Method::GET, "/api/stream"));

        assert!(!is_sse_request(&Method::POST, "/logs"));
        assert!(!is_sse_request(&Method::POST, "/stream"));
        assert!(!is_sse_request(&Method::GET, "/instances"));
        assert!(!is_sse_request(&Method::GET, "/api/instances"));
        assert!(!is_sse_request(&Method::GET, "/auth/verify"));
    }

    #[test]
    fn test_query_credential_parsing() {
        assert_eq!(query_credential(None), None);
        assert_eq!(query_credential(Some("a=1")), None);
        assert_eq!(
            query_credential(Some("token=a%20b")),
            Some(QueryCredential::Token("a b".into()))
        );
        assert_eq!(
            query_credential(Some("token=x&ticket=abc")),
            Some(QueryCredential::Ticket("abc".into()))
        );
    }

    #[test]
    fn test_stream_ticket_is_single_use() {
        let ticket = issue_stream_ticket();
        assert!(ticket.len() >= 40);
        assert!(consume_stream_ticket(&ticket));
        assert!(!consume_stream_ticket(&ticket));
        assert!(!consume_stream_ticket("unknown"));
        assert_ne!(issue_stream_ticket(), issue_stream_ticket());
    }

    #[test]
    fn test_constant_time_eq_lengths() {
        assert!(!constant_time_eq(b"secret", b"secret-longer"));
        assert!(!constant_time_eq(b"secret\0", b"secret"));
    }
}
