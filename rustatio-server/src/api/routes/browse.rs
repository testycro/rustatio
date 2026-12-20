use axum::{extract::Query, http::StatusCode, response::Response, routing::get, Router};
use serde::{Deserialize, Serialize};

use crate::api::{
    common::{ApiError, ApiSuccess},
    guard, ServerState,
};

#[derive(Deserialize)]
pub struct BrowseQuery {
    #[serde(default = "default_path")]
    pub path: String,
}

fn default_path() -> String {
    "/".to_string()
}

#[derive(Serialize)]
pub struct BrowseEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

#[derive(Serialize)]
pub struct BrowseResponse {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<BrowseEntry>,
}

/// Lists the sub-folders and `.torrent` files of a folder of the server.
///
/// Only folders inside the allowed roots (see [`guard::allowed_roots`]) are listed: this used
/// to expose the whole filesystem of the server (`/etc`, `/root`...). Asking for a parent of
/// the roots (such as `/`, where the folder picker starts) lists the roots themselves.
pub async fn browse_directory(Query(query): Query<BrowseQuery>) -> Response {
    let roots = guard::allowed_roots();
    let canonical = match guard::resolve_allowed_dir(&query.path, &roots) {
        Ok(path) => path,
        Err(error) => {
            return list_roots_under(&query.path, &roots)
                .unwrap_or_else(|| ApiError::response(StatusCode::FORBIDDEN, error))
        }
    };

    // No way up out of a root
    let parent = if roots.contains(&canonical) {
        None
    } else {
        canonical.parent().map(|p| p.to_string_lossy().to_string())
    };

    let entries = match std::fs::read_dir(&canonical) {
        Ok(entries) => entries,
        Err(e) => {
            return ApiError::response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to read directory: {e}"),
            );
        }
    };

    let mut result: Vec<BrowseEntry> = Vec::new();

    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };

        let name = entry.file_name().to_string_lossy().to_string();

        // Skip hidden files/dirs
        if name.starts_with('.') {
            continue;
        }

        let entry_path = entry.path().to_string_lossy().to_string();
        let is_dir = file_type.is_dir();

        let size = if is_dir { None } else { entry.metadata().ok().map(|m| m.len()) };

        // Only show directories and .torrent files
        if is_dir || name.ends_with(".torrent") {
            result.push(BrowseEntry { name, path: entry_path, is_dir, size });
        }
    }

    // Sort: directories first, then files, both alphabetically
    result.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });

    ApiSuccess::response(BrowseResponse {
        path: canonical.to_string_lossy().to_string(),
        parent,
        entries: result,
    })
}

/// When `path` is a folder above some allowed roots, a listing of those roots.
fn list_roots_under(path: &str, roots: &[std::path::PathBuf]) -> Option<Response> {
    let canonical = std::path::Path::new(path).canonicalize().ok()?;
    let entries: Vec<BrowseEntry> = roots
        .iter()
        .filter(|root| root.starts_with(&canonical))
        .map(|root| BrowseEntry {
            name: root.to_string_lossy().to_string(),
            path: root.to_string_lossy().to_string(),
            is_dir: true,
            size: None,
        })
        .collect();
    if entries.is_empty() {
        return None;
    }
    Some(ApiSuccess::response(BrowseResponse {
        path: canonical.to_string_lossy().to_string(),
        parent: None,
        entries,
    }))
}

pub fn router() -> Router<ServerState> {
    Router::new().route("/browse", get(browse_directory))
}
