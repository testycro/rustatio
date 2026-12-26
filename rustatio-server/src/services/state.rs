use super::events::{EventBroadcaster, InstanceEvent, LogEvent};
use super::instance::{FakerInstance, InstanceInfo};
use super::lifecycle::InstanceLifecycle;
use super::persistence::{
    now_timestamp, CustomPreset, DefaultPreset, InstanceSource, PersistedInstance,
    PersistedRuntime, PersistedState, Persistence, WatchSettings,
};
use crate::api::guard;
use rustatio_core::{
    primary_tracker_host, FakerConfig, FakerState, FakerStats, InstanceSummary,
    PeerListenerService, PeerListenerStatus, PeerSharing, PostStopAction, ProxySettings,
    RatioFaker, RatioFakerHandle, TorrentInfo, TorrentSummary,
};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, Mutex, RwLock};

/// Longest wait for the stop announces at shutdown (`docker stop` kills after 10 s by default).
const SHUTDOWN_STOP_TIMEOUT: Duration = Duration::from_secs(7);

type PeerListenerHandle = Arc<Mutex<PeerListenerService>>;

#[derive(Clone)]
pub struct AppState {
    pub instances: Arc<RwLock<HashMap<String, FakerInstance>>>,
    pub log_sender: broadcast::Sender<LogEvent>,
    pub instance_sender: broadcast::Sender<InstanceEvent>,
    persistence: Arc<Persistence>,
    default_config: Arc<RwLock<Option<FakerConfig>>>,
    default_preset: Arc<RwLock<Option<DefaultPreset>>>,
    watch_settings: Arc<RwLock<Option<WatchSettings>>>,
    custom_presets: Arc<RwLock<Vec<CustomPreset>>>,
    http_client: Arc<RwLock<reqwest::Client>>,
    proxy_settings: Arc<RwLock<Option<ProxySettings>>>,
    peer_sharing: Arc<RwLock<PeerSharing>>,
    forwarded_port: Arc<AtomicU16>,
    server_vpn_port_sync: bool,
    peer_listener: Arc<RwLock<Option<PeerListenerHandle>>>,
    peer_listener_status: Arc<RwLock<PeerListenerStatus>>,
    /// Set by the final save of the shutdown: a task still finishing afterwards must not
    /// overwrite it with the states the shutdown produced (everything stopped).
    final_state_saved: Arc<AtomicBool>,
    /// Held from the snapshot to the end of the write: an older snapshot never replaces a
    /// newer one.
    save_lock: Arc<tokio::sync::Mutex<()>>,
    /// A save asked by [`AppState::save_soon`] is waiting for its delay.
    save_scheduled: Arc<AtomicBool>,
    /// The watch folder, told when a finished instance is deleted.
    watch: Arc<std::sync::OnceLock<Arc<RwLock<super::watch::WatchService>>>>,
}

/// How long [`AppState::save_soon`] waits for other changes to write them together.
const SAVE_DELAY: Duration = Duration::from_secs(1);

pub struct InstanceBuildContext {
    id: String,
    torrent: Arc<TorrentInfo>,
    summary: Arc<TorrentSummary>,
    config: FakerConfig,
    source: InstanceSource,
}

impl InstanceBuildContext {
    pub fn new(
        id: &str,
        torrent: TorrentInfo,
        config: FakerConfig,
        source: InstanceSource,
    ) -> Self {
        let summary = Arc::new(torrent.summary());
        Self { id: id.to_string(), torrent: Arc::new(torrent), summary, config, source }
    }
}

/// What [`AppState::edit_trackers`] did.
#[derive(Default)]
pub struct TrackerEdit {
    pub succeeded: Vec<String>,
    pub failed: Vec<(String, String)>,
    /// Torrent files that have the new trackers
    pub files: usize,
    pub file_errors: Vec<String>,
}

struct ExistingInstanceState {
    cumulative_uploaded: u64,
    cumulative_downloaded: u64,
    elapsed_secs: u64,
    created_at: u64,
    source: InstanceSource,
    tags: Vec<String>,
    completion_percent: Option<f64>,
}

fn build_summary(id: &str, instance: &FakerInstance, stats: &FakerStats) -> InstanceSummary {
    let source = match instance.source {
        InstanceSource::Manual => "manual",
        InstanceSource::WatchFolder => "watch_folder",
    };

    let state = match stats.state {
        FakerState::Paused => "paused",
        _ if stats.is_idling => "idle",
        FakerState::Idle => "idle",
        FakerState::Starting => "starting",
        FakerState::Running => "running",
        FakerState::Stopping => "stopping",
        FakerState::Stopped => "stopped",
    };

    InstanceSummary {
        id: id.to_string(),
        name: instance.summary.name.clone(),
        info_hash: hex::encode(instance.torrent_info_hash),
        primary_tracker_host: primary_tracker_host(&instance.summary.announce),
        state: state.to_string(),
        is_tracker_invalid: stats.tracker_error.is_some(),
        tracker_error: stats.tracker_error.clone(),
        tracker_retry_attempt: stats.tracker_retry_attempt,
        tracker_retry_at_ms: stats.tracker_retry_at_ms,
        tags: instance.tags.clone(),
        total_size: instance.summary.total_size,
        uploaded: stats.uploaded,
        downloaded: stats.downloaded,
        ratio: stats.ratio,
        current_upload_rate: stats.current_upload_rate,
        current_download_rate: stats.current_download_rate,
        seeders: stats.seeders,
        leechers: stats.leechers,
        left: stats.left,
        torrent_completion: stats.torrent_completion,
        overall_progress: stats.overall_progress(&instance.config),
        source: source.to_string(),
        created_at: instance.created_at,
        is_idling: stats.is_idling,
        idling_reason: stats.idling_reason.clone(),
        stop_condition_met: stats.stop_condition_met,
        post_stop_action: stats.post_stop_action,
        effective_stop_at_ratio: stats.effective_stop_at_ratio,
    }
}

impl AppState {
    pub fn new(data_dir: &str) -> Self {
        let (log_sender, _) = broadcast::channel(256);
        let (instance_sender, _) = broadcast::channel(1024);
        Self {
            instances: Arc::new(RwLock::new(HashMap::new())),
            log_sender,
            instance_sender,
            persistence: Arc::new(Persistence::new(data_dir)),
            default_config: Arc::new(RwLock::new(None)),
            default_preset: Arc::new(RwLock::new(None)),
            watch_settings: Arc::new(RwLock::new(None)),
            custom_presets: Arc::new(RwLock::new(Vec::new())),
            http_client: Arc::new(RwLock::new(
                rustatio_core::proxy::build_client(None).unwrap_or_default(),
            )),
            proxy_settings: Arc::new(RwLock::new(None)),
            peer_sharing: Arc::default(),
            forwarded_port: Arc::new(AtomicU16::new(0)),
            server_vpn_port_sync: std::env::var("VPN_PORT_SYNC").is_ok_and(|v| {
                matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
            }),
            peer_listener: Arc::new(RwLock::new(None)),
            peer_listener_status: Arc::new(RwLock::new(PeerListenerStatus::default())),
            final_state_saved: Arc::new(AtomicBool::new(false)),
            save_lock: Arc::default(),
            save_scheduled: Arc::default(),
            watch: Arc::default(),
        }
    }

    pub fn current_forwarded_port(&self) -> Option<u16> {
        match self.forwarded_port.load(Ordering::Relaxed) {
            0 => None,
            port => Some(port),
        }
    }

    pub fn set_current_forwarded_port(&self, port: Option<u16>) {
        self.forwarded_port.store(port.unwrap_or(0), Ordering::Relaxed);
    }

    pub const fn vpn_port_sync_enabled(&self) -> bool {
        self.server_vpn_port_sync
    }

    /// Shared HTTP client used for tracker traffic (proxy-aware).
    pub async fn http_client(&self) -> reqwest::Client {
        self.http_client.read().await.clone()
    }

    /// Current proxy settings (defaults to disabled when unset).
    pub async fn proxy_settings(&self) -> ProxySettings {
        self.proxy_settings.read().await.clone().unwrap_or_default()
    }

    /// Validate, persist and apply new proxy settings to the shared client and
    /// all running instances.
    pub async fn set_proxy_settings(&self, settings: ProxySettings) -> Result<(), String> {
        settings.validate()?;

        let proxy = settings.is_configured().then_some(&settings);
        let client = rustatio_core::proxy::build_client(proxy)?;

        // Persist first: if saving fails nothing is applied and the previous
        // settings stay active.
        let previous = self.proxy_settings.write().await.replace(settings);
        if let Err(err) = self.save_state().await {
            *self.proxy_settings.write().await = previous;
            return Err(err);
        }

        rustatio_core::proxy::set_in_use(&self.proxy_settings().await);
        *self.http_client.write().await = client.clone();
        self.apply_http_client(client).await;

        Ok(())
    }

    pub async fn peer_sharing(&self) -> PeerSharing {
        *self.peer_sharing.read().await
    }

    /// Save the peer sharing options (PEX, DHT) and apply them at once.
    pub async fn set_peer_sharing(&self, sharing: PeerSharing) -> Result<(), String> {
        let sharing = sharing.normalized();
        let previous = std::mem::replace(&mut *self.peer_sharing.write().await, sharing);
        if let Err(err) = self.save_state().await {
            *self.peer_sharing.write().await = previous;
            return Err(err);
        }
        let listener = self.peer_listener.read().await.clone();
        if let Some(listener) = listener {
            listener.lock().await.set_sharing(sharing);
        }
        Ok(())
    }

    async fn apply_http_client(&self, client: reqwest::Client) {
        let fakers: Vec<Arc<RatioFakerHandle>> = {
            let instances = self.instances.read().await;
            instances.values().map(|instance| Arc::clone(&instance.faker)).collect()
        };

        for faker in fakers {
            if let Err(err) = faker.set_http_client(Some(client.clone())).await {
                tracing::warn!("Failed to apply proxy settings to an instance: {err}");
            }
        }
    }

    pub async fn peer_listener_status(&self) -> PeerListenerStatus {
        self.peer_listener_status.read().await.clone()
    }

    pub async fn set_peer_listener_status(&self, status: PeerListenerStatus) {
        *self.peer_listener_status.write().await = status;
    }

    pub fn attach_watch(&self, watch: Arc<RwLock<super::watch::WatchService>>) {
        let _ = self.watch.set(watch);
    }

    /// After an update: deletes the instance that has just reached its limit, when that is what
    /// must be done then, and its torrent file of the watch folder (moved to the archive folder
    /// when the instance asks for it). Returns whether it was deleted.
    pub async fn delete_if_over(&self, id: &str, faker: &RatioFakerHandle) -> bool {
        let over = faker.with_stats(|stats| {
            stats.state == FakerState::Stopped
                && stats.stop_condition_met
                && stats.post_stop_action == PostStopAction::DeleteInstance
        });
        if !over {
            return false;
        }
        let found = self.instances.read().await.get(id).map(|instance| {
            let config = &instance.config;
            let archive =
                config.archive_on_delete.then(|| config.archive_dir.clone().unwrap_or_default());
            (instance.summary.name.clone(), instance.summary.info_hash, archive)
        });
        let Some((name, info_hash, archive)) = found else {
            return false;
        };

        // Archive first: when it fails the instance and its file are kept, so nothing is lost
        if let Some(dir) = &archive {
            if let Err(e) = self.archive_finished(&info_hash, dir.trim()).await {
                tracing::warn!(
                    "Limit reached by '{name}', but its torrent file could not be archived \
                     (instance and file kept): {e}"
                );
                return false;
            }
        }
        if let Err(e) = self.delete_instance(id, true).await {
            tracing::warn!("Failed to delete finished instance '{name}': {e}");
            return false;
        }
        tracing::info!("Limit reached: instance '{name}' deleted");
        if let Some(watch) = self.watch.get() {
            // Nothing is left here once archived
            let removed = watch.read().await.remove_files_by_info_hash(&info_hash, None).await;
            if let Err(e) = removed {
                tracing::warn!("Torrent file of '{name}' still in the watch folder: {e}");
            }
        }
        true
    }

    async fn archive_finished(&self, info_hash: &[u8; 20], dir: &str) -> Result<(), String> {
        let Some(watch) = self.watch.get() else {
            return Ok(());
        };
        let watch = watch.read().await;
        if !watch.has_file(info_hash).await {
            return Ok(());
        }
        if dir.is_empty() {
            return Err("no archive folder is chosen".to_string());
        }
        let dir = Path::new(dir);
        guard::check_allowed_target_dir(dir, &guard::allowed_roots())?;
        watch.remove_files_by_info_hash(info_hash, Some(dir)).await.map(|_| ())
    }

    pub async fn attach_peer_listener(&self, listener: PeerListenerHandle) {
        listener.lock().await.set_sharing(self.peer_sharing().await);
        *self.peer_listener.write().await = Some(listener);
        self.refresh_peer_listener_port().await;
    }

    async fn desired_peer_port_from_instances(&self) -> Result<Option<u16>, String> {
        let instances = self.instances.read().await;
        let mut manual_ports = BTreeSet::new();
        let mut has_synced_active = false;

        for instance in instances.values() {
            let state = instance.faker.state();
            if matches!(state, FakerState::Starting | FakerState::Running | FakerState::Paused) {
                if instance.config.vpn_port_sync {
                    has_synced_active = true;
                } else {
                    manual_ports.insert(instance.config.port);
                }
            }
        }

        if has_synced_active {
            if let Some(port) = self.current_forwarded_port() {
                if manual_ports.is_empty() {
                    return Ok(Some(port));
                }

                return Err(format!(
                    "multiple active peer ports configured: {}, {}",
                    port,
                    manual_ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ")
                ));
            }
        }

        match manual_ports.len() {
            0 => Ok(None),
            1 => Ok(manual_ports.iter().next().copied()),
            _ => Err(format!(
                "multiple active peer ports configured: {}",
                manual_ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ")
            )),
        }
    }

    pub async fn refresh_peer_listener_port(&self) {
        let listener = self.peer_listener.read().await.clone();
        let Some(listener) = listener else {
            return;
        };

        match self.desired_peer_port_from_instances().await {
            Ok(port) => {
                listener.lock().await.set_desired_port(port);
            }
            Err(err) => {
                tracing::warn!("Peer listener disabled: {err}");
                listener.lock().await.set_desired_port(None);
                let current = self.peer_listener_status().await;
                self.set_peer_listener_status(PeerListenerStatus {
                    enabled: true,
                    desired_port: None,
                    bound_port: None,
                    active_torrents: current.active_torrents,
                    last_error: Some(err),
                })
                .await;
            }
        }
    }

    fn apply_forwarded_port_to_config(&self, config: &mut FakerConfig) {
        if config.vpn_port_sync {
            if let Some(port) = self.current_forwarded_port() {
                config.port = port;
            }
        }
    }

    const fn apply_cumulative_totals(config: &mut FakerConfig, uploaded: u64, downloaded: u64) {
        config.initial_uploaded = uploaded;
        config.initial_downloaded = downloaded;
    }

    pub async fn get_default_config(&self) -> Option<FakerConfig> {
        self.default_config.read().await.clone()
    }

    pub async fn get_default_preset(&self) -> Option<DefaultPreset> {
        self.default_preset.read().await.clone()
    }

    pub async fn get_effective_default_config(&self) -> FakerConfig {
        // A default preset is resolved now, not when it was chosen: the client it falls back
        // on (the default client), its versions and its port may have changed since.
        let preset = self.default_preset.read().await.clone();
        let mut config = match preset {
            Some(preset) => FakerConfig::from(preset.settings),
            None => self.get_default_config().await.unwrap_or_else(|| {
                FakerConfig { vpn_port_sync: self.server_vpn_port_sync, ..FakerConfig::default() }
                    .with_default_client()
            }),
        };
        self.apply_forwarded_port_to_config(&mut config);
        config
    }

    pub async fn set_default_config(&self, config: Option<FakerConfig>) -> Result<(), String> {
        *self.default_config.write().await = config.clone();
        *self.default_preset.write().await = None;
        self.save_state().await
    }

    pub async fn set_default_preset(&self, preset: Option<DefaultPreset>) -> Result<(), String> {
        *self.default_preset.write().await = preset.clone();
        *self.default_config.write().await = preset.clone().map(|value| value.settings.into());
        self.save_state().await
    }

    pub async fn get_watch_settings_optional(&self) -> Option<WatchSettings> {
        self.watch_settings.read().await.clone()
    }

    pub async fn list_custom_presets(&self) -> Vec<CustomPreset> {
        self.custom_presets.read().await.clone()
    }

    pub async fn upsert_custom_preset(&self, preset: CustomPreset) -> Result<(), String> {
        let id = preset.id.clone();
        let name = preset.name.clone();
        let settings = preset.settings.clone();

        let mut presets = self.custom_presets.write().await;

        if let Some(existing) = presets.iter_mut().find(|item| item.id == preset.id) {
            *existing = preset;
        } else {
            presets.push(preset);
        }

        drop(presets);

        // The default preset is a copy of the custom preset it was made from. Keep it in sync, so
        // that the torrents added from now on (watch folder, manual) use the edited settings.
        let synced_config = {
            let mut default_preset = self.default_preset.write().await;
            default_preset.as_mut().filter(|default| default.id == id).map(|default| {
                default.name = name;
                default.settings = settings;
                FakerConfig::from(default.settings.clone())
            })
        };
        if let Some(config) = synced_config {
            *self.default_config.write().await = Some(config);
        }

        self.save_state().await
    }

    pub async fn delete_custom_preset(&self, id: &str) -> Result<(), String> {
        let mut presets = self.custom_presets.write().await;
        let original_len = presets.len();
        presets.retain(|preset| preset.id != id);
        let changed = presets.len() != original_len;
        drop(presets);

        if changed {
            self.save_state().await?;
        }

        Ok(())
    }

    pub async fn set_watch_settings(&self, settings: WatchSettings) -> Result<(), String> {
        *self.watch_settings.write().await = Some(settings.clone());
        self.save_state().await
    }

    pub async fn load_saved_state(&self) -> Result<usize, String> {
        let saved = self.persistence.load().await;

        if let Some(config) = saved.default_config.clone() {
            *self.default_config.write().await = Some(config);
            tracing::info!("Restored default config from saved state");
        }

        if let Some(preset) = saved.default_preset.clone() {
            *self.default_preset.write().await = Some(preset);
        }

        // Client definitions live in the state file next to default_config. When
        // absent (first start / older state.json), the built-in ones are used and
        // get written out on the next save so they can be edited (add/remove clients).
        if let Some(definitions) = saved.clients.clone() {
            let accepted = rustatio_core::set_client_definitions(definitions);
            tracing::info!("Restored {accepted} client definition(s) from saved state");
        }

        if let Some(settings) = saved.watch_settings.clone() {
            *self.watch_settings.write().await = Some(settings);
            tracing::info!("Restored watch settings from saved state");
        }

        *self.peer_sharing.write().await = saved.peer_sharing;

        if let Some(settings) = saved.proxy_settings.clone() {
            let proxy = settings.is_configured().then_some(&settings);
            match rustatio_core::proxy::build_client(proxy) {
                Ok(client) => {
                    rustatio_core::proxy::set_in_use(&settings);
                    *self.http_client.write().await = client;
                    *self.proxy_settings.write().await = Some(settings);
                    tracing::info!("Restored proxy settings from saved state");
                }
                Err(err) => {
                    tracing::warn!("Ignoring invalid saved proxy settings: {err}");
                }
            }
        }

        if !saved.custom_presets.is_empty() {
            *self.custom_presets.write().await = saved.custom_presets.clone();
            tracing::info!(
                "Restored {} custom preset(s) from saved state",
                saved.custom_presets.len()
            );
        }

        let mut restored_count = 0;
        let mut auto_start_ids = Vec::new();

        // First pass: insert all instances so they appear immediately in the UI
        for (id, persisted) in &saved.instances {
            tracing::info!(
                "Restoring instance {} ({}) - state: {:?}",
                id,
                persisted.torrent.name,
                persisted.state
            );

            let mut faker_config = persisted.config.clone();
            let runtime = persisted.runtime.as_ref();
            faker_config.initial_uploaded =
                runtime.map_or(persisted.cumulative_uploaded, |rt| rt.uploaded);
            faker_config.initial_downloaded =
                runtime.map_or(persisted.cumulative_downloaded, |rt| rt.downloaded);
            faker_config.initial_elapsed_secs =
                runtime.map_or(persisted.config.initial_elapsed_secs, |rt| rt.elapsed_secs);
            // The random target already drawn (and shown), not a new one at each start
            if faker_config.randomize_ratio && faker_config.stop_at_ratio.is_some() {
                faker_config.effective_stop_at_ratio = runtime
                    .and_then(|rt| rt.effective_stop_at_ratio)
                    .or(faker_config.effective_stop_at_ratio);
            }

            let summary = Arc::new(persisted.torrent.clone());
            let torrent = Arc::new(persisted.torrent.to_info());

            match RatioFaker::new(
                Arc::clone(&torrent),
                faker_config,
                Some(self.http_client().await),
            ) {
                Ok(faker) => {
                    let restored_stats = runtime.map_or_else(
                        || Self::default_runtime_stats(&persisted.config),
                        |value| {
                            Self::stats_from_runtime(
                                value,
                                persisted.state,
                                persisted.config.post_stop_action,
                            )
                        },
                    );

                    let instance = FakerInstance {
                        faker: Arc::new(RatioFakerHandle::new(faker)),
                        torrent,
                        summary,
                        config: persisted.config.clone(),
                        torrent_info_hash: persisted.torrent.info_hash,
                        cumulative_uploaded: persisted.cumulative_uploaded,
                        cumulative_downloaded: persisted.cumulative_downloaded,
                        created_at: persisted.created_at,
                        source: persisted.source,
                        tags: persisted.tags.clone(),
                    };

                    instance.faker.restore_snapshot(restored_stats).await;

                    self.instances.write().await.insert(id.clone(), instance);

                    self.emit_instance_event(InstanceEvent::Created {
                        id: id.clone(),
                        torrent_name: persisted.torrent.name.clone(),
                        info_hash: hex::encode(persisted.torrent.info_hash),
                        auto_started: false,
                    });

                    if matches!(persisted.state, FakerState::Starting | FakerState::Running) {
                        auto_start_ids.push(id.clone());
                    }

                    restored_count += 1;
                }
                Err(e) => {
                    tracing::error!("Failed to restore instance {}: {}", id, e);
                }
            }
        }

        if restored_count > 0 {
            tracing::info!("Restored {} instances from saved state", restored_count);
        }

        // Second pass: auto-start instances that were previously running, in the background.
        // Each start announces to its tracker and a tracker that is down makes it wait for the
        // request timeout: done here, one after the other, it kept the server from listening
        // (no UI, no logs) for as long as (torrents in error x timeout). They are shown as
        // starting meanwhile, and the requests to one tracker are paced by the tracker gate.
        if !auto_start_ids.is_empty() {
            tracing::info!(
                "Auto-starting {} instance(s) in the background...",
                auto_start_ids.len()
            );
            self.mark_pending_starts(&auto_start_ids).await;
            let state = self.clone();
            tokio::spawn(async move { state.auto_start_instances(auto_start_ids).await });
        }

        Ok(restored_count)
    }

    /// Restored running instances waiting for their announce: shown as starting, skipped by the
    /// scheduler and by the watch folder auto-start until then.
    async fn mark_pending_starts(&self, ids: &[String]) {
        let fakers: Vec<_> = {
            let instances = self.instances.read().await;
            ids.iter()
                .filter_map(|id| instances.get(id))
                .map(|instance| Arc::clone(&instance.faker))
                .collect()
        };
        for faker in fakers {
            faker.mark_pending_start().await;
        }
        self.emit_instance_summaries(ids).await;
    }

    async fn auto_start_instances(&self, ids: Vec<String>) {
        let count = ids.len();
        let starts = ids.into_iter().map(|id| async move {
            // Stopped or paused by the user while waiting: leave it alone
            let wanted = self.instances.read().await.get(&id).is_some_and(|instance| {
                matches!(instance.faker.state(), FakerState::Starting | FakerState::Running)
            });
            if !wanted {
                return;
            }
            if let Err(e) = self.start_instance(&id).await {
                tracing::warn!("Failed to auto-start instance {}: {}", id, e);
            }
        });
        futures::future::join_all(starts).await;
        tracing::info!("Auto-start of {} restored instance(s) finished", count);
    }

    /// Saves within [`SAVE_DELAY`], together with every change made meanwhile. For the actions
    /// that often come in number (start, stop, pause, watch folder, and the tags, settings and
    /// deletions of the daemon, sent one by one): the state file holds all the instances, so one
    /// write per instance would be very expensive.
    pub fn save_soon(&self) {
        if self.save_scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let state = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(SAVE_DELAY).await;
            // Before the save: a change made while it runs asks for another one
            state.save_scheduled.store(false, Ordering::Release);
            if let Err(e) = state.save_state().await {
                tracing::warn!("Failed to save state: {}", e);
            }
        });
    }

    pub async fn save_state(&self) -> Result<(), String> {
        let _guard = self.save_lock.lock().await;
        // Checked under the lock: the final save may have been asked while waiting for it
        if self.final_state_saved.load(Ordering::Acquire) {
            return Ok(());
        }
        self.write_state(&HashMap::new()).await
    }

    /// Last save of the shutdown. The instances were stopped (stop announce) just before:
    /// each one is saved with the state it had before the shutdown, so that the next start
    /// puts it back as it was (running, paused, stopped...). Values (uploaded, seed time...)
    /// are the current ones.
    pub async fn save_final_state(
        &self,
        states_before_shutdown: &HashMap<String, FakerState>,
    ) -> Result<(), String> {
        self.final_state_saved.store(true, Ordering::Release);
        let _guard = self.save_lock.lock().await;
        self.write_state(states_before_shutdown).await
    }

    async fn write_state(
        &self,
        state_overrides: &HashMap<String, FakerState>,
    ) -> Result<(), String> {
        let instances = self.instances.read().await;

        let default_config = self.default_config.read().await.clone();
        let default_preset = self.default_preset.read().await.clone();
        let watch_settings = self.watch_settings.read().await.clone();
        let proxy_settings = self.proxy_settings.read().await.clone();
        let peer_sharing = self.peer_sharing().await;
        let custom_presets = self.custom_presets.read().await.clone();

        let mut persisted = PersistedState {
            instances: HashMap::new(),
            default_config,
            clients: Some(rustatio_core::client_definitions()),
            default_preset,
            watch_settings,
            proxy_settings,
            peer_sharing,
            custom_presets,
            version: 1,
        };

        let updated_at = now_timestamp();
        for (id, instance) in instances.iter() {
            let mut config = instance.config.clone();
            let persisted_instance = instance.faker.with_stats(|stats| {
                config.completion_percent = stats.torrent_completion;
                PersistedInstance {
                    id: id.clone(),
                    torrent: (*instance.summary).clone(),
                    config,
                    cumulative_uploaded: stats.uploaded,
                    cumulative_downloaded: stats.downloaded,
                    state: state_overrides.get(id).copied().unwrap_or(stats.state),
                    created_at: instance.created_at,
                    updated_at,
                    source: instance.source,
                    tags: instance.tags.clone(),
                    runtime: Some(Self::runtime_from_stats(stats)),
                }
            });
            persisted.instances.insert(id.clone(), persisted_instance);
        }
        // The file write must not block the instances (scheduler, API) while it runs
        drop(instances);

        self.persistence.save(&persisted).await
    }

    #[allow(clippy::unused_self)]
    pub fn next_instance_id(&self) -> String {
        nanoid::nanoid!(10)
    }

    pub async fn instance_exists(&self, id: &str) -> bool {
        self.instances.read().await.contains_key(id)
    }

    /// Change some settings of an instance (all of them with a full configuration).
    pub async fn change_instance_config(&self, id: &str, changes: &Value) -> Result<(), String> {
        let mut instances = self.instances.write().await;
        let instance = instances.get_mut(id).ok_or("Instance not found")?;
        self.change_config(instance, changes).await?;
        drop(instances);

        self.save_soon();

        self.refresh_peer_listener_port().await;

        Ok(())
    }

    /// Applies `edit` to the torrent of each instance, and to its torrent file of the watch folder
    /// with `update_files`. An instance with nothing to change is in no list of the answer.
    pub async fn edit_trackers(
        &self,
        ids: &[String],
        update_files: bool,
        edit: impl Fn(&TorrentInfo) -> Result<Option<TorrentInfo>, String>,
    ) -> TrackerEdit {
        let mut result = TrackerEdit::default();
        let mut edited = Vec::new();
        let mut instances = self.instances.write().await;

        for id in ids {
            let Some(instance) = instances.get_mut(id) else {
                result.failed.push((id.clone(), format!("Instance {id} not found")));
                continue;
            };
            match edit(&instance.torrent) {
                Ok(Some(torrent)) => {
                    instance.summary = Arc::new(instance.summary.with_trackers_of(&torrent));
                    instance.torrent = Arc::new(torrent);
                    instance.faker.set_torrent(Arc::clone(&instance.torrent)).await;
                    edited.push(Arc::clone(&instance.torrent));
                    result.succeeded.push(id.clone());
                }
                Ok(None) => {}
                Err(e) => result.failed.push((id.clone(), e)),
            }
        }
        drop(instances);

        if !result.succeeded.is_empty() {
            self.save_soon();
            self.emit_instance_summaries(&result.succeeded).await;
        }
        if let (true, Some(watch)) = (update_files, self.watch.get()) {
            let watch = watch.read().await;
            for torrent in edited {
                match watch.write_trackers(&torrent).await {
                    Ok(count) => result.files += count,
                    Err(e) => result.file_errors.push(e),
                }
            }
        }
        result
    }

    /// The changes are merged into the current configuration while the instances are locked: the
    /// daemon, the Statistics page and the forms never undo each other's changes.
    async fn change_config(
        &self,
        instance: &mut FakerInstance,
        changes: &Value,
    ) -> Result<(), String> {
        let mut current = instance.config.clone();
        current.completion_percent = instance.faker.with_stats(|stats| stats.torrent_completion);
        let mut config =
            current.with_changes(changes).map_err(|e| format!("Invalid config: {e}"))?;
        self.apply_forwarded_port_to_config(&mut config);

        // The initial upload is a starting point: it can be chosen until something is sent
        let uploaded = instance.faker.with_stats(|stats| stats.uploaded);
        let nothing_sent = uploaded == 0 || uploaded == instance.config.initial_uploaded;
        if changes.get("initial_uploaded").is_some()
            && nothing_sent
            && uploaded != config.initial_uploaded
        {
            instance.faker.set_initial_uploaded(config.initial_uploaded).await;
            instance.cumulative_uploaded = config.initial_uploaded;
        }

        let mut faker_config = config.clone();
        Self::apply_cumulative_totals(
            &mut faker_config,
            instance.cumulative_uploaded,
            instance.cumulative_downloaded,
        );
        instance
            .faker
            .update_config(faker_config, Some(self.http_client().await))
            .await
            .map_err(|e| format!("Failed to update faker config: {e}"))?;
        instance.config = config;
        Ok(())
    }

    /// Each entry holds the settings to change (see [`Self::change_instance_config`]).
    pub async fn bulk_update_configs(
        &self,
        entries: Vec<(String, Value)>,
    ) -> (Vec<String>, Vec<(String, String)>) {
        let mut succeeded = Vec::new();
        let mut failed = Vec::new();
        let mut instances = self.instances.write().await;

        for (id, changes) in entries {
            let Some(instance) = instances.get_mut(&id) else {
                failed.push((id.clone(), format!("Instance {id} not found")));
                continue;
            };
            match self.change_config(instance, &changes).await {
                Ok(()) => succeeded.push(id),
                Err(e) => failed.push((id, e)),
            }
        }

        drop(instances);

        if !succeeded.is_empty() {
            if let Err(e) = self.save_state().await {
                tracing::warn!("Failed to save state after bulk config update: {}", e);
            }
        }

        self.refresh_peer_listener_port().await;

        (succeeded, failed)
    }

    pub async fn create_instance(
        &self,
        id: &str,
        torrent: TorrentInfo,
        config: FakerConfig,
    ) -> Result<(), String> {
        let mut config = config;
        self.apply_forwarded_port_to_config(&mut config);
        let context = InstanceBuildContext::new(id, torrent, config, InstanceSource::Manual);
        self.create_instance_internal(context).await
    }

    pub async fn create_idle_instance(&self, id: &str, torrent: TorrentInfo) -> Result<(), String> {
        let config = self.get_effective_default_config().await;
        let context = InstanceBuildContext::new(id, torrent, config, InstanceSource::Manual);
        let torrent = Arc::clone(&context.torrent);
        self.create_instance_internal(context).await?;

        self.emit_instance_event(InstanceEvent::Created {
            id: id.to_string(),
            torrent_name: torrent.name.clone(),
            info_hash: hex::encode(torrent.info_hash),
            auto_started: false,
        });

        Ok(())
    }

    pub async fn create_instance_with_event(
        &self,
        id: &str,
        torrent: TorrentInfo,
        config: FakerConfig,
        auto_started: bool,
    ) -> Result<(), String> {
        let mut config = config;
        self.apply_forwarded_port_to_config(&mut config);
        let context = InstanceBuildContext::new(id, torrent, config, InstanceSource::WatchFolder);
        let torrent = Arc::clone(&context.torrent);
        self.add_instance(context, Vec::new()).await?;
        self.save_soon();

        self.emit_instance_event(InstanceEvent::Created {
            id: id.to_string(),
            torrent_name: torrent.name.clone(),
            info_hash: hex::encode(torrent.info_hash),
            auto_started,
        });

        Ok(())
    }

    async fn create_instance_internal(&self, context: InstanceBuildContext) -> Result<(), String> {
        self.add_instance(context, Vec::new()).await?;

        if let Err(e) = self.save_state().await {
            tracing::warn!("Failed to save state after creating instance: {}", e);
        }

        Ok(())
    }

    /// Build an instance and keep it in memory, without saving. An empty `tags` leaves the tags
    /// of the instance it replaces, if any.
    async fn add_instance(
        &self,
        context: InstanceBuildContext,
        tags: Vec<String>,
    ) -> Result<(), String> {
        let label = context.summary.name.clone();
        let id = context.id.clone();
        rustatio_core::logger::with_instance(&id, label, async move {
            if let Some(existing_id) =
                self.duplicate_instance_id(&context.id, &context.torrent.info_hash).await
            {
                return Err(format!(
                    "Duplicate torrent skipped: already imported as instance {existing_id}"
                ));
            }

            let id = context.id.clone();
            let existing = self.collect_existing_instance_state(&context).await;
            let faker_config = Self::build_faker_config(&context, &existing);
            let mut instance = self.build_instance(context, faker_config, existing).await?;
            if !tags.is_empty() {
                instance.tags = tags;
            }
            // Another torrent on an instance that runs: the tracker is told that the first one stops
            let replaced = {
                let mut instances = self.instances.write().await;
                // Added by someone else while this one was being prepared
                let hash = instance.torrent_info_hash;
                if let Some(existing_id) = Self::duplicate_in(&instances, &id, &hash) {
                    return Err(format!(
                        "Duplicate torrent skipped: already imported as instance {existing_id}"
                    ));
                }
                instances.insert(id.clone(), instance)
            };
            if let Some(replaced) = replaced {
                Self::stop_removed(&id, replaced);
            }
            Ok(())
        })
        .await
    }

    pub async fn get_stats(&self, id: &str) -> Result<FakerStats, String> {
        let faker = {
            let instances = self.instances.read().await;
            let instance = instances.get(id).ok_or("Instance not found")?;
            Arc::clone(&instance.faker)
        };
        let stats = faker.stats_snapshot();
        Ok(stats)
    }

    pub async fn get_instance_torrent(&self, id: &str) -> Result<TorrentInfo, String> {
        let instances = self.instances.read().await;
        let instance = instances.get(id).ok_or("Instance not found")?;
        Ok((*instance.torrent).clone())
    }

    pub async fn get_instance_summary(&self, id: &str) -> Result<TorrentSummary, String> {
        let instances = self.instances.read().await;
        let instance = instances.get(id).ok_or("Instance not found")?;
        Ok((*instance.summary).clone())
    }

    pub async fn delete_instance(&self, id: &str, force: bool) -> Result<(), String> {
        self.remove_instance_inner(id, force).await?;

        self.save_soon();

        self.refresh_peer_listener_port().await;

        Ok(())
    }

    /// Delete several instances and persist once, after all removals.
    ///
    /// A bulk delete used to call [`Self::delete_instance`] per id, which
    /// persisted on every removal and produced hundreds of concurrent writes to
    /// the same file. Removing first and saving once keeps the write cost
    /// constant and avoids the `#166` state-file corruption.
    pub async fn delete_instances(
        &self,
        ids: &[String],
        force: bool,
    ) -> (Vec<String>, Vec<(String, String)>) {
        let mut succeeded = Vec::new();
        let mut failed = Vec::new();

        for id in ids {
            match self.remove_instance_inner(id, force).await {
                Ok(true) => succeeded.push(id.clone()),
                Ok(false) => failed.push((id.clone(), format!("Instance {id} not found"))),
                Err(e) => failed.push((id.clone(), e)),
            }
        }

        if !succeeded.is_empty() {
            if let Err(e) = self.save_state().await {
                tracing::warn!("Failed to save state after bulk deleting instances: {}", e);
            }
        }

        self.refresh_peer_listener_port().await;

        (succeeded, failed)
    }

    /// Tell the tracker that an instance deleted or replaced has stopped, in the background: a
    /// tracker that is down takes up to its timeout to answer, and neither the caller nor the
    /// list of the instances may wait for it.
    fn stop_removed(id: &str, instance: FakerInstance) {
        let label = instance.summary.name.clone();
        tokio::spawn(rustatio_core::logger::with_instance(id, label, async move {
            let _ = instance.faker.stop().await;
        }));
    }

    /// Remove one instance from memory without persisting. Returns whether it
    /// was present. Callers that need durability must call `save_state` once
    /// after their batch.
    async fn remove_instance_inner(&self, id: &str, force: bool) -> Result<bool, String> {
        if !force {
            let instances = self.instances.read().await;
            if let Some(instance) = instances.get(id) {
                if instance.source == InstanceSource::WatchFolder {
                    return Err(
                        "Cannot delete watch folder instance. Delete the torrent file from the watch folder instead, or use force delete."
                            .to_string(),
                    );
                }
            }
        }

        let removed = self.instances.write().await.remove(id);
        let found = removed.is_some();
        if let Some(instance) = removed {
            Self::stop_removed(id, instance);
            self.emit_instance_event(InstanceEvent::Deleted { id: id.to_string() });
        }

        Ok(found)
    }

    pub async fn list_instances(&self) -> Vec<InstanceInfo> {
        let instances = self.instances.read().await;
        let mut result = Vec::new();

        for (id, instance) in instances.iter() {
            let stats = instance.faker.stats_snapshot();

            result.push(InstanceInfo {
                id: id.clone(),
                torrent: Arc::clone(&instance.summary),
                config: instance.config.clone(),
                stats,
                created_at: instance.created_at,
                source: instance.source,
                tags: instance.tags.clone(),
            });
        }

        result
    }

    pub async fn apply_vpn_forwarded_port(&self, port: u16) -> Result<usize, String> {
        self.set_current_forwarded_port(Some(port));

        let mut instances = self.instances.write().await;
        let mut updated = 0usize;

        for instance in instances.values_mut() {
            if !instance.config.vpn_port_sync || instance.config.port == port {
                continue;
            }

            let mut config = instance.config.clone();
            config.port = port;

            let mut faker_config = config.clone();
            Self::apply_cumulative_totals(
                &mut faker_config,
                instance.cumulative_uploaded,
                instance.cumulative_downloaded,
            );

            let state = instance.faker.state();
            let is_running =
                matches!(state, FakerState::Starting | FakerState::Running | FakerState::Paused);

            if is_running {
                instance.faker.set_runtime_port(port).await;
            } else {
                instance
                    .faker
                    .update_config(faker_config, Some(self.http_client().await))
                    .await
                    .map_err(|e| format!("Failed to update synced port: {e}"))?;
            }

            instance.config = config;
            updated += 1;
        }

        drop(instances);
        self.refresh_peer_listener_port().await;

        Ok(updated)
    }

    pub async fn get_instance_info_for_delete(
        &self,
        id: &str,
    ) -> Option<(InstanceSource, [u8; 20])> {
        let instances = self.instances.read().await;
        instances.get(id).map(|inst| (inst.source, inst.torrent_info_hash))
    }

    pub async fn find_instance_by_info_hash(&self, info_hash: &[u8; 20]) -> Option<String> {
        let instances = self.instances.read().await;
        for (id, instance) in instances.iter() {
            if &instance.torrent_info_hash == info_hash {
                return Some(id.clone());
            }
        }
        None
    }

    pub async fn duplicate_instance_id(&self, id: &str, info_hash: &[u8; 20]) -> Option<String> {
        Self::duplicate_in(&*self.instances.read().await, id, info_hash)
    }

    fn duplicate_in(
        instances: &HashMap<String, FakerInstance>,
        id: &str,
        info_hash: &[u8; 20],
    ) -> Option<String> {
        instances
            .iter()
            .find(|(other, instance)| *other != id && &instance.torrent_info_hash == info_hash)
            .map(|(other, _)| other.clone())
    }

    pub async fn update_instance_source(
        &self,
        id: &str,
        source: InstanceSource,
    ) -> Result<(), String> {
        let mut instances = self.instances.write().await;
        let instance = instances.get_mut(id).ok_or("Instance not found")?;
        instance.source = source;
        drop(instances);

        self.save_soon();
        Ok(())
    }

    pub async fn update_instance_source_by_info_hash(
        &self,
        info_hash: &[u8; 20],
        source: InstanceSource,
    ) -> Result<(), String> {
        let Some(id) = self.find_instance_by_info_hash(info_hash).await else {
            return Ok(());
        };
        self.update_instance_source(&id, source).await
    }

    pub async fn update_instance_tags(&self, id: &str, tags: Vec<String>) -> Result<(), String> {
        let mut instances = self.instances.write().await;
        let instance = instances.get_mut(id).ok_or("Instance not found")?;
        instance.tags = tags;
        drop(instances);

        self.save_soon();
        self.emit_instance_summaries(&[id.to_string()]).await;
        Ok(())
    }

    pub async fn grid_update_tags(
        &self,
        ids: &[String],
        add_tags: &[String],
        remove_tags: &[String],
    ) -> Result<usize, String> {
        let mut instances = self.instances.write().await;
        let mut updated = 0;
        let mut updated_ids = Vec::new();

        for id in ids {
            if let Some(instance) = instances.get_mut(id) {
                for tag in add_tags {
                    if !instance.tags.contains(tag) {
                        instance.tags.push(tag.clone());
                    }
                }
                instance.tags.retain(|t| !remove_tags.contains(t));
                updated += 1;
                updated_ids.push(id.clone());
            }
        }

        drop(instances);
        if updated > 0 {
            self.save_soon();
            self.emit_instance_summaries(&updated_ids).await;
        }
        Ok(updated)
    }

    pub async fn list_instance_summaries(&self) -> Vec<InstanceSummary> {
        let instances = self.instances.read().await;
        let mut result = Vec::with_capacity(instances.len());

        for (id, instance) in instances.iter() {
            result.push(instance.faker.with_stats(|stats| build_summary(id, instance, stats)));
        }

        result
    }

    // Build summaries for a specific set of ids, without cloning full stats snapshots.
    pub async fn instance_summaries_for(&self, ids: &[String]) -> Vec<InstanceSummary> {
        let instances = self.instances.read().await;
        ids.iter()
            .filter_map(|id| {
                instances.get(id).map(|instance| {
                    instance.faker.with_stats(|stats| build_summary(id, instance, stats))
                })
            })
            .collect()
    }

    // Push a summaries batch to SSE subscribers; skipped when nobody is listening.
    pub async fn emit_instance_summaries(&self, ids: &[String]) {
        if ids.is_empty() || self.instance_sender.receiver_count() == 0 {
            return;
        }
        let summaries = self.instance_summaries_for(ids).await;
        if !summaries.is_empty() {
            self.emit_instance_event(InstanceEvent::Summaries { instances: summaries });
        }
    }

    /// Create one instance of a bulk import, with its tags. It is not saved: the caller calls
    /// [`Self::save_state`] once after the whole batch, instead of rewriting the state file for
    /// each torrent.
    pub async fn import_instance(
        &self,
        mut context: InstanceBuildContext,
        tags: Vec<String>,
    ) -> Result<(), String> {
        self.apply_forwarded_port_to_config(&mut context.config);
        self.add_instance(context, tags).await
    }

    async fn collect_existing_instance_state(
        &self,
        context: &InstanceBuildContext,
    ) -> ExistingInstanceState {
        let torrent_info_hash = context.torrent.info_hash;
        let instances = self.instances.read().await;
        if let Some(existing) = instances.get(&context.id) {
            if existing.torrent_info_hash == torrent_info_hash {
                let (elapsed_secs, completion) = existing
                    .faker
                    .with_stats(|stats| (stats.elapsed_time.as_secs(), stats.torrent_completion));
                return ExistingInstanceState {
                    cumulative_uploaded: existing.cumulative_uploaded,
                    cumulative_downloaded: existing.cumulative_downloaded,
                    elapsed_secs,
                    created_at: existing.created_at,
                    source: existing.source,
                    tags: existing.tags.clone(),
                    completion_percent: Some(completion),
                };
            }
        }

        ExistingInstanceState {
            cumulative_uploaded: 0,
            cumulative_downloaded: 0,
            elapsed_secs: 0,
            created_at: now_timestamp(),
            source: context.source,
            tags: Vec::new(),
            completion_percent: None,
        }
    }

    fn build_faker_config(
        context: &InstanceBuildContext,
        existing: &ExistingInstanceState,
    ) -> FakerConfig {
        let mut faker_config = context.config.clone();
        Self::apply_cumulative_totals(
            &mut faker_config,
            existing.cumulative_uploaded,
            existing.cumulative_downloaded,
        );
        faker_config.initial_elapsed_secs =
            faker_config.initial_elapsed_secs.max(existing.elapsed_secs);

        if let Some(completion) = existing.completion_percent {
            faker_config.completion_percent = completion;
        }
        faker_config
    }

    async fn build_instance(
        &self,
        context: InstanceBuildContext,
        faker_config: FakerConfig,
        existing: ExistingInstanceState,
    ) -> Result<FakerInstance, String> {
        let torrent_info_hash = context.torrent.info_hash;
        let faker = RatioFaker::new(
            Arc::clone(&context.torrent),
            faker_config,
            Some(self.http_client().await),
        )
        .map_err(|e| e.to_string())?;

        Ok(FakerInstance {
            faker: Arc::new(RatioFakerHandle::new(faker)),
            torrent: context.torrent,
            summary: context.summary,
            config: context.config,
            torrent_info_hash,
            cumulative_uploaded: existing.cumulative_uploaded,
            cumulative_downloaded: existing.cumulative_downloaded,
            created_at: existing.created_at,
            source: existing.source,
            tags: existing.tags,
        })
    }

    pub async fn delete_instance_by_info_hash(&self, info_hash: &[u8; 20]) -> Result<(), String> {
        let Some(id) = self.find_instance_by_info_hash(info_hash).await else {
            return Ok(());
        };

        let removed = self.instances.write().await.remove(&id);

        if let Some(instance) = removed {
            Self::stop_removed(&id, instance);
            tracing::info!("Deleted instance {} (torrent file removed from watch folder)", id);
            self.emit_instance_event(InstanceEvent::Deleted { id: id.clone() });
        }

        self.save_soon();

        self.refresh_peer_listener_port().await;

        Ok(())
    }

    /// Sends the stop announce of the active instances and returns the state each of them had
    /// before (see [`Self::save_final_state`]).
    pub async fn shutdown_all(&self) -> HashMap<String, FakerState> {
        tracing::info!("Stopping all running faker instances...");

        let active: Vec<_> = {
            let instances = self.instances.read().await;
            instances
                .iter()
                .map(|(id, instance)| {
                    (id.clone(), Arc::clone(&instance.faker), instance.faker.state())
                })
                .filter(|(_, _, state)| {
                    matches!(state, FakerState::Starting | FakerState::Running | FakerState::Paused)
                })
                .collect()
        };

        // All at once (paced per tracker): one after the other, a tracker that is down made the
        // shutdown last (instances x timeout), past the grace period of `docker stop`, which then
        // killed the server before the final save.
        let stops = active.iter().map(|(id, faker, _)| async move {
            if let Err(e) = faker.stop().await {
                tracing::warn!("Failed to stop instance {}: {}", id, e);
            }
        });
        if tokio::time::timeout(SHUTDOWN_STOP_TIMEOUT, futures::future::join_all(stops))
            .await
            .is_err()
        {
            tracing::warn!(
                "Some trackers did not answer the stop announce in time, saving the state anyway"
            );
        } else {
            tracing::info!("All faker instances stopped");
        }
        self.refresh_peer_listener_port().await;

        active.into_iter().map(|(id, _, state)| (id, state)).collect()
    }
}

impl AppState {
    const fn default_runtime_stats(config: &FakerConfig) -> FakerStats {
        rustatio_core::RatioFaker::stats_from_config(config)
    }

    fn runtime_from_stats(stats: &FakerStats) -> PersistedRuntime {
        PersistedRuntime {
            uploaded: stats.uploaded,
            downloaded: stats.downloaded,
            ratio: stats.ratio,
            left: stats.left,
            torrent_completion: stats.torrent_completion,
            seeders: stats.seeders,
            leechers: stats.leechers,
            session_uploaded: stats.session_uploaded,
            session_downloaded: stats.session_downloaded,
            session_ratio: stats.session_ratio,
            session_secs: stats.session_time.as_secs(),
            elapsed_secs: stats.elapsed_time.as_secs(),
            current_upload_rate: stats.current_upload_rate,
            current_download_rate: stats.current_download_rate,
            average_upload_rate: stats.average_upload_rate,
            average_download_rate: stats.average_download_rate,
            upload_progress: stats.upload_progress,
            download_progress: stats.download_progress,
            ratio_progress: stats.ratio_progress,
            seed_time_progress: stats.seed_time_progress,
            effective_stop_at_ratio: stats.effective_stop_at_ratio,
            eta_ratio_secs: stats.eta_ratio.map(|value| value.as_secs()),
            eta_uploaded_secs: stats.eta_uploaded.map(|value| value.as_secs()),
            eta_seed_time_secs: stats.eta_seed_time.map(|value| value.as_secs()),
            eta_download_completion_secs: stats
                .eta_download_completion
                .map(|value| value.as_secs()),
            stop_condition_met: stats.stop_condition_met,
            is_idling: stats.is_idling,
            idling_reason: stats.idling_reason.clone(),
            tracker_error: stats.tracker_error.clone(),
            announce_count: stats.announce_count,
        }
    }

    fn stats_from_runtime(
        runtime: &PersistedRuntime,
        state: FakerState,
        post_stop_action: rustatio_core::PostStopAction,
    ) -> FakerStats {
        FakerStats {
            uploaded: runtime.uploaded,
            downloaded: runtime.downloaded,
            ratio: runtime.ratio,
            left: runtime.left,
            torrent_completion: runtime.torrent_completion,
            seeders: runtime.seeders,
            leechers: runtime.leechers,
            state,
            is_idling: runtime.is_idling,
            idling_reason: runtime.idling_reason.clone(),
            tracker_error: runtime.tracker_error.clone(),
            tracker_retry_attempt: 0,
            tracker_retry_at_ms: None,
            session_uploaded: runtime.session_uploaded,
            session_downloaded: runtime.session_downloaded,
            session_ratio: runtime.session_ratio,
            session_time: Duration::from_secs(runtime.session_secs),
            elapsed_time: Duration::from_secs(runtime.elapsed_secs),
            current_upload_rate: runtime.current_upload_rate,
            current_download_rate: runtime.current_download_rate,
            average_upload_rate: runtime.average_upload_rate,
            average_download_rate: runtime.average_download_rate,
            upload_progress: runtime.upload_progress,
            download_progress: runtime.download_progress,
            ratio_progress: runtime.ratio_progress,
            seed_time_progress: runtime.seed_time_progress,
            effective_stop_at_ratio: runtime.effective_stop_at_ratio,
            eta_ratio: runtime.eta_ratio_secs.map(Duration::from_secs),
            eta_uploaded: runtime.eta_uploaded_secs.map(Duration::from_secs),
            eta_seed_time: runtime.eta_seed_time_secs.map(Duration::from_secs),
            eta_download_completion: runtime.eta_download_completion_secs.map(Duration::from_secs),
            upload_rate_history: Vec::new(),
            download_rate_history: Vec::new(),
            ratio_history: Vec::new(),
            history_timestamps: Vec::new(),
            last_announce: None,
            next_announce: None,
            announce_count: runtime.announce_count,
            stop_condition_met: runtime.stop_condition_met,
            post_stop_action,
        }
    }
}

impl EventBroadcaster for AppState {
    fn subscribe_logs(&self) -> broadcast::Receiver<LogEvent> {
        self.log_sender.subscribe()
    }

    fn subscribe_instance_events(&self) -> broadcast::Receiver<InstanceEvent> {
        self.instance_sender.subscribe()
    }

    fn emit_instance_event(&self, event: InstanceEvent) {
        let _ = self.instance_sender.send(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustatio_core::{FakerConfig, FakerState, PresetSettings, TorrentInfo};

    fn torrent() -> TorrentInfo {
        torrent_with_hash(7)
    }

    #[test]
    fn build_faker_config_keeps_existing_seed_time() {
        let config = FakerConfig { initial_elapsed_secs: 10, ..FakerConfig::default() };
        let context = InstanceBuildContext::new("seed", torrent(), config, InstanceSource::Manual);
        let mut existing = ExistingInstanceState {
            cumulative_uploaded: 0,
            cumulative_downloaded: 0,
            elapsed_secs: 3600,
            created_at: 0,
            source: InstanceSource::Manual,
            tags: Vec::new(),
            completion_percent: None,
        };

        let built = AppState::build_faker_config(&context, &existing);
        assert_eq!(built.initial_elapsed_secs, 3600);

        existing.elapsed_secs = 5;
        let built = AppState::build_faker_config(&context, &existing);
        assert_eq!(built.initial_elapsed_secs, 10);
    }

    fn torrent_with_hash(byte: u8) -> TorrentInfo {
        TorrentInfo {
            info_hash: [byte; 20],
            announce: "https://tracker.test/announce".to_string(),
            announce_list: None,
            name: "sample".to_string(),
            total_size: 1024,
            piece_length: 256,
            num_pieces: 4,
            creation_date: None,
            comment: None,
            created_by: None,
            is_single_file: true,
            private: None,
            file_count: 1,
            files: Vec::new(),
        }
    }

    async fn set_instance_state(state: &AppState, id: &str, faker_state: FakerState) {
        let instances = state.instances.read().await;
        let instance = instances.get(id);
        assert!(instance.is_some());
        if let Some(instance) = instance {
            let mut stats = instance.faker.stats_snapshot();
            stats.state = faker_state;
            instance.faker.restore_snapshot(stats).await;
        }
    }

    #[tokio::test]
    async fn apply_vpn_forwarded_port_updates_only_synced_instances() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = temp.unwrap_or_else(|_| panic!("failed to create tempdir"));
        let state = AppState::new(&temp.path().to_string_lossy());

        let synced = FakerConfig { vpn_port_sync: true, port: 6881, ..FakerConfig::default() };

        let fixed = FakerConfig { vpn_port_sync: false, port: 60000, ..FakerConfig::default() };

        let created_synced = state.create_instance("synced", torrent(), synced).await;
        assert!(created_synced.is_ok());
        let created_fixed = state.create_instance("fixed", torrent_with_hash(8), fixed).await;
        assert!(created_fixed.is_ok());

        let applied = state.apply_vpn_forwarded_port(51413).await;
        assert!(applied.is_ok());
        assert_eq!(applied.unwrap_or_default(), 1);

        let instances = state.list_instances().await;
        let synced_inst = instances.iter().find(|inst| inst.id == "synced");
        assert!(synced_inst.is_some());
        assert_eq!(synced_inst.map(|inst| inst.config.port), Some(51413));

        let fixed_inst = instances.iter().find(|inst| inst.id == "fixed");
        assert!(fixed_inst.is_some());
        assert_eq!(fixed_inst.map(|inst| inst.config.port), Some(60000));
    }

    #[tokio::test]
    async fn effective_default_config_uses_forwarded_port_when_sync_enabled() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = temp.unwrap_or_else(|_| panic!("failed to create tempdir"));
        let state = AppState::new(&temp.path().to_string_lossy());

        let config = FakerConfig { vpn_port_sync: true, port: 6881, ..FakerConfig::default() };

        let saved = state.set_default_config(Some(config)).await;
        assert!(saved.is_ok());
        state.set_current_forwarded_port(Some(45123));

        let effective = state.get_effective_default_config().await;
        assert!(effective.vpn_port_sync);
        assert_eq!(effective.port, 45123);
    }

    #[tokio::test]
    async fn changed_config_uses_forwarded_port_when_sync_enabled() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = temp.unwrap_or_else(|_| panic!("failed to create tempdir"));
        let state = AppState::new(&temp.path().to_string_lossy());

        let config = FakerConfig { vpn_port_sync: true, port: 6881, ..FakerConfig::default() };

        let created = state.create_instance("synced", torrent(), config).await;
        assert!(created.is_ok());

        state.set_current_forwarded_port(Some(51413));

        let updated = state
            .change_instance_config(
                "synced",
                &serde_json::json!(FakerConfig {
                    vpn_port_sync: true,
                    port: 6881,
                    ..FakerConfig::default()
                }),
            )
            .await;
        assert!(updated.is_ok());

        let instances = state.list_instances().await;
        let synced_inst = instances.iter().find(|inst| inst.id == "synced");
        assert!(synced_inst.is_some());
        assert_eq!(synced_inst.map(|inst| inst.config.port), Some(51413));
    }

    #[tokio::test]
    async fn changed_config_persists_vpn_sync_flag() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = temp.unwrap_or_else(|_| panic!("failed to create tempdir"));
        let state = AppState::new(&temp.path().to_string_lossy());

        let created = state.create_instance("synced", torrent(), FakerConfig::default()).await;
        assert!(created.is_ok());

        state.set_current_forwarded_port(Some(51413));

        let updated = state
            .change_instance_config(
                "synced",
                &serde_json::json!(FakerConfig {
                    vpn_port_sync: true,
                    port: 6881,
                    ..FakerConfig::default()
                }),
            )
            .await;
        assert!(updated.is_ok());
        // Saved shortly after, with the other changes: no need to wait for it here
        assert!(state.save_state().await.is_ok());

        let reloaded = state.persistence.load().await;
        let persisted = reloaded.instances.get("synced");
        assert!(persisted.is_some());
        assert_eq!(persisted.map(|inst| inst.config.vpn_port_sync), Some(true));
        assert_eq!(persisted.map(|inst| inst.config.port), Some(51413));
    }

    #[tokio::test]
    async fn apply_vpn_forwarded_port_updates_running_instance_port_immediately() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = temp.unwrap_or_else(|_| panic!("failed to create tempdir"));
        let state = AppState::new(&temp.path().to_string_lossy());

        let created = state
            .create_instance(
                "synced",
                torrent(),
                FakerConfig { vpn_port_sync: true, port: 40000, ..FakerConfig::default() },
            )
            .await;
        assert!(created.is_ok());

        let started = state.start_instance("synced").await;
        assert!(started.is_ok());

        let applied = state.apply_vpn_forwarded_port(51413).await;
        assert!(applied.is_ok());
        assert_eq!(applied.unwrap_or_default(), 1);

        let instances = state.list_instances().await;
        let synced_inst = instances.iter().find(|inst| inst.id == "synced");
        assert!(synced_inst.is_some());
        assert_eq!(synced_inst.map(|inst| inst.config.port), Some(51413));
    }

    #[tokio::test]
    async fn desired_peer_port_rejects_mixed_forwarded_and_manual_active_ports() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = temp.unwrap_or_else(|_| panic!("failed to create tempdir"));
        let state = AppState::new(&temp.path().to_string_lossy());

        let created_synced = state
            .create_instance(
                "synced",
                torrent(),
                FakerConfig { vpn_port_sync: true, port: 64429, ..FakerConfig::default() },
            )
            .await;
        assert!(created_synced.is_ok());

        let created_manual = state
            .create_instance(
                "manual",
                torrent_with_hash(8),
                FakerConfig { vpn_port_sync: false, port: 50000, ..FakerConfig::default() },
            )
            .await;
        assert!(created_manual.is_ok());

        set_instance_state(&state, "synced", FakerState::Running).await;
        set_instance_state(&state, "manual", FakerState::Running).await;
        state.set_current_forwarded_port(Some(53226));

        let desired = state.desired_peer_port_from_instances().await;
        assert!(desired.is_err());
        assert_eq!(
            desired.err(),
            Some("multiple active peer ports configured: 53226, 50000".to_string())
        );
    }

    #[tokio::test]
    async fn save_and_load_restores_paused_runtime_state() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = match temp {
            Ok(value) => value,
            Err(e) => panic!("failed to create tempdir: {e}"),
        };
        let path = temp.path().to_string_lossy().to_string();
        let state = AppState::new(&path);

        let created = state.create_instance("paused", torrent(), FakerConfig::default()).await;
        assert!(created.is_ok());

        {
            let instances = state.instances.read().await;
            let instance = instances.get("paused");
            assert!(instance.is_some());
            if let Some(instance) = instance {
                let mut stats = instance.faker.stats_snapshot();
                stats.state = FakerState::Paused;
                stats.uploaded = 7_000;
                stats.downloaded = 3_000;
                stats.ratio = 6.8359;
                stats.session_uploaded = 2_000;
                stats.session_downloaded = 500;
                stats.session_ratio = 1.9531;
                stats.elapsed_time = Duration::from_hours(2);
                stats.seed_time_progress = 50.0;
                stats.stop_condition_met = false;
                stats.post_stop_action = PostStopAction::Idle;
                instance.faker.restore_snapshot(stats).await;
            }
        }

        let saved = state.save_state().await;
        assert!(saved.is_ok());

        let restored = AppState::new(&path);
        let loaded = restored.load_saved_state().await;
        assert!(loaded.is_ok());
        let restored_count = loaded.unwrap_or(0);
        assert_eq!(restored_count, 1);

        let instances = restored.list_instances().await;
        assert_eq!(instances.len(), 1);
        let stats = &instances[0].stats;
        assert!(matches!(stats.state, FakerState::Paused));
        assert_eq!(stats.uploaded, 7_000);
        assert_eq!(stats.downloaded, 3_000);
        assert_eq!(stats.session_uploaded, 2_000);
        assert_eq!(stats.session_downloaded, 500);
        assert_eq!(stats.elapsed_time.as_secs(), 7200);
        assert_eq!(stats.seed_time_progress, 50.0);
    }

    #[tokio::test]
    async fn custom_and_default_presets_persist_to_state_file() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = match temp {
            Ok(value) => value,
            Err(e) => panic!("failed to create tempdir: {e}"),
        };
        let state = AppState::new(&temp.path().to_string_lossy());

        let preset = CustomPreset {
            id: "custom-one".to_string(),
            name: "Custom One".to_string(),
            description: "Saved on server".to_string(),
            icon: "star".to_string(),
            custom: true,
            created_at: "2026-03-24T00:00:00Z".to_string(),
            settings: PresetSettings { upload_rate: Some(123.0), ..PresetSettings::default() },
        };

        let saved_preset = state.upsert_custom_preset(preset.clone()).await;
        assert!(saved_preset.is_ok());

        let default_saved = state
            .set_default_preset(Some(DefaultPreset {
                id: preset.id.clone(),
                name: preset.name.clone(),
                settings: preset.settings.clone(),
            }))
            .await;
        assert!(default_saved.is_ok());

        let persisted = state.persistence.load().await;
        assert_eq!(persisted.custom_presets.len(), 1);
        assert_eq!(persisted.custom_presets[0].id, "custom-one");
        assert_eq!(
            persisted.default_preset.as_ref().map(|item| item.id.as_str()),
            Some("custom-one")
        );
        assert_eq!(
            persisted.default_preset.as_ref().map(|item| item.name.as_str()),
            Some("Custom One")
        );
        assert_eq!(persisted.default_config.as_ref().map(|cfg| cfg.upload_rate), Some(123.0));
    }

    #[tokio::test]
    async fn editing_the_default_custom_preset_updates_the_default_config() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = temp.unwrap_or_else(|_| panic!("failed to create tempdir"));
        let state = AppState::new(&temp.path().to_string_lossy());

        let preset = CustomPreset {
            id: "custom-one".to_string(),
            name: "Custom One".to_string(),
            description: String::new(),
            icon: "star".to_string(),
            custom: true,
            created_at: "2026-03-24T00:00:00Z".to_string(),
            settings: PresetSettings { upload_rate: Some(100.0), ..PresetSettings::default() },
        };
        let other = CustomPreset {
            id: "custom-two".to_string(),
            name: "Custom Two".to_string(),
            settings: PresetSettings { upload_rate: Some(7.0), ..PresetSettings::default() },
            ..preset.clone()
        };
        assert!(state.upsert_custom_preset(preset.clone()).await.is_ok());
        assert!(state.upsert_custom_preset(other.clone()).await.is_ok());
        let default_saved = state
            .set_default_preset(Some(DefaultPreset {
                id: preset.id.clone(),
                name: preset.name.clone(),
                settings: preset.settings.clone(),
            }))
            .await;
        assert!(default_saved.is_ok());

        // Editing another preset leaves the default alone
        let edited_other = CustomPreset {
            settings: PresetSettings { upload_rate: Some(8.0), ..PresetSettings::default() },
            ..other
        };
        assert!(state.upsert_custom_preset(edited_other).await.is_ok());
        assert_eq!(state.get_default_config().await.map(|cfg| cfg.upload_rate), Some(100.0));

        // Editing the default preset refreshes the preset and the config new torrents use
        let edited = CustomPreset {
            name: "Renamed".to_string(),
            settings: PresetSettings { upload_rate: Some(250.0), ..PresetSettings::default() },
            ..preset
        };
        assert!(state.upsert_custom_preset(edited).await.is_ok());

        let default_preset = state.get_default_preset().await;
        assert_eq!(default_preset.as_ref().map(|item| item.name.as_str()), Some("Renamed"));
        assert_eq!(state.get_default_config().await.map(|cfg| cfg.upload_rate), Some(250.0));
        assert_eq!(state.get_effective_default_config().await.upload_rate, 250.0);

        let persisted = state.persistence.load().await;
        assert_eq!(persisted.default_config.as_ref().map(|cfg| cfg.upload_rate), Some(250.0));
        assert_eq!(
            persisted.default_preset.as_ref().map(|item| item.name.as_str()),
            Some("Renamed")
        );
    }

    #[tokio::test]
    async fn duplicate_instance_id_ignores_same_id_but_finds_other_instances() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = temp.unwrap_or_else(|_| panic!("failed to create tempdir"));
        let state = AppState::new(&temp.path().to_string_lossy());

        let one = state.create_instance("one", torrent(), FakerConfig::default()).await;
        assert!(one.is_ok());

        let same = state.duplicate_instance_id("one", &[7u8; 20]).await;
        assert!(same.is_none());

        let other = state.duplicate_instance_id("two", &[7u8; 20]).await;
        assert_eq!(other.as_deref(), Some("one"));
    }

    #[tokio::test]
    async fn save_and_load_restores_tracker_error_runtime_state() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = match temp {
            Ok(value) => value,
            Err(e) => panic!("failed to create tempdir: {e}"),
        };
        let path = temp.path().to_string_lossy().to_string();
        let state = AppState::new(&path);

        let created = state.create_instance("invalid", torrent(), FakerConfig::default()).await;
        assert!(created.is_ok());

        {
            let instances = state.instances.read().await;
            let instance = instances.get("invalid");
            assert!(instance.is_some());
            if let Some(instance) = instance {
                let mut stats = instance.faker.stats_snapshot();
                stats.state = FakerState::Stopped;
                stats.tracker_error = Some("Torrent not found on tracker".to_string());
                stats.current_upload_rate = 0.0;
                stats.current_download_rate = 0.0;
                instance.faker.restore_snapshot(stats).await;
            }
        }

        let saved = state.save_state().await;
        assert!(saved.is_ok());

        let restored = AppState::new(&path);
        let loaded = restored.load_saved_state().await;
        assert!(loaded.is_ok());

        let instances = restored.list_instances().await;
        assert_eq!(instances.len(), 1);
        let stats = &instances[0].stats;
        assert!(matches!(stats.state, FakerState::Stopped));
        assert_eq!(stats.tracker_error.as_deref(), Some("Torrent not found on tracker"));
    }

    #[tokio::test]
    async fn final_save_keeps_the_state_before_the_shutdown() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok(), "failed to create tempdir");
        let Ok(temp) = temp else {
            return;
        };
        let path = temp.path().to_string_lossy().to_string();
        let state = AppState::new(&path);

        for (byte, id) in [(21u8, "running"), (22, "paused"), (23, "stopped")] {
            let created =
                state.create_instance(id, torrent_with_hash(byte), FakerConfig::default()).await;
            assert!(created.is_ok());
        }
        // As left by the shutdown: everything stopped, values kept
        {
            let instances = state.instances.read().await;
            for instance in instances.values() {
                let mut stats = instance.faker.stats_snapshot();
                stats.state = FakerState::Stopped;
                stats.uploaded = 4_096;
                stats.elapsed_time = Duration::from_hours(5);
                instance.faker.restore_snapshot(stats).await;
            }
        }

        let before = HashMap::from([
            ("running".to_string(), FakerState::Running),
            ("paused".to_string(), FakerState::Paused),
        ]);
        assert!(state.save_final_state(&before).await.is_ok());
        // A save from a task still finishing must not overwrite it
        assert!(state.save_state().await.is_ok());

        let saved = state.persistence.load().await;
        let saved_state = |id: &str| saved.instances.get(id).map(|instance| instance.state);
        assert!(matches!(saved_state("running"), Some(FakerState::Running)));
        assert!(matches!(saved_state("paused"), Some(FakerState::Paused)));
        assert!(matches!(saved_state("stopped"), Some(FakerState::Stopped)));
        assert_eq!(saved.instances.len(), 3);
        for instance in saved.instances.values() {
            assert_eq!(instance.cumulative_uploaded, 4_096);
            assert_eq!(instance.runtime.as_ref().map(|runtime| runtime.elapsed_secs), Some(18_000));
        }
    }

    #[tokio::test]
    async fn bulk_update_configs_persists_successful_updates() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = temp.unwrap_or_else(|_| panic!("failed to create tempdir"));
        let state = AppState::new(&temp.path().to_string_lossy());

        let created = state.create_instance("bulk", torrent(), FakerConfig::default()).await;
        assert!(created.is_ok());

        let updated = FakerConfig {
            upload_rate: 333.0,
            port: 51413,
            stop_at_ratio: Some(4.0),
            ..FakerConfig::default()
        };

        let (succeeded, failed) =
            state.bulk_update_configs(vec![("bulk".to_string(), serde_json::json!(updated))]).await;

        assert_eq!(succeeded, vec!["bulk".to_string()]);
        assert!(failed.is_empty(), "no config updates should fail");

        let persisted = state.persistence.load().await;
        let saved = persisted.instances.get("bulk");
        assert!(saved.is_some());
        let saved = saved.unwrap_or_else(|| unreachable!());
        assert_eq!(saved.config.upload_rate, updated.upload_rate);
        assert_eq!(saved.config.port, updated.port);
        assert_eq!(saved.config.stop_at_ratio, updated.stop_at_ratio);
    }

    #[tokio::test]
    async fn changes_of_the_page_and_of_the_daemon_add_up() {
        let temp = tempfile::tempdir().expect("tempdir");
        let state = AppState::new(&temp.path().to_string_lossy());
        let config = FakerConfig { upload_rate: 50.0, num_want: 7, ..FakerConfig::default() };
        assert!(state.create_instance("a", torrent(), config).await.is_ok());

        // The page enables the progressive rates, then a daemon rule that read the instance
        // earlier only sends its own change
        let page = serde_json::json!({ "progressive_rates": true, "target_upload_rate": 50 });
        let (_, failed) = state.bulk_update_configs(vec![("a".to_string(), page)]).await;
        assert_eq!(failed, Vec::new());
        let daemon = serde_json::json!({ "upload_rate": 0 });
        assert!(state.change_instance_config("a", &daemon).await.is_ok());
        assert!(state
            .change_instance_config("a", &serde_json::json!({ "port": "x" }))
            .await
            .is_err());

        let config = state.list_instances().await.remove(0).config;
        assert!(config.progressive_rates);
        assert_eq!((config.upload_rate, config.target_upload_rate), (0.0, Some(0.0)));
        assert_eq!(config.num_want, 7);
    }

    #[tokio::test]
    async fn bulk_delete_only_removes_selected_instances_after_reload() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok(), "failed to create tempdir");
        let Ok(temp) = temp else {
            return;
        };
        let path = temp.path().to_string_lossy().to_string();
        let state = AppState::new(&path);

        for i in 0..10u8 {
            let created = state
                .create_instance(
                    &format!("inst-{i}"),
                    torrent_with_hash(i + 1),
                    FakerConfig::default(),
                )
                .await;
            assert!(created.is_ok());
        }

        let ids: Vec<String> = (0..5u8).map(|i| format!("inst-{i}")).collect();
        let (succeeded, failed) = state.delete_instances(&ids, true).await;
        assert_eq!(succeeded.len(), 5, "every selected instance should be deleted");
        assert!(failed.is_empty(), "no delete should fail");

        let restored = AppState::new(&path);
        let loaded = restored.load_saved_state().await;
        assert!(loaded.is_ok());
        assert_eq!(loaded.unwrap_or(0), 5, "only the unselected instances must remain");

        let remaining: BTreeSet<String> =
            restored.list_instances().await.into_iter().map(|inst| inst.id).collect();
        let expected: BTreeSet<String> = (5..10u8).map(|i| format!("inst-{i}")).collect();
        assert_eq!(remaining, expected, "bulk delete must not touch unselected instances");
    }

    /// A tracker that accepts the connections and never answers.
    async fn silent_tracker() -> Result<(String, tokio::task::JoinHandle<()>), std::io::Error> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let announce = format!("http://{}/announce", listener.local_addr()?);
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                // Kept open, without an answer
                tokio::spawn(async move {
                    let _socket = socket;
                    std::future::pending::<()>().await;
                });
            }
        });
        Ok((announce, task))
    }

    #[tokio::test]
    async fn deleting_does_not_wait_for_a_silent_tracker() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp = tempfile::tempdir()?;
        let state = AppState::new(&temp.path().to_string_lossy());
        let (announce, tracker) = silent_tracker().await?;
        for (id, byte) in [("a", 1), ("b", 2), ("c", 3)] {
            let torrent = TorrentInfo { announce: announce.clone(), ..torrent_with_hash(byte) };
            state.create_instance(id, torrent, FakerConfig::default()).await?;
            set_instance_state(&state, id, FakerState::Running).await;
        }

        let deletions = async {
            let (succeeded, failed) =
                state.delete_instances(&["a".to_string(), "b".to_string()], true).await;
            assert_eq!((succeeded.len(), failed.len()), (2, 0));
            state.delete_instance_by_info_hash(&[3; 20]).await
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), deletions).await??;
        assert!(state.list_instances().await.is_empty());
        tracker.abort();
        Ok(())
    }

    #[tokio::test]
    async fn a_finished_instance_is_deleted_without_a_browser(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let state = AppState::new(&temp.path().to_string_lossy());
        for (id, byte) in [("delete", 1), ("stop", 2)] {
            state.create_instance(id, torrent_with_hash(byte), FakerConfig::default()).await?;
            // Chosen after the creation
            let action = if id == "delete" { "delete_instance" } else { "stop_seeding" };
            let changes = serde_json::json!({ "stop_at_seed_time": 0, "post_stop_action": action });
            state.change_instance_config(id, &changes).await?;
            set_instance_state(&state, id, FakerState::Running).await;
            state.update_stats_only(id).await?;
        }

        let left: Vec<String> = state.list_instances().await.into_iter().map(|i| i.id).collect();
        assert_eq!(left, ["stop"]);
        Ok(())
    }

    #[tokio::test]
    async fn the_torrent_file_of_a_finished_instance_goes_with_it() {
        let temp = tempfile::tempdir().expect("tempdir");
        let state = AppState::new(&temp.path().join("data").to_string_lossy());
        let folder = temp.path().join("watch");
        std::fs::create_dir_all(&folder).expect("watch folder");
        for name in ["deleted", "refused", "no_folder", "running"] {
            let data = format!(
                "d8:announce11:http://x/an4:infod6:lengthi1024e4:name{}:{name}\
                 12:piece lengthi1024e6:pieces20:aaaaaaaaaaaaaaaaaaaaee",
                name.len()
            );
            std::fs::write(folder.join(format!("{name}.torrent")), data).expect("torrent");
        }
        let mut config = crate::services::WatchConfig::from_env().0;
        config.watch_dir.clone_from(&folder);
        config.auto_start = false;
        config.enabled = true;
        let mut watch = crate::services::WatchService::new(config, state.clone());
        watch.start().await.expect("watch");
        state.attach_watch(Arc::new(RwLock::new(watch)));

        let outside = temp.path().join("elsewhere");
        for instance in state.list_instances().await {
            let name = instance.torrent.name.clone();
            let mut changes = serde_json::json!({
                "stop_at_seed_time": 0, "post_stop_action": "delete_instance",
                "archive_on_delete": name != "deleted",
            });
            if name == "refused" {
                changes["archive_dir"] = serde_json::json!(outside);
            }
            state.change_instance_config(&instance.id, &changes).await.expect("changed");
            if name != "running" {
                set_instance_state(&state, &instance.id, FakerState::Running).await;
                state.update_stats_only(&instance.id).await.expect("updated");
            }
        }

        // Nothing is lost when the file cannot be archived
        let mut left: Vec<String> =
            state.list_instances().await.into_iter().map(|i| i.torrent.name.clone()).collect();
        left.sort();
        assert_eq!(left, ["no_folder", "refused", "running"]);
        for name in ["deleted", "no_folder", "refused", "running"] {
            assert_eq!(folder.join(format!("{name}.torrent")).exists(), name != "deleted");
        }
        assert!(!outside.exists());
    }

    #[tokio::test]
    async fn the_initial_upload_applies_until_something_is_sent() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().to_string_lossy().to_string();
        let state = AppState::new(&path);
        let config = FakerConfig { completion_percent: 100.0, ..FakerConfig::default() };
        state.create_instance("a", torrent(), config).await.expect("created");
        let change = |value: u64| {
            let state = state.clone();
            async move {
                let changes = serde_json::json!({ "initial_uploaded": value });
                state.change_instance_config("a", &changes).await.expect("changed");
                let stats = state.get_stats("a").await.expect("stats");
                (stats.uploaded, stats.ratio)
            }
        };

        assert_eq!(change(2048).await, (2048, 2.0));
        assert_eq!(change(1024).await, (1024, 1.0));
        state.save_state().await.expect("saved");
        let restored = AppState::new(&path);
        restored.load_saved_state().await.expect("restored");
        assert_eq!(restored.get_stats("a").await.expect("stats").uploaded, 1024);

        // Something was sent: the totals are kept
        let faker = Arc::clone(&state.instances.read().await["a"].faker);
        let mut stats = faker.stats_snapshot();
        stats.uploaded = 5000;
        faker.restore_snapshot(stats).await;
        assert_eq!(change(9000).await.0, 5000);
    }

    #[tokio::test]
    async fn replacing_the_torrent_of_an_instance_stops_the_first_one() {
        let temp = tempfile::tempdir().expect("tempdir");
        let state = AppState::new(&temp.path().to_string_lossy());
        state.create_instance("a", torrent_with_hash(1), FakerConfig::default()).await.expect("a");
        set_instance_state(&state, "a", FakerState::Running).await;
        let first = Arc::clone(&state.instances.read().await["a"].faker);
        state.create_instance("a", torrent_with_hash(2), FakerConfig::default()).await.expect("b");
        for _ in 0..100 {
            if first.state() != FakerState::Running {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the first torrent still runs");
    }

    #[tokio::test]
    async fn the_random_ratio_drawn_is_kept_after_a_restart() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().to_string_lossy().to_string();
        let config = FakerConfig {
            stop_at_ratio: Some(100.0),
            randomize_ratio: true,
            random_ratio_range_percent: 50.0,
            ..FakerConfig::default()
        };
        let state = AppState::new(&path);
        state.create_instance("a", torrent(), config).await.expect("created");
        let drawn = state.get_stats("a").await.expect("stats").effective_stop_at_ratio;
        assert!(drawn.is_some());
        state.save_state().await.expect("saved");

        for _ in 0..2 {
            let restored = AppState::new(&path);
            restored.load_saved_state().await.expect("restored");
            // Any change shows the target that the engine really uses
            let change = |changes: serde_json::Value| {
                let restored = restored.clone();
                async move {
                    restored.change_instance_config("a", &changes).await.expect("changed");
                    restored.get_stats("a").await.expect("stats").effective_stop_at_ratio
                }
            };
            assert_eq!(change(serde_json::json!({ "upload_rate": 12.0 })).await, drawn);
            restored.save_state().await.expect("saved");
            // Another limit draws another target
            let other = change(serde_json::json!({ "stop_at_ratio": 1.0 })).await;
            assert!(other.is_some_and(|ratio| (0.5..=1.5).contains(&ratio)));
        }
    }

    #[tokio::test]
    async fn an_import_is_saved_once_with_its_tags() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().to_string_lossy().to_string();
        let state = AppState::new(&path);
        let tags = vec!["SR".to_string()];

        for i in 0..5u8 {
            let context = InstanceBuildContext::new(
                &format!("inst-{i}"),
                torrent_with_hash(i + 1),
                FakerConfig::default(),
                InstanceSource::Manual,
            );
            assert!(state.import_instance(context, tags.clone()).await.is_ok());
        }
        assert!(!temp.path().join("state.json").exists(), "nothing is written per torrent");

        assert!(state.save_state().await.is_ok());
        let restored = AppState::new(&path);
        assert_eq!(restored.load_saved_state().await.unwrap_or(0), 5);
        assert!(restored.list_instances().await.iter().all(|inst| inst.tags == tags));
    }

    #[tokio::test]
    async fn changes_made_together_are_saved_once_after_the_delay() {
        let temp = tempfile::tempdir().expect("tempdir");
        let state = AppState::new(&temp.path().to_string_lossy());
        for i in 0..5u8 {
            let id = format!("inst-{i}");
            let torrent = torrent_with_hash(i + 1);
            let created =
                state.create_instance_with_event(&id, torrent, FakerConfig::default(), false).await;
            assert!(created.is_ok());
        }
        assert!(!temp.path().join("state.json").exists(), "nothing is written per instance");

        tokio::time::sleep(SAVE_DELAY + Duration::from_millis(500)).await;
        assert_eq!(state.persistence.load().await.instances.len(), 5);
        assert!(!state.save_scheduled.load(Ordering::Acquire), "a next change is saved too");
    }

    #[tokio::test]
    async fn a_save_never_overwrites_the_final_one() {
        let temp = tempfile::tempdir().expect("tempdir");
        let state = AppState::new(&temp.path().to_string_lossy());
        assert!(state.create_instance("a", torrent(), FakerConfig::default()).await.is_ok());

        // The final save is asked, then a late one, while another save is running
        let running = state.save_lock.lock().await;
        let (last, late) = (state.clone(), state.clone());
        let before = HashMap::from([("a".to_string(), FakerState::Running)]);
        let last = tokio::spawn(async move { last.save_final_state(&before).await });
        tokio::task::yield_now().await;
        let late = tokio::spawn(async move { late.save_state().await });
        tokio::task::yield_now().await;
        drop(running);
        assert!(last.await.is_ok_and(|saved| saved.is_ok()));
        assert!(late.await.is_ok_and(|saved| saved.is_ok()));
        assert_eq!(state.persistence.load().await.instances["a"].state, FakerState::Running);
    }

    #[tokio::test]
    async fn proxy_settings_round_trip_through_saved_state() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = temp.unwrap_or_else(|_| unreachable!());
        let dir = temp.path().to_string_lossy().to_string();

        let state = AppState::new(&dir);
        let settings = ProxySettings {
            enabled: true,
            url: "socks5h://127.0.0.1:1080".to_string(),
            ..ProxySettings::default()
        };
        assert!(state.set_proxy_settings(settings.clone()).await.is_ok());

        let restored = AppState::new(&dir);
        assert!(restored.load_saved_state().await.is_ok());
        assert_eq!(restored.proxy_settings().await, settings);
    }

    #[tokio::test]
    async fn set_proxy_settings_rejects_unsupported_scheme() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let temp = temp.unwrap_or_else(|_| unreachable!());
        let state = AppState::new(&temp.path().to_string_lossy());

        let invalid = ProxySettings {
            enabled: true,
            url: "ftp://proxy:21".to_string(),
            ..ProxySettings::default()
        };
        assert!(state.set_proxy_settings(invalid).await.is_err());
        assert_eq!(state.proxy_settings().await, ProxySettings::default());
    }

    #[tokio::test]
    async fn the_default_preset_following_the_latest_version_is_resolved() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let Ok(temp) = temp else {
            return;
        };
        let state = AppState::new(&temp.path().to_string_lossy());
        let client = rustatio_core::ClientType::default();
        let versions = client.definition().versions;
        let oldest = versions.last().cloned();
        let preset = |follow| DefaultPreset {
            id: "p".to_string(),
            name: "p".to_string(),
            settings: PresetSettings {
                selected_client: Some(client.clone()),
                selected_client_version: oldest.clone(),
                use_latest_client_version: Some(follow),
                ..PresetSettings::default()
            },
        };

        assert!(state.set_default_preset(Some(preset(true))).await.is_ok());
        let latest = versions
            .iter()
            .max_by_key(|v| v.split('.').filter_map(|p| p.parse::<u64>().ok()).collect::<Vec<_>>())
            .cloned();
        assert_eq!(state.get_effective_default_config().await.client_version, latest);

        assert!(state.set_default_preset(Some(preset(false))).await.is_ok());
        assert_eq!(state.get_effective_default_config().await.client_version, oldest);
    }

    #[tokio::test]
    async fn the_default_preset_without_client_follows_the_default_client() {
        let temp = tempfile::tempdir();
        assert!(temp.is_ok());
        let Ok(temp) = temp else {
            return;
        };
        let state = AppState::new(&temp.path().to_string_lossy());
        let preset = DefaultPreset {
            id: "p".to_string(),
            name: "p".to_string(),
            settings: PresetSettings {
                port: Some(1234),
                upload_rate: Some(77.0),
                ..PresetSettings::default()
            },
        };
        assert!(state.set_default_preset(Some(preset)).await.is_ok());

        // The default client changes after the preset was chosen
        let mut transmission = rustatio_core::client_definitions()
            .into_iter()
            .find(|definition| definition.id == "transmission");
        assert!(transmission.is_some());
        let Some(mut transmission) = transmission.take() else {
            return;
        };
        transmission.is_default = true;
        let version = transmission.versions.last().cloned().unwrap_or_default();
        transmission.default_version.clone_from(&version);
        assert!(rustatio_core::upsert_client_definition(transmission.clone()).is_ok());

        let config = state.get_effective_default_config().await;
        assert_eq!(config.client_type.id(), "transmission");
        assert_eq!(config.client_version, Some(version));
        assert_eq!(config.port, 1234);
        assert_eq!(config.upload_rate, 77.0);
    }
}
