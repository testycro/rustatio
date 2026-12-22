use axum::{
    body::{Body, Bytes},
    http::{header, HeaderMap, HeaderValue, StatusCode, Uri},
    response::{IntoResponse, Redirect, Response},
};
use flate2::{write::GzEncoder, Compression};
use rust_embed::Embed;
use std::{
    borrow::Cow,
    collections::HashMap,
    io::Write,
    sync::{Mutex, OnceLock, PoisonError},
};

#[derive(Embed)]
#[folder = "../ui/dist"]
struct Assets;

/// Files of `assets/` carry a hash of their content in their name: a new version of the UI has
/// new names, so the browser never has to ask for them again.
const CACHE_FOREVER: HeaderValue = HeaderValue::from_static("public, max-age=31536000, immutable");
/// Other files (`index.html`, icons) keep their name: the browser keeps them but asks each time
/// whether they changed (answered by an empty 304 when they did not).
const CACHE_REVALIDATE: HeaderValue = HeaderValue::from_static("no-cache");

/// Smaller files gain nothing from compression.
const MIN_GZIP_BYTES: usize = 1024;

pub async fn static_handler(uri: Uri, headers: HeaderMap) -> impl IntoResponse {
    let path = uri.path().trim_start_matches('/');

    // Try to serve the exact path first
    if let Some(file) = Assets::get(path) {
        return file_response(path, file.metadata.sha256_hash(), file.data, &headers);
    }

    // For SPA routing, serve index.html for non-asset paths
    if !path.contains('.') || path.is_empty() {
        if let Some(root) = relative_root(path) {
            return Redirect::temporary(&root).into_response();
        }
        if let Some(file) = Assets::get("index.html") {
            return file_response("index.html", file.metadata.sha256_hash(), file.data, &headers);
        }
    }

    // 404 for everything else
    (StatusCode::NOT_FOUND, "Not Found").into_response()
}

/// `hash` is the SHA-256 of `data`.
fn file_response(
    path: &str,
    hash: [u8; 32],
    data: Cow<'static, [u8]>,
    request: &HeaderMap,
) -> Response {
    // Weak: the same tag stands for the plain and the compressed file
    let etag = format!("W/\"{}\"", hex::encode(&hash[..16]));
    let cache = if path.starts_with("assets/") { CACHE_FOREVER } else { CACHE_REVALIDATE };
    let not_modified = matches_etag(request, &etag);

    let mut response = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let data = match data {
            Cow::Borrowed(data) => Bytes::from_static(data),
            Cow::Owned(data) => Bytes::from(data),
        };
        let gzipped = (is_compressible(mime.essence_str())
            && data.len() >= MIN_GZIP_BYTES
            && accepts_gzip(request))
        .then(|| gzipped(hash, &data))
        .flatten();
        let encoded = gzipped.is_some();
        let mut response = Response::new(Body::from(gzipped.unwrap_or(data)));
        if let Ok(mime) = HeaderValue::from_str(mime.as_ref()) {
            response.headers_mut().insert(header::CONTENT_TYPE, mime);
        }
        if encoded {
            response
                .headers_mut()
                .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
        response
    };

    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, cache);
    headers.append(header::VARY, HeaderValue::from_static("accept-encoding"));
    if let Ok(etag) = HeaderValue::from_str(&etag) {
        headers.insert(header::ETAG, etag);
    }
    response
}

/// The compressed file, kept in memory: each file is compressed once, when it is first asked
/// for. Kept by content hash, so a file changed on disk (debug builds) is compressed again.
fn gzipped(hash: [u8; 32], data: &[u8]) -> Option<Bytes> {
    static CACHE: OnceLock<Mutex<HashMap<[u8; 32], Bytes>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(done) = cache.lock().unwrap_or_else(PoisonError::into_inner).get(&hash) {
        return Some(done.clone());
    }

    let mut encoder = GzEncoder::new(Vec::with_capacity(data.len() / 3), Compression::default());
    encoder.write_all(data).ok()?;
    let done = Bytes::from(encoder.finish().ok()?);
    cache.lock().unwrap_or_else(PoisonError::into_inner).insert(hash, done.clone());
    Some(done)
}

/// Text formats and WASM; images and fonts are already compressed.
fn is_compressible(mime: &str) -> bool {
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/javascript"
                | "application/json"
                | "application/manifest+json"
                | "application/wasm"
                | "image/svg+xml"
        )
}

fn header_items(headers: &HeaderMap, name: header::HeaderName) -> impl Iterator<Item = &str> {
    headers
        .get_all(name)
        .into_iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
}

/// `gzip` is listed in `Accept-Encoding`, and not refused by `q=0`.
fn accepts_gzip(headers: &HeaderMap) -> bool {
    header_items(headers, header::ACCEPT_ENCODING).any(|item| {
        let mut parts = item.split(';').map(str::trim);
        let named = parts.next().is_some_and(|name| name.eq_ignore_ascii_case("gzip"));
        let refused = parts
            .filter_map(|part| part.strip_prefix("q="))
            .any(|q| q.parse::<f32>().is_ok_and(|q| q <= 0.0));
        named && !refused
    })
}

fn matches_etag(headers: &HeaderMap, etag: &str) -> bool {
    let bare = |tag: &str| tag.trim_start_matches("W/").to_string();
    header_items(headers, header::IF_NONE_MATCH).any(|tag| tag == "*" || bare(tag) == bare(etag))
}

/// The UI loads its assets and the API through relative URLs, so it also works
/// behind a reverse proxy that strips a path prefix the server never sees. From
/// a nested path those URLs would resolve against the wrong directory, so the
/// browser is sent back to the app root with a relative redirect instead.
fn relative_root(path: &str) -> Option<String> {
    let depth = path.matches('/').count();
    (depth > 0).then(|| "../".repeat(depth))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_root_climbs_one_level_per_directory() {
        assert_eq!(relative_root(""), None);
        assert_eq!(relative_root("some"), None);
        assert_eq!(relative_root("some/"), Some("../".into()));
        assert_eq!(relative_root("some/page"), Some("../".into()));
        assert_eq!(relative_root("some/page/"), Some("../../".into()));
    }

    #[tokio::test]
    async fn nested_path_redirects_to_app_root() {
        let response =
            static_handler(Uri::from_static("/some/page"), HeaderMap::new()).await.into_response();
        assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(response.headers()[header::LOCATION], "../");
    }

    #[tokio::test]
    async fn top_level_path_is_not_redirected() {
        let response =
            static_handler(Uri::from_static("/some"), HeaderMap::new()).await.into_response();
        assert!(!response.status().is_redirection());
    }

    /// Not an embedded file: the UI is not built when the tests run in the CI.
    fn respond(path: &str, content: &'static str, request: &HeaderMap) -> Response {
        let mut hash = [0; 32];
        hash[..8].copy_from_slice(&(content.len() as u64).to_le_bytes());
        file_response(path, hash, Cow::Borrowed(content.as_bytes()), request)
    }

    fn request(name: header::HeaderName, value: &'static str) -> HeaderMap {
        HeaderMap::from_iter([(name, HeaderValue::from_static(value))])
    }

    #[tokio::test]
    async fn text_is_compressed_when_the_browser_accepts_it() {
        let text: &'static str = Box::leak("rustatio ".repeat(1000).into_boxed_str());
        let accepts = request(header::ACCEPT_ENCODING, "br, gzip;q=0.8");
        let response = respond("assets/app-abc.js", text, &accepts);
        assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(response.headers()[header::VARY], "accept-encoding");
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.expect("body");
        assert!(body.len() < text.len() / 10);
        let mut plain = String::new();
        std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&body[..]), &mut plain)
            .expect("valid gzip");
        assert_eq!(plain, text);

        let plain = respond("assets/app-abc.js", text, &HeaderMap::new());
        assert!(!plain.headers().contains_key(header::CONTENT_ENCODING));
        let image = respond("icon.png", text, &accepts);
        assert!(!image.headers().contains_key(header::CONTENT_ENCODING));
        let small = respond("assets/tiny-abc.js", "1", &accepts);
        assert!(!small.headers().contains_key(header::CONTENT_ENCODING));
    }

    #[test]
    fn gzip_can_be_refused() {
        assert!(accepts_gzip(&request(header::ACCEPT_ENCODING, "gzip, deflate, br")));
        assert!(!accepts_gzip(&request(header::ACCEPT_ENCODING, "gzip;q=0, br")));
        assert!(!accepts_gzip(&request(header::ACCEPT_ENCODING, "br")));
        assert!(!accepts_gzip(&HeaderMap::new()));
    }

    #[test]
    fn hashed_files_are_kept_and_the_others_revalidated() {
        let none = HeaderMap::new();
        let asset = respond("assets/app-abc.js", "x", &none);
        assert_eq!(asset.headers()[header::CACHE_CONTROL], CACHE_FOREVER);
        let index = respond("index.html", "x", &none);
        assert_eq!(index.headers()[header::CACHE_CONTROL], CACHE_REVALIDATE);

        let mut again = HeaderMap::new();
        again.insert(header::IF_NONE_MATCH, index.headers()[header::ETAG].clone());
        let response = respond("index.html", "x", &again);
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        let changed = request(header::IF_NONE_MATCH, "W/\"other\"");
        assert_eq!(respond("index.html", "x", &changed).status(), StatusCode::OK);
    }
}
