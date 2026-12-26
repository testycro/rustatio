// The OpenApi derive macro generates code that triggers this lint
#![allow(clippy::needless_for_each)]

mod api;
mod services;
mod util;

use axum::{http::HeaderValue, middleware, routing::get, Router};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::signal;
use tokio::sync::{oneshot, RwLock};
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use tower_http::trace::{MakeSpan, TraceLayer};
use tracing_subscriber::layer::SubscriberExt;

use rustatio_daemon::{
    backend::HttpBackend,
    config::{ConfigManager, DaemonPaths},
    logger::{DaemonLog, Level},
    service::DaemonService,
};

use crate::api::ServerState;
use crate::services::{
    AppState, Scheduler, ServerPeerLookup, VpnPortSync, VpnPortSyncConfig, WatchConfig,
    WatchDisabledReason, WatchService,
};
use crate::util::BroadcastLayer;
use rustatio_core::PeerListenerService;

/// Logs only the request path, never the query string, so credentials passed in the
/// query (`?ticket=` on SSE endpoints) are not written to access logs.
#[derive(Clone, Copy)]
struct PathOnlyMakeSpan;

impl<B> MakeSpan<B> for PathOnlyMakeSpan {
    fn make_span(&mut self, request: &axum::http::Request<B>) -> tracing::Span {
        tracing::debug_span!(
            "request",
            method = %request.method(),
            path = %request.uri().path(),
            version = ?request.version(),
        )
    }
}

/// Cross-origin access to the API.
///
/// The web UI is served by this server (same origin) and needs no CORS header. Allowing any
/// origin let every web page the user visits drive the API and read its answers (instances,
/// file browser, daemon...) whenever `AUTH_TOKEN` is not set. `CORS_ALLOWED_ORIGINS`
/// (comma-separated list of origins, or `*`) opens it on purpose.
fn cors_layer() -> CorsLayer {
    let configured = std::env::var("CORS_ALLOWED_ORIGINS").unwrap_or_default();
    let origins: Vec<&str> =
        configured.split(',').map(str::trim).filter(|origin| !origin.is_empty()).collect();

    let allow_origin = if origins.contains(&"*") {
        AllowOrigin::any()
    } else {
        AllowOrigin::list(origins.iter().filter_map(|origin| HeaderValue::from_str(origin).ok()))
    };

    CorsLayer::new().allow_origin(allow_origin).allow_methods(Any).allow_headers(Any)
}

/// Time left to the requests in progress once the server is stopping.
const CLOSE_CONNECTIONS_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

#[tokio::main]
async fn main() {
    tracing_log::LogTracer::init().expect("Failed to set logger");

    let data_dir = std::env::var("DATA_DIR").unwrap_or_else(|_| "/data".to_string());
    let state = AppState::new(&data_dir);

    let default_filter = "rustatio_server=info,rustatio_core=trace,log=trace,tower_http=info,hyper=info,reqwest=info";
    let subscriber = tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| default_filter.into()),
        )
        .with(BroadcastLayer::new(state.log_sender.clone()))
        .with(tracing_subscriber::fmt::layer());

    tracing::subscriber::set_global_default(subscriber).expect("Failed to set subscriber");

    match state.load_saved_state().await {
        Ok(count) => {
            if count > 0 {
                tracing::info!("Restored {} instance(s) from saved state", count);
            }
        }
        Err(e) => {
            tracing::error!("Failed to load saved state: {}", e);
        }
    }

    let mut scheduler = Scheduler::new();
    scheduler.start(state.clone(), Arc::clone(&state.instances));
    let scheduler = Arc::new(tokio::sync::Mutex::new(scheduler));

    let mut peer_listener = PeerListenerService::new();
    peer_listener.start(Arc::new(ServerPeerLookup { instances: Arc::clone(&state.instances) }));
    let peer_listener = Arc::new(tokio::sync::Mutex::new(peer_listener));
    let peer_listener_status = {
        let guard = peer_listener.lock().await;
        guard.subscribe()
    };
    let state_for_listener = state.clone();
    tokio::spawn(async move {
        let mut rx = peer_listener_status;
        loop {
            if rx.changed().await.is_err() {
                break;
            }
            let status = rx.borrow().clone();
            state_for_listener.set_peer_listener_status(status).await;
        }
    });
    state.attach_peer_listener(Arc::clone(&peer_listener)).await;

    let mut vpn_port_sync = VpnPortSync::new();
    let vpn_port_sync_config = VpnPortSyncConfig::from_env();
    vpn_port_sync.start(state.clone(), vpn_port_sync_config);
    let vpn_port_sync = Arc::new(tokio::sync::Mutex::new(vpn_port_sync));

    let (mut watch_config, disabled_reason) = WatchConfig::from_env();

    if let Some(settings) = state.get_watch_settings_optional().await {
        watch_config.max_depth = settings.max_depth;
        watch_config.auto_start = settings.auto_start;
    }

    if let Some(reason) = &disabled_reason {
        match reason {
            WatchDisabledReason::ExplicitlyDisabled => {
                tracing::info!("Watch folder service disabled via WATCH_ENABLED=false");
            }
            WatchDisabledReason::DirectoryNotFound => {
                tracing::info!(
                    "Watch folder service disabled: directory '{}' not found. \
                    To enable, mount a volume to {} or set WATCH_ENABLED=true to auto-create it.",
                    watch_config.watch_dir.display(),
                    watch_config.watch_dir.display()
                );
            }
        }
    }

    let mut watch_service = WatchService::new(watch_config.clone(), state.clone());
    if let Err(e) = watch_service.start().await {
        tracing::error!("Failed to start watch folder service: {}", e);
    }
    let watch_service = Arc::new(RwLock::new(watch_service));
    state.attach_watch(Arc::clone(&watch_service));

    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);

    let daemon = build_daemon(&data_dir, port);
    let server_state = ServerState {
        app: state.clone(),
        watch: Arc::clone(&watch_service),
        daemon: daemon.clone(),
    };
    let cors = cors_layer();

    let app = Router::new()
        .route("/health", get(|| async { "OK" }))
        .merge(api::docs_router())
        .nest("/api", api::public_router())
        .nest("/api", api::router().layer(middleware::from_fn(api::middleware::auth_middleware)))
        .fallback(util::static_handler)
        .layer(cors)
        .layer(middleware::from_fn(api::middleware::security_headers))
        .layer(TraceLayer::new_for_http().make_span_with(PathOnlyMakeSpan))
        .with_state(server_state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    tracing::info!("Rustatio++ server starting on http://{}", addr);
    tracing::info!("Web UI available at http://localhost:{}", port);
    tracing::info!("API documentation at http://localhost:{}/docs", port);
    tracing::info!("Data directory: {}", data_dir);

    if api::middleware::is_auth_enabled() {
        tracing::info!("Authentication enabled (AUTH_TOKEN is set)");
    } else {
        tracing::warn!("Authentication disabled - API is open to all. Set AUTH_TOKEN to enable.");
    }

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let (closing_tx, closing_rx) = oneshot::channel::<()>();
    let state_for_shutdown = state.clone();
    let watch_for_shutdown = Arc::clone(&watch_service);
    let scheduler_for_shutdown = Arc::clone(&scheduler);
    let vpn_port_sync_for_shutdown = Arc::clone(&vpn_port_sync);
    let peer_listener_for_shutdown = Arc::clone(&peer_listener);
    let daemon_for_shutdown = daemon.clone();

    tokio::spawn(async move {
        shutdown_signal().await;

        // Everything below waits for the trackers for some seconds: save first, in case the
        // server is killed before the final save (`docker stop` waits 10 s)
        if let Err(e) = state_for_shutdown.save_state().await {
            tracing::warn!("Failed to save state before stopping: {}", e);
        }

        if let Some(daemon) = daemon_for_shutdown {
            tracing::info!("Stopping admin daemon...");
            daemon.stop().await;
        }

        tracing::info!("Stopping scheduler...");
        scheduler_for_shutdown.lock().await.shutdown().await;

        tracing::info!("Stopping VPN port sync...");
        vpn_port_sync_for_shutdown.lock().await.shutdown().await;

        tracing::info!("Stopping peer listener...");
        peer_listener_for_shutdown.lock().await.shutdown().await;

        tracing::info!("Stopping watch folder service...");
        watch_for_shutdown.write().await.stop().await;

        tracing::info!("Stopping running instances...");
        let states_before_shutdown = state_for_shutdown.shutdown_all().await;

        tracing::info!("Saving state before shutdown...");
        if let Err(e) = state_for_shutdown.save_final_state(&states_before_shutdown).await {
            tracing::error!("Failed to save state on shutdown: {}", e);
        } else {
            tracing::info!("State saved successfully");
        }

        let _ = shutdown_tx.send(());
    });

    let listener = tokio::net::TcpListener::bind(addr).await.expect("failed to bind TCP listener");

    // The daemon talks to this server: start it once the port is open
    if let Some(daemon) = &daemon {
        daemon.start().await;
    }
    // The client address is needed to limit failed authentication attempts
    let server = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = shutdown_rx.await;
            let _ = closing_tx.send(());
        });

    // The event stream of an open page never ends by itself: once the state is saved, the
    // requests in progress get a moment to finish, then the connections are closed
    tokio::select! {
        result = async { server.await } => result.expect("server error"),
        () = async {
            // An error means the server ended without being asked to: nothing to wait for here
            if closing_rx.await.is_err() {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(CLOSE_CONNECTIONS_AFTER).await;
        } => tracing::info!("Closing the connections still open"),
    }

    tracing::info!("Server shutdown complete");
}

/// Admin daemon (rules + log watcher), only with `DAEMON_ENABLED=true`: its default rules can
/// stop, start and delete instances, so it must be a choice. It reaches this server
/// through its own REST API on the loopback interface, with `AUTH_TOKEN` when one is set.
fn build_daemon(data_dir: &str, port: u16) -> Option<Arc<DaemonService>> {
    let enabled = std::env::var("DAEMON_ENABLED").is_ok_and(|v| {
        matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
    });
    if !enabled {
        tracing::info!("Admin daemon disabled (set DAEMON_ENABLED=true to turn it on)");
        return None;
    }

    let paths = DaemonPaths::in_data_dir(std::path::Path::new(data_dir));
    if let Err(e) = rustatio_daemon::ensure_default_rules(&paths.rules) {
        tracing::warn!("Could not create the default rules file: {}", e);
    }
    if let Err(e) = rustatio_daemon::ensure_default_watch_rules(&paths.watcher_rules) {
        tracing::warn!("Could not create the default watcher rules file: {}", e);
    }

    let config = Arc::new(ConfigManager::new(&paths, &ConfigManager::env_overrides()));
    let log = Arc::new(DaemonLog::new(Level::Info));
    let backend = Arc::new(HttpBackend::new(
        &format!("http://127.0.0.1:{port}"),
        api::middleware::get_auth_token().map(str::to_string),
        Arc::clone(&log),
    ));
    Some(DaemonService::new(backend, config, log))
}

async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c().await.expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }

    tracing::info!("Shutdown signal received, stopping server...");
}
