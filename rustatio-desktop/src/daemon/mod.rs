//! The admin daemon embedded in the desktop app.
//!
//! The daemon ([`rustatio_daemon`]) runs inside the app, as a task: no other process, no other
//! configuration. It reaches the app through the same REST API as in Docker, served on loopback
//! by a small in-process bridge ([`bridge`]) that only accepts the per-launch token.
//!
//! The daemon only starts with the app when the user turned "autostart" on (off by default), and
//! can be started and stopped from the Daemon view. Its options (autostart, settings changed
//! from the Daemon view) are kept in the state file with the other desktop options.

mod bridge;
mod support;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rustatio_daemon::backend::HttpBackend;
use rustatio_daemon::config::ConfigManager;
use rustatio_daemon::logger::{DaemonLog, Level};
use rustatio_daemon::service::DaemonService;
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, State};

use crate::persistence::DaemonSettings;
use crate::state::AppState;
use support::{
    daemon_paths, is_saveable_env_key, legacy_autostart, needs_default_rules, DaemonPaths,
};

pub struct DaemonState {
    token: String,
    /// The app is exiting: nothing may be started any more.
    stopping: std::sync::atomic::AtomicBool,
    bridge: Mutex<Option<bridge::BridgeHandle>>,
    /// Created the first time it is needed, then kept.
    service: tokio::sync::Mutex<Option<Arc<DaemonService>>>,
}

impl Default for DaemonState {
    fn default() -> Self {
        Self {
            token: support::hex(&rand::random::<[u8; 32]>()),
            stopping: std::sync::atomic::AtomicBool::new(false),
            bridge: Mutex::new(None),
            service: tokio::sync::Mutex::new(None),
        }
    }
}

impl DaemonState {
    fn is_stopping(&self) -> bool {
        self.stopping.load(std::sync::atomic::Ordering::Acquire)
    }
}

fn paths() -> DaemonPaths {
    daemon_paths(&crate::persistence::state_file_path())
}

/// Port of the bridge, which is started the first time and then kept.
async fn ensure_bridge(app: &AppHandle) -> Result<u16, String> {
    let daemon = app.state::<DaemonState>();
    let running = daemon.bridge.lock().ok().and_then(|guard| guard.as_ref().map(|b| b.port));
    if let Some(port) = running {
        return Ok(port);
    }

    let bridge = bridge::start(app.clone(), &daemon.token)
        .await
        .map_err(|e| format!("Cannot start the daemon bridge: {e}"))?;
    let port = bridge.port;
    if let Ok(mut guard) = daemon.bridge.lock() {
        *guard = Some(bridge);
    }
    Ok(port)
}

fn prepare_files(paths: &DaemonPaths) -> Result<(), String> {
    std::fs::create_dir_all(&paths.dir)
        .map_err(|e| format!("Cannot create {}: {e}", paths.dir.display()))?;

    let existing_rules = std::fs::read_to_string(&paths.rules).ok();
    if needs_default_rules(existing_rules.as_deref()) {
        std::fs::write(&paths.rules, rustatio_daemon::DEFAULT_RULES)
            .map_err(|e| format!("Cannot create {}: {e}", paths.rules.display()))?;
    }
    rustatio_daemon::ensure_default_watch_rules(&paths.watcher_rules)
        .map_err(|e| format!("Cannot create {}: {e}", paths.watcher_rules.display()))?;
    Ok(())
}

/// Settings saved from the Daemon view, which override the defaults of the daemon.
async fn saved_env(app: &AppHandle) -> BTreeMap<String, Value> {
    app.state::<AppState>()
        .daemon_settings
        .read()
        .await
        .as_ref()
        .map_or_default(|settings| settings.env.clone())
}

/// The daemon, created on first use.
async fn service(app: &AppHandle) -> Result<Arc<DaemonService>, String> {
    let daemon = app.state::<DaemonState>();
    let mut slot = daemon.service.lock().await;
    if let Some(service) = slot.as_ref() {
        return Ok(Arc::clone(service));
    }

    // The daemon reads the app defaults from the state file: make sure it holds a complete state
    // before anything reads it.
    if let Err(e) = app.state::<AppState>().save_state().await {
        log::warn!("Could not write the state file before starting the daemon: {e}");
    }

    let paths = paths();
    prepare_files(&paths)?;
    let bridge_port = ensure_bridge(app).await?;

    let config = Arc::new(ConfigManager::new(&paths.for_daemon(), &saved_env(app).await));
    let log = Arc::new(DaemonLog::new(Level::Info));
    let backend = Arc::new(HttpBackend::new(
        &format!("http://127.0.0.1:{bridge_port}"),
        Some(daemon.token.clone()),
        Arc::clone(&log),
    ));

    let service = DaemonService::new(backend, config, log);
    *slot = Some(Arc::clone(&service));
    Ok(service)
}

#[derive(Serialize)]
pub struct DaemonResponse {
    status: u16,
    body: String,
}

/// Runs a request of the Daemon view (`path` follows the API root, e.g. `/logs?lines=100`).
#[tauri::command]
pub async fn daemon_request(
    app: AppHandle,
    app_state: State<'_, AppState>,
    method: String,
    path: String,
    body: Option<String>,
) -> Result<DaemonResponse, String> {
    if !path.starts_with('/') || path.starts_with("//") {
        return Err(format!("Invalid daemon path '{path}'"));
    }
    let method = method.to_ascii_uppercase();
    if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
        return Err(format!("Unsupported method '{method}'"));
    }

    let service = service(&app).await?;
    let (route, query) = path.split_once('?').unwrap_or((path.as_str(), ""));
    let payload = body.as_deref().and_then(|text| serde_json::from_str::<Value>(text).ok());
    let (status, reply) = service.handle(&method, route, query, payload).await;

    if method == "POST" && (200..300).contains(&status) {
        remember_env(&app_state, route, body.as_deref()).await;
    }

    Ok(DaemonResponse { status, body: reply.to_string() })
}

/// The settings applied from the Daemon view only last until the app stops. They are saved in
/// the state file and given back to the daemon at every start; a reset forgets them.
async fn remember_env(state: &AppState, path: &str, sent: Option<&str>) {
    // `None`: back to the daemon defaults
    let applied = match path {
        "/env" => {
            let parsed =
                sent.and_then(|body| serde_json::from_str::<BTreeMap<String, Value>>(body).ok());
            let Some(values) = parsed else {
                return;
            };
            Some(values)
        }
        "/env/reset" => None,
        _ => return,
    };

    let mut guard = state.daemon_settings.write().await;
    let settings = guard.get_or_insert_with(DaemonSettings::default);
    match applied {
        Some(values) => {
            settings.env.extend(values.into_iter().filter(|(key, _)| is_saveable_env_key(key)));
        }
        None => settings.env.clear(),
    }
    drop(guard);

    if let Err(e) = state.save_state().await {
        log::warn!("Could not save the daemon settings: {e}");
    }
}

/// Autostart choice. An earlier version kept it in its own file: it moves into the state file.
async fn load_autostart(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();

    let legacy: PathBuf = paths().legacy_settings;
    if let Ok(content) = std::fs::read_to_string(&legacy) {
        let mut guard = state.daemon_settings.write().await;
        if guard.is_none() {
            *guard = Some(DaemonSettings {
                autostart: legacy_autostart(&content),
                ..DaemonSettings::default()
            });
        }
        drop(guard);

        if state.save_state().await.is_ok() {
            let _ = std::fs::remove_file(&legacy);
        }
    }

    let autostart =
        state.daemon_settings.read().await.as_ref().is_some_and(|settings| settings.autostart);
    autostart
}

/// Starts the daemon with the app when the user turned the autostart on. Never blocks the
/// startup of the app.
pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        if !load_autostart(&app).await {
            log::info!("Admin daemon autostart is off");
            return;
        }
        if let Err(e) = start(&app).await {
            log::error!("Admin daemon not started: {e}");
        }
    });
}

async fn start(app: &AppHandle) -> Result<(), String> {
    if app.state::<DaemonState>().is_stopping() {
        return Err("The app is closing".to_string());
    }
    service(app).await?.start().await;
    Ok(())
}

/// State of the daemon, for the Daemon view.
#[derive(Serialize)]
pub struct DaemonStatus {
    /// The daemon is part of every build.
    available: bool,
    /// The daemon should be running.
    wanted: bool,
    /// The daemon answers.
    ready: bool,
    autostart: bool,
}

#[tauri::command]
#[allow(clippy::unnecessary_wraps)]
pub async fn daemon_status(
    daemon: State<'_, DaemonState>,
    app_state: State<'_, AppState>,
) -> Result<DaemonStatus, String> {
    let autostart =
        app_state.daemon_settings.read().await.as_ref().is_some_and(|settings| settings.autostart);
    let service = daemon.service.lock().await.clone();
    let running = match service {
        Some(service) => service.is_running().await,
        None => false,
    };

    Ok(DaemonStatus { available: true, wanted: running, ready: running, autostart })
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
pub async fn daemon_start(app: AppHandle) -> Result<(), String> {
    start(&app).await
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
pub async fn daemon_stop(app: AppHandle) -> Result<(), String> {
    service(&app).await?.stop().await;
    Ok(())
}

/// Chooses whether the daemon starts with the app (saved in the state file).
#[tauri::command]
pub async fn daemon_set_autostart(
    app_state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    app_state.daemon_settings.write().await.get_or_insert_with(DaemonSettings::default).autostart =
        enabled;
    app_state.save_state().await
}

/// Stops the daemon and the bridge. Called when the app exits.
pub fn shutdown(app: &AppHandle) {
    let daemon = app.state::<DaemonState>();
    daemon.stopping.store(true, std::sync::atomic::Ordering::Release);

    let service = tauri::async_runtime::block_on(async { daemon.service.lock().await.clone() });
    if let Some(service) = service {
        tauri::async_runtime::block_on(service.stop());
    }

    let bridge = daemon.bridge.lock().ok().and_then(|mut guard| guard.take());
    if let Some(mut bridge) = bridge {
        bridge.shutdown();
    }
}
