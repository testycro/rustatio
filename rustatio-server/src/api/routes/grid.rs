use axum::{
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::StatusCode,
    response::Response,
    routing::{get, post, put},
    Json, Router,
};
use rustatio_core::{
    FakerConfig, GridImportSettings, InstanceSummary, PresetSettings, TorrentSummary,
};
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;

use crate::api::{
    common::{ApiError, ApiSuccess},
    guard, ServerState,
};
use crate::services::events::{EventBroadcaster, InstanceEvent};
use crate::services::persistence::InstanceSource;
use crate::services::InstanceBuildContext;
use crate::services::InstanceLifecycle;
use crate::services::TrackerEdit;

#[derive(Deserialize)]
pub struct GridIdsRequest {
    pub ids: Vec<String>,
}

#[derive(Deserialize)]
pub struct GridDeleteRequest {
    pub ids: Vec<String>,
    /// Absolute folder where the torrent files of watch folder instances are archived
    #[serde(default)]
    pub archive_dir: Option<String>,
}

#[derive(Deserialize)]
pub struct GridTagRequest {
    pub ids: Vec<String>,
    #[serde(default)]
    pub add_tags: Vec<String>,
    #[serde(default)]
    pub remove_tags: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GridUpdateConfigRequest {
    pub ids: Vec<String>,
    pub config: PresetSettings,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GridImportFolderRequest {
    pub path: String,
    #[serde(default)]
    pub config: GridImportSettings,
}

#[derive(Deserialize)]
pub struct GridBulkUpdateConfigEntry {
    pub id: String,
    /// The settings to change, the others are kept.
    pub config: serde_json::Value,
}

#[derive(Serialize)]
pub struct GridImportResponse {
    pub imported: Vec<GridImportedInstance>,
    pub duplicates: Vec<String>,
    pub errors: Vec<String>,
}

#[derive(Serialize)]
pub struct GridImportedInstance {
    pub id: String,
    pub name: String,
    pub info_hash: String,
}

#[derive(Serialize)]
pub struct GridActionResponse {
    pub succeeded: Vec<String>,
    pub failed: Vec<GridActionError>,
}

#[derive(Serialize)]
pub struct GridDeleteResponse {
    pub succeeded: Vec<String>,
    pub failed: Vec<GridActionError>,
    /// New locations of the torrent files that were archived
    pub archived: Vec<String>,
}

#[derive(Serialize)]
pub struct GridActionError {
    pub id: String,
    pub error: String,
}

fn is_torrent_upload_field(name: Option<&str>, file_name: Option<&str>) -> bool {
    if matches!(name, Some("config")) {
        return false;
    }

    matches!(name, Some("files" | "file")) || file_name.is_some()
}

/// Max `.torrent` size read by a folder import.
const MAX_FOLDER_TORRENT_BYTES: u64 = crate::api::guard::MAX_TORRENT_FILE_BYTES as u64;

const fn has_grid_import_items(
    torrents: &[(String, TorrentSummary)],
    duplicates: &[String],
    errors: &[String],
) -> bool {
    !torrents.is_empty() || !duplicates.is_empty() || !errors.is_empty()
}

pub async fn grid_import(State(state): State<ServerState>, mut multipart: Multipart) -> Response {
    let mut torrents: Vec<(String, TorrentSummary)> = Vec::new();
    let mut config = GridImportSettings::default();
    let mut duplicates: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut seen_hashes = std::collections::HashSet::new();

    loop {
        match multipart.next_field().await {
            Ok(Some(field)) => match field.name() {
                Some("config") => match field.text().await {
                    Ok(text) => match serde_json::from_str::<GridImportSettings>(&text) {
                        Ok(c) => config = c,
                        Err(e) => {
                            return ApiError::response(
                                StatusCode::BAD_REQUEST,
                                format!("Invalid config JSON: {e}"),
                            );
                        }
                    },
                    Err(e) => {
                        return ApiError::response(
                            StatusCode::BAD_REQUEST,
                            format!("Failed to read config field: {e}"),
                        );
                    }
                },
                name if is_torrent_upload_field(name, field.file_name()) => {
                    let filename = rustatio_core::torrent::clean_text(
                        field.file_name().unwrap_or("unknown"),
                        rustatio_core::torrent::MAX_NAME_CHARS,
                    );
                    match field.bytes().await {
                        Ok(bytes) if bytes.len() > crate::api::guard::MAX_TORRENT_FILE_BYTES => {
                            errors.push(format!(
                                "{filename}: file too large ({} bytes)",
                                bytes.len()
                            ));
                        }
                        Ok(bytes) => match TorrentSummary::from_bytes(&bytes) {
                            Ok(summary) => {
                                if !seen_hashes.insert(summary.info_hash) {
                                    duplicates
                                        .push(format!("{filename}: duplicate in import batch"));
                                    continue;
                                }
                                if state
                                    .app
                                    .find_instance_by_info_hash(&summary.info_hash)
                                    .await
                                    .is_some()
                                {
                                    duplicates.push(format!("{filename}: already imported"));
                                    continue;
                                }
                                let id = state.app.next_instance_id();
                                torrents.push((id, summary));
                            }
                            Err(e) => {
                                errors.push(format!("{filename}: {e}"));
                            }
                        },
                        Err(e) => {
                            errors.push(format!("{filename}: failed to read: {e}"));
                        }
                    }
                }
                _ => {}
            },
            Ok(None) => break,
            Err(e) => {
                errors.push(format!("Multipart parse error: {e}"));
                break;
            }
        }
    }

    if !has_grid_import_items(&torrents, &duplicates, &errors) {
        return ApiError::response(StatusCode::BAD_REQUEST, "No torrent files provided");
    }

    let mut imported = Vec::new();

    for (id, summary) in &torrents {
        let preset = config.resolve_for_instance();
        let faker_config: FakerConfig = preset.into();

        let context =
            InstanceBuildContext::new(id, summary.to_info(), faker_config, InstanceSource::Manual);
        match state.app.import_instance(context, config.tags.clone()).await {
            Ok(()) => {
                imported.push(GridImportedInstance {
                    id: id.clone(),
                    name: summary.name.clone(),
                    info_hash: hex::encode(summary.info_hash),
                });

                state.app.emit_instance_event(InstanceEvent::Created {
                    id: id.clone(),
                    torrent_name: summary.name.clone(),
                    info_hash: hex::encode(summary.info_hash),
                    auto_started: config.auto_start,
                });
            }
            Err(e) => {
                if e.starts_with("Duplicate torrent skipped:") {
                    duplicates.push(format!("{}: {}", summary.name, e));
                } else {
                    errors.push(format!("{}: {}", summary.name, e));
                }
            }
        }
    }

    save_import(&state, imported.len()).await;

    if config.auto_start {
        start_imported(&state, &imported, config.stagger_start_secs);
    }

    ApiSuccess::response(GridImportResponse { imported, duplicates, errors })
}

/// Starts instances all at once. The announces are paced per tracker (see
/// `rustatio_core::tracker_gate`), so a tracker that does not answer only delays its own
/// torrents.
async fn start_all<'a>(
    state: &ServerState,
    ids: &'a [String],
) -> Vec<(&'a String, Result<(), String>)> {
    let starts = ids.iter().map(|id| async move { (id, state.app.start_instance(id).await) });
    futures::future::join_all(starts).await
}

/// Auto-start of an import: one torrent every `stagger_secs`, or all at once without a delay. In
/// the background: a page closed meanwhile, or a proxy that gives up on a long request, would
/// leave the last torrents stopped.
fn start_imported(
    state: &ServerState,
    imported: &[GridImportedInstance],
    stagger_secs: Option<u64>,
) {
    let state = state.clone();
    let ids: Vec<String> = imported.iter().map(|inst| inst.id.clone()).collect();
    let stagger = stagger_secs.filter(|secs| *secs > 0).map(std::time::Duration::from_secs);
    tokio::spawn(async move {
        let mut results = Vec::new();
        if let Some(stagger) = stagger {
            for (index, id) in ids.iter().enumerate() {
                if index > 0 {
                    tokio::time::sleep(stagger).await;
                }
                // Deleted while waiting for its turn
                if state.app.instance_exists(id).await {
                    results.push((id, state.app.start_instance(id).await));
                }
            }
        } else {
            results = start_all(&state, &ids).await;
        }
        for (id, result) in results {
            if let Err(e) = result {
                tracing::warn!("Failed to start imported instance {id}: {e}");
            }
        }
    });
}

/// Writes the state file once for the whole import (before the torrents start, which may take
/// long when they are staggered).
async fn save_import(state: &ServerState, imported: usize) {
    if imported == 0 {
        return;
    }
    if let Err(e) = state.app.save_state().await {
        tracing::warn!("Failed to save state after importing {} torrent(s): {}", imported, e);
    }
}

pub async fn grid_import_folder(
    State(state): State<ServerState>,
    Json(request): Json<GridImportFolderRequest>,
) -> Response {
    let roots = crate::api::guard::allowed_roots();
    let path = match crate::api::guard::resolve_allowed_dir(&request.path, &roots) {
        Ok(path) => path,
        Err(error) => return ApiError::response(StatusCode::FORBIDDEN, error),
    };
    let path = path.as_path();

    let mut torrents: Vec<(String, TorrentSummary)> = Vec::new();
    let mut duplicates: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut seen_hashes = std::collections::HashSet::new();

    let entries = match std::fs::read_dir(path) {
        Ok(e) => e,
        Err(e) => {
            return ApiError::response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to read directory: {e}"),
            );
        }
    };

    for entry in entries.flatten() {
        let file_path = entry.path();
        if file_path.extension().and_then(|e| e.to_str()) != Some("torrent") {
            continue;
        }

        let filename = file_path.file_name().unwrap_or_default().to_string_lossy().to_string();

        // Skip non-regular files (FIFO, device...) and oversized ones.
        match std::fs::metadata(&file_path) {
            Ok(meta) if meta.is_file() && meta.len() <= MAX_FOLDER_TORRENT_BYTES => {}
            Ok(meta) if meta.is_file() => {
                errors.push(format!("{filename}: file too large ({} bytes)", meta.len()));
                continue;
            }
            Ok(_) => {
                errors.push(format!("{filename}: not a regular file"));
                continue;
            }
            Err(e) => {
                errors.push(format!("{filename}: failed to read: {e}"));
                continue;
            }
        }

        match std::fs::read(&file_path) {
            Ok(bytes) => match TorrentSummary::from_bytes(&bytes) {
                Ok(summary) => {
                    // Skip if already imported (same info_hash)
                    if !seen_hashes.insert(summary.info_hash) {
                        duplicates.push(format!("{filename}: duplicate in import batch"));
                        continue;
                    }
                    if state.app.find_instance_by_info_hash(&summary.info_hash).await.is_some() {
                        duplicates.push(format!("{filename}: already imported"));
                        continue;
                    }
                    let id = state.app.next_instance_id();
                    torrents.push((id, summary));
                }
                Err(e) => {
                    errors.push(format!("{filename}: {e}"));
                }
            },
            Err(e) => {
                errors.push(format!("{filename}: failed to read: {e}"));
            }
        }
    }

    let config = request.config;
    let mut imported = Vec::new();

    for (id, summary) in &torrents {
        let preset = config.resolve_for_instance();
        let faker_config: FakerConfig = preset.into();

        let context =
            InstanceBuildContext::new(id, summary.to_info(), faker_config, InstanceSource::Manual);
        match state.app.import_instance(context, config.tags.clone()).await {
            Ok(()) => {
                imported.push(GridImportedInstance {
                    id: id.clone(),
                    name: summary.name.clone(),
                    info_hash: hex::encode(summary.info_hash),
                });

                state.app.emit_instance_event(InstanceEvent::Created {
                    id: id.clone(),
                    torrent_name: summary.name.clone(),
                    info_hash: hex::encode(summary.info_hash),
                    auto_started: config.auto_start,
                });
            }
            Err(e) => {
                if e.starts_with("Duplicate torrent skipped:") {
                    duplicates.push(format!("{}: {}", summary.name, e));
                } else {
                    errors.push(format!("{}: {}", summary.name, e));
                }
            }
        }
    }

    save_import(&state, imported.len()).await;

    if config.auto_start {
        start_imported(&state, &imported, config.stagger_start_secs);
    }

    ApiSuccess::response(GridImportResponse { imported, duplicates, errors })
}

pub async fn grid_start(
    State(state): State<ServerState>,
    Json(request): Json<GridIdsRequest>,
) -> Response {
    let ids = request.ids;
    tokio::spawn(async move {
        for (id, result) in start_all(&state, &ids).await {
            if let Err(e) = result {
                tracing::warn!("Background grid_start failed for {}: {}", id, e);
            }
        }
    });
    ApiSuccess::response(GridActionResponse { succeeded: Vec::new(), failed: Vec::new() })
}

pub async fn grid_stop(
    State(state): State<ServerState>,
    Json(request): Json<GridIdsRequest>,
) -> Response {
    let ids = request.ids;
    tokio::spawn(async move {
        // All at once (paced per tracker): one after the other, the last torrents kept running
        // until every previous tracker had answered or timed out
        let stops = ids.iter().map(|id| {
            let app = &state.app;
            async move {
                if let Err(e) = app.stop_instance(id).await {
                    tracing::warn!("Background grid_stop failed for {}: {}", id, e);
                }
            }
        });
        futures::future::join_all(stops).await;
    });
    ApiSuccess::response(GridActionResponse { succeeded: Vec::new(), failed: Vec::new() })
}

pub async fn grid_pause(
    State(state): State<ServerState>,
    Json(request): Json<GridIdsRequest>,
) -> Response {
    let (succeeded, failed) = grid_action_concurrent(&state, request.ids, GridAction::Pause).await;
    ApiSuccess::response(GridActionResponse { succeeded, failed })
}

pub async fn grid_resume(
    State(state): State<ServerState>,
    Json(request): Json<GridIdsRequest>,
) -> Response {
    let (succeeded, failed) = grid_action_concurrent(&state, request.ids, GridAction::Resume).await;
    ApiSuccess::response(GridActionResponse { succeeded, failed })
}

pub async fn grid_delete(
    State(state): State<ServerState>,
    Json(request): Json<GridDeleteRequest>,
) -> Response {
    let archive_dir = request.archive_dir.as_deref().map(str::trim).filter(|dir| !dir.is_empty());

    if let Some(dir) = archive_dir {
        if let Err(e) =
            guard::check_allowed_target_dir(std::path::Path::new(dir), &guard::allowed_roots())
        {
            return ApiError::response(StatusCode::FORBIDDEN, e);
        }
    }

    let mut ids_to_delete = Vec::with_capacity(request.ids.len());
    let mut archived = Vec::new();
    let mut archive_failed = Vec::new();

    for id in request.ids {
        // Archive first: an instance whose torrent file could not be archived is kept
        if let Some(dir) = archive_dir {
            if let Some((InstanceSource::WatchFolder, info_hash)) =
                state.app.get_instance_info_for_delete(&id).await
            {
                let result = state
                    .watch
                    .read()
                    .await
                    .archive_by_info_hash(&info_hash, std::path::Path::new(dir))
                    .await;
                match result {
                    Ok(Some(path)) => archived.push(path.display().to_string()),
                    Ok(None) => {}
                    Err(error) => {
                        archive_failed.push(GridActionError {
                            id,
                            error: format!("Failed to archive torrent file: {error}"),
                        });
                        continue;
                    }
                }
            }
        }
        ids_to_delete.push(id);
    }

    let (succeeded, failed) = state.app.delete_instances(&ids_to_delete, true).await;
    let mut failed: Vec<GridActionError> =
        failed.into_iter().map(|(id, error)| GridActionError { id, error }).collect();
    failed.extend(archive_failed);

    ApiSuccess::response(GridDeleteResponse { succeeded, failed, archived })
}

pub async fn grid_update_config(
    State(state): State<ServerState>,
    Json(request): Json<GridUpdateConfigRequest>,
) -> Response {
    let faker_config: FakerConfig = request.config.into();
    let faker_config = serde_json::json!(faker_config);

    let entries = request.ids.into_iter().map(|id| (id, faker_config.clone())).collect();
    let (succeeded, failed) = state.app.bulk_update_configs(entries).await;
    let failed = failed.into_iter().map(|(id, error)| GridActionError { id, error }).collect();

    ApiSuccess::response(GridActionResponse { succeeded, failed })
}

pub async fn grid_tag(
    State(state): State<ServerState>,
    Json(request): Json<GridTagRequest>,
) -> Response {
    match state.app.grid_update_tags(&request.ids, &request.add_tags, &request.remove_tags).await {
        Ok(count) => ApiSuccess::response(serde_json::json!({ "updated": count })),
        Err(e) => ApiError::response(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

pub async fn list_summaries(State(state): State<ServerState>) -> Response {
    let summaries: Vec<InstanceSummary> = state.app.list_instance_summaries().await;
    ApiSuccess::response(summaries)
}

#[derive(Deserialize)]
pub struct SetTagsRequest {
    pub tags: Vec<String>,
}

pub async fn set_instance_tags(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Json(request): Json<SetTagsRequest>,
) -> Response {
    if !crate::api::guard::is_valid_instance_id(&id) {
        return ApiError::response(StatusCode::BAD_REQUEST, "Invalid instance id");
    }
    match state.app.update_instance_tags(&id, request.tags).await {
        Ok(()) => ApiSuccess::response(serde_json::json!({ "id": id })),
        Err(e) => ApiError::response(StatusCode::NOT_FOUND, e),
    }
}

pub async fn grid_bulk_update_configs(
    State(state): State<ServerState>,
    Json(entries): Json<Vec<GridBulkUpdateConfigEntry>>,
) -> Response {
    let pairs: Vec<(String, serde_json::Value)> =
        entries.into_iter().map(|e| (e.id, e.config)).collect();
    let (succeeded, failed_pairs) = state.app.bulk_update_configs(pairs).await;

    let failed =
        failed_pairs.into_iter().map(|(id, error)| GridActionError { id, error }).collect();

    ApiSuccess::response(GridActionResponse { succeeded, failed })
}

#[derive(Deserialize)]
pub struct ReplaceTrackerRequest {
    pub ids: Vec<String>,
    pub find: String,
    pub replace: String,
    /// Also change the torrent files of the watch folder
    #[serde(default)]
    pub update_files: bool,
}

#[derive(Serialize)]
pub struct TrackerEditResponse {
    pub succeeded: Vec<String>,
    pub failed: Vec<GridActionError>,
    pub files: usize,
    pub file_errors: Vec<String>,
}

impl From<TrackerEdit> for TrackerEditResponse {
    fn from(edit: TrackerEdit) -> Self {
        let failed =
            edit.failed.into_iter().map(|(id, error)| GridActionError { id, error }).collect();
        Self { succeeded: edit.succeeded, failed, files: edit.files, file_errors: edit.file_errors }
    }
}

pub async fn grid_replace_tracker(
    State(state): State<ServerState>,
    Json(request): Json<ReplaceTrackerRequest>,
) -> Response {
    let result = state
        .app
        .edit_trackers(&request.ids, request.update_files, |torrent| {
            torrent.with_tracker_replaced(&request.find, &request.replace)
        })
        .await;
    ApiSuccess::response(TrackerEditResponse::from(result))
}

#[derive(Deserialize)]
pub struct SetTrackersRequest {
    pub trackers: Vec<String>,
    /// Also change the torrent file of the watch folder
    #[serde(default)]
    pub update_files: bool,
}

pub async fn set_instance_trackers(
    State(state): State<ServerState>,
    Path(id): Path<String>,
    Json(request): Json<SetTrackersRequest>,
) -> Response {
    let mut result = state
        .app
        .edit_trackers(std::slice::from_ref(&id), request.update_files, |torrent| {
            torrent.with_trackers(&request.trackers).map(Some)
        })
        .await;

    match result.failed.pop() {
        Some((_, error)) => ApiError::response(StatusCode::BAD_REQUEST, error),
        None => ApiSuccess::response(TrackerEditResponse::from(result)),
    }
}

enum GridAction {
    Pause,
    Resume,
}

async fn grid_action_concurrent(
    state: &ServerState,
    ids: Vec<String>,
    action: GridAction,
) -> (Vec<String>, Vec<GridActionError>) {
    let pause = matches!(action, GridAction::Pause);
    let mut set = JoinSet::new();

    for id in ids {
        let state = state.clone();
        set.spawn(async move {
            let result = if pause {
                state.app.pause_instance(&id).await
            } else {
                state.app.resume_instance(&id).await
            };
            (id, result)
        });
    }

    let mut succeeded = Vec::new();
    let mut failed = Vec::new();

    while let Some(join_result) = set.join_next().await {
        match join_result {
            Ok((id, Ok(()))) => succeeded.push(id),
            Ok((id, Err(e))) => failed.push(GridActionError { id, error: e }),
            Err(e) => {
                tracing::warn!("Grid action task panicked: {}", e);
            }
        }
    }

    (succeeded, failed)
}

pub fn router() -> Router<ServerState> {
    Router::new()
        .route("/grid/import", post(grid_import))
        // One whole configuration per torrent: over the 2 MB of axum with a few thousand of them
        .route("/grid/bulk-update-configs", post(grid_bulk_update_configs))
        .layer(DefaultBodyLimit::max(512 * 1024 * 1024))
        .route("/grid/import-folder", post(grid_import_folder))
        .route("/grid/start", post(grid_start))
        .route("/grid/stop", post(grid_stop))
        .route("/grid/pause", post(grid_pause))
        .route("/grid/resume", post(grid_resume))
        .route("/grid/delete", post(grid_delete))
        .route("/grid/update-config", post(grid_update_config))
        .route("/grid/tag", post(grid_tag))
        .route("/grid/replace-tracker", post(grid_replace_tracker))
        .route("/instances/{id}/trackers", put(set_instance_trackers))
        .route("/instances/summary", get(list_summaries))
        .route("/instances/{id}/tags", put(set_instance_tags))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{extract::State, http::StatusCode, Json};
    use rustatio_core::{FakerConfig, TorrentInfo, TorrentSummary};

    use super::{grid_delete, has_grid_import_items, is_torrent_upload_field, GridDeleteRequest};
    use crate::api::ServerState;
    use crate::services::{AppState, WatchConfig, WatchService};

    #[tokio::test]
    async fn grid_delete_archives_only_in_the_allowed_folders() {
        let temp = tempfile::tempdir().expect("tempdir");
        let app = AppState::new(&temp.path().to_string_lossy());
        let (config, _) = WatchConfig::from_env();
        let watch = Arc::new(tokio::sync::RwLock::new(WatchService::new(config, app.clone())));
        let torrent: TorrentInfo = serde_json::from_value(serde_json::json!({
            "info_hash": vec![7u8; 20], "announce": "https://tracker.test/announce",
            "name": "sample", "total_size": 1024, "piece_length": 256, "num_pieces": 4,
            "is_single_file": true, "file_count": 1, "files": [],
        }))
        .expect("torrent");
        app.create_instance("a", torrent, FakerConfig::default()).await.expect("instance");

        // Neither the data folder of this test nor one of the folders of the environment
        let dir = temp.path().join("elsewhere");
        let request = GridDeleteRequest {
            ids: vec!["a".to_string()],
            archive_dir: Some(dir.display().to_string()),
        };
        let state = ServerState { app: app.clone(), watch, daemon: None };
        let response = grid_delete(State(state), Json(request)).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(app.instance_exists("a").await && !dir.exists());
    }

    #[tokio::test]
    async fn thousands_of_configs_are_updated_in_one_request() {
        use tower::ServiceExt;

        let temp = tempfile::tempdir().expect("tempdir");
        let app = AppState::new(&temp.path().to_string_lossy());
        let (config, _) = WatchConfig::from_env();
        let watch = Arc::new(tokio::sync::RwLock::new(WatchService::new(config, app.clone())));
        let entries: Vec<_> = (0..5000)
            .map(|id| serde_json::json!({ "id": id.to_string(), "config": FakerConfig::default() }))
            .collect();
        let body = serde_json::to_vec(&entries).expect("json");
        assert!(body.len() > 2 * 1024 * 1024);
        let request = axum::http::Request::post("/grid/bulk-update-configs")
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body))
            .expect("request");
        let state = ServerState { app, watch, daemon: None };
        let response = super::router().with_state(state).oneshot(request).await.expect("answer");
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[test]
    fn torrent_upload_field_accepts_known_names() {
        assert!(is_torrent_upload_field(Some("file"), None));
        assert!(is_torrent_upload_field(Some("files"), None));
    }

    #[test]
    fn torrent_upload_field_accepts_named_file_parts() {
        assert!(is_torrent_upload_field(Some("upload"), Some("sample.torrent")));
        assert!(is_torrent_upload_field(None, Some("sample.torrent")));
    }

    #[test]
    fn torrent_upload_field_skips_config_and_empty_parts() {
        assert!(!is_torrent_upload_field(Some("config"), None));
        assert!(!is_torrent_upload_field(Some("unknown"), None));
        assert!(!is_torrent_upload_field(None, None));
    }

    #[test]
    fn grid_import_items_treat_duplicates_as_valid_result() {
        let torrents: Vec<(String, TorrentSummary)> = Vec::new();
        let duplicates = vec!["sample.torrent: already imported".to_string()];
        let errors: Vec<String> = Vec::new();

        assert!(has_grid_import_items(&torrents, &duplicates, &errors));
    }

    #[test]
    fn grid_import_items_require_torrents_duplicates_or_errors() {
        let torrents: Vec<(String, TorrentSummary)> = Vec::new();
        let duplicates: Vec<String> = Vec::new();
        let errors: Vec<String> = Vec::new();

        assert!(!has_grid_import_items(&torrents, &duplicates, &errors));
    }
}
