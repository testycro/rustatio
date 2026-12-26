use crate::protocol::{
    AnnounceRequest, AnnounceResponse, TrackerClient, TrackerError, TrackerEvent,
};
use crate::torrent::{
    client_definition, default_client_definition, ClientConfig, ClientType, TorrentInfo,
};
use crate::{log_debug, log_info, log_trace, log_warn};
#[cfg(not(target_arch = "wasm32"))]
use crate::{peer_listener::handle_is_connectable, protocol::peer_id_to_array};
use instant::Instant;
use rand::RngExt;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::{watch, Mutex};

#[cfg(target_arch = "wasm32")]
use js_sys;

#[derive(Debug, Error)]
pub enum FakerError {
    #[error("Tracker error: {0}")]
    TrackerError(#[from] TrackerError),
    #[error("Invalid state: {0}")]
    InvalidState(String),
    #[error("Configuration error: {0}")]
    ConfigError(String),
}

pub type Result<T> = std::result::Result<T, FakerError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FakerConfig {
    /// Upload rate in KB/s
    pub upload_rate: f64,

    /// Download rate in KB/s
    pub download_rate: f64,

    /// Port to announce
    pub port: u16,

    /// Sync announced port from the VPN forwarded port when available
    #[serde(default)]
    pub vpn_port_sync: bool,

    /// Client to emulate
    pub client_type: ClientType,

    /// Client version (optional, uses default if None)
    pub client_version: Option<String>,

    /// Initial uploaded amount in bytes
    pub initial_uploaded: u64,

    /// Initial downloaded amount in bytes
    pub initial_downloaded: u64,

    /// Initial elapsed (seed) time in seconds, restored from previous sessions
    #[serde(default)]
    pub initial_elapsed_secs: u64,

    /// Percentage already downloaded (0-100)
    pub completion_percent: f64,

    /// Number of peers to request
    pub num_want: u32,

    /// Enable randomization of rates
    #[serde(default = "default_randomize_rates")]
    pub randomize_rates: bool,

    /// Randomization range percentage (e.g., 20 means ±20%)
    #[serde(default = "default_random_range")]
    pub random_range_percent: f64,

    /// Enable randomization of the stop ratio target
    #[serde(default)]
    pub randomize_ratio: bool,

    /// Randomization range percentage for ratio (e.g., 10 means ±10%)
    #[serde(default = "default_random_ratio_range")]
    pub random_ratio_range_percent: f64,

    // Stop conditions
    /// Stop when ratio reaches this value (optional)
    pub stop_at_ratio: Option<f64>,

    /// Pre-computed effective ratio from frontend preview (skips re-randomization if provided)
    #[serde(default)]
    pub effective_stop_at_ratio: Option<f64>,

    /// Stop after uploading this many bytes (optional)
    pub stop_at_uploaded: Option<u64>,

    /// Stop after downloading this many bytes (optional)
    pub stop_at_downloaded: Option<u64>,

    /// Stop after seeding for this many seconds (optional)
    pub stop_at_seed_time: Option<u64>,

    /// Idle (0 KB/s upload) when there are no leechers - stays connected for bonus points (optional, default false)
    #[serde(default)]
    pub idle_when_no_leechers: bool,

    /// Idle (0 KB/s download) when there are no seeders - stays connected for bonus points (optional, default false)
    #[serde(default)]
    pub idle_when_no_seeders: bool,

    /// Interval in seconds between scrape requests for peer count updates (default: 60)
    #[serde(default = "default_scrape_interval")]
    pub scrape_interval: u64,

    /// Interval in seconds between scheduler stats updates (default: 5)
    #[serde(default = "default_update_interval_seconds")]
    pub update_interval_seconds: u64,

    // Progressive rate adjustment
    /// Enable progressive rate adjustment
    #[serde(default)]
    pub progressive_rates: bool,

    /// Target upload rate to reach (KB/s)
    pub target_upload_rate: Option<f64>,

    /// Target download rate to reach (KB/s)
    pub target_download_rate: Option<f64>,

    /// Time in seconds to reach target rates
    #[serde(default = "default_progressive_duration")]
    pub progressive_duration: u64,

    /// What to do when stop conditions are met
    #[serde(default)]
    pub post_stop_action: PostStopAction,

    /// When the limit deletes the instance: move its torrent file from the watch folder to
    /// `archive_dir` instead of deleting it
    #[serde(default)]
    pub archive_on_delete: bool,

    /// Absolute folder, outside the watch folder, for `archive_on_delete`
    #[serde(default)]
    pub archive_dir: Option<String>,

    /// What to do when the tracker returns an error (default: keep running and retry)
    #[serde(default)]
    pub tracker_error_action: TrackerErrorAction,
}

/// UI-friendly preset settings format (matches frontend)
/// Uses human-readable units (GB, hours) and enabled flags for optional fields
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PresetSettings {
    pub upload_rate: Option<f64>,
    pub download_rate: Option<f64>,
    pub port: Option<u16>,
    pub vpn_port_sync: Option<bool>,
    pub selected_client: Option<ClientType>,
    pub selected_client_version: Option<String>,
    /// Follow the latest saved version of the client instead of `selected_client_version`
    /// (resolved by the interface when the preset is applied). Kept so that saved presets
    /// remember the choice.
    pub use_latest_client_version: Option<bool>,
    pub completion_percent: Option<f64>,
    pub randomize_rates: Option<bool>,
    pub random_range_percent: Option<f64>,
    pub randomize_ratio: Option<bool>,
    pub random_ratio_range_percent: Option<f64>,
    // Stop conditions with enabled flags
    pub stop_at_ratio_enabled: Option<bool>,
    pub stop_at_ratio: Option<f64>,
    pub stop_at_uploaded_enabled: Option<bool>,
    // The interface writes "GB" (camelCase alone would give "Gb", silently dropped); files saved
    // with the old name are still read
    #[serde(rename = "stopAtUploadedGB", alias = "stopAtUploadedGb")]
    pub stop_at_uploaded_gb: Option<f64>,
    pub stop_at_downloaded_enabled: Option<bool>,
    #[serde(rename = "stopAtDownloadedGB", alias = "stopAtDownloadedGb")]
    pub stop_at_downloaded_gb: Option<f64>,
    pub stop_at_seed_time_enabled: Option<bool>,
    pub stop_at_seed_time_hours: Option<f64>,
    pub idle_when_no_leechers: Option<bool>,
    pub idle_when_no_seeders: Option<bool>,
    pub update_interval_seconds: Option<u64>,
    /// Seconds between scrapes. Written by the interface; it was not part of this struct, so
    /// presets saved by the server lost it. A float, so that a decimal value never makes the
    /// whole preset unreadable.
    pub scrape_interval: Option<f64>,
    pub post_stop_action: Option<String>,
    pub archive_on_delete: Option<bool>,
    pub archive_dir: Option<String>,
    /// "retry" (default) or "stop"
    pub tracker_error_action: Option<String>,
    // Progressive rates
    pub progressive_rates_enabled: Option<bool>,
    pub target_upload_rate: Option<f64>,
    pub target_download_rate: Option<f64>,
    pub progressive_duration_hours: Option<f64>,
}

/// Client, version and port of a new instance:
/// - client and version: the client chosen in the preset with its version (the newest one unless
///   the preset pins a version that still exists); no client in the preset (or one that was
///   deleted): the default client and its default version, whatever the preset says about the
///   version;
/// - port: the port of the preset, else the port of that client, else 6881.
pub fn resolve_preset_client(p: &PresetSettings) -> (ClientType, Option<String>, u16) {
    let chosen = p.selected_client.as_ref().and_then(|client| client_definition(client.id()));
    let Some(definition) = chosen else {
        let (client, version, client_port) = default_client_settings();
        return (client, version, p.port.unwrap_or(client_port));
    };
    let pinned = p
        .selected_client_version
        .as_ref()
        .filter(|version| definition.versions.contains(version))
        .filter(|_| p.use_latest_client_version == Some(false));
    let version = pinned.cloned().or_else(|| newest_version(&definition.versions));
    let port = p.port.or(definition.default_port).unwrap_or(DEFAULT_PORT);
    (ClientType::new(definition.id), version, port)
}

/// Port used when neither the preset nor the client gives one.
const DEFAULT_PORT: u16 = 6881;

/// Default client, its default version (when it still lists it) and its port.
fn default_client_settings() -> (ClientType, Option<String>, u16) {
    let definition = default_client_definition();
    let version = if definition.versions.contains(&definition.default_version) {
        Some(definition.default_version.clone())
    } else {
        definition.versions.first().cloned()
    };
    let port = definition.default_port.unwrap_or(DEFAULT_PORT);
    (ClientType::new(definition.id), version, port)
}

/// Newest version of a list, whatever its order (same comparison as the interface).
fn newest_version(versions: &[String]) -> Option<String> {
    let parts = |version: &str| -> Vec<u64> {
        version.split(|c: char| !c.is_ascii_digit()).filter_map(|part| part.parse().ok()).collect()
    };
    versions.iter().max_by_key(|version| parts(version)).cloned()
}

impl FakerConfig {
    /// The same settings with the client, version and port of the default client: what a new
    /// instance gets when no preset chooses a client.
    #[must_use]
    pub fn with_default_client(mut self) -> Self {
        (self.client_type, self.client_version, self.port) = default_client_settings();
        self
    }
}

impl From<PresetSettings> for FakerConfig {
    fn from(p: PresetSettings) -> Self {
        let (client_type, client_version, port) = resolve_preset_client(&p);
        let stop_at_ratio =
            if p.stop_at_ratio_enabled.unwrap_or(false) { p.stop_at_ratio } else { None };

        let stop_at_uploaded = if p.stop_at_uploaded_enabled.unwrap_or(false) {
            p.stop_at_uploaded_gb.map(|gb| (gb * 1024.0 * 1024.0 * 1024.0) as u64)
        } else {
            None
        };

        let stop_at_downloaded = if p.stop_at_downloaded_enabled.unwrap_or(false) {
            p.stop_at_downloaded_gb.map(|gb| (gb * 1024.0 * 1024.0 * 1024.0) as u64)
        } else {
            None
        };

        let stop_at_seed_time = if p.stop_at_seed_time_enabled.unwrap_or(false) {
            p.stop_at_seed_time_hours.map(|h| (h * 3600.0) as u64)
        } else {
            None
        };

        Self {
            upload_rate: p.upload_rate.unwrap_or(50.0),
            download_rate: p.download_rate.unwrap_or(100.0),
            port,
            vpn_port_sync: p.vpn_port_sync.unwrap_or(false),
            client_type,
            client_version,
            initial_uploaded: 0,
            initial_downloaded: 0,
            initial_elapsed_secs: 0,
            completion_percent: p.completion_percent.unwrap_or(100.0),
            num_want: 50,
            randomize_rates: p.randomize_rates.unwrap_or(true),
            random_range_percent: p.random_range_percent.unwrap_or(20.0),
            randomize_ratio: p.randomize_ratio.unwrap_or(false),
            random_ratio_range_percent: p.random_ratio_range_percent.unwrap_or(10.0),
            stop_at_ratio,
            effective_stop_at_ratio: None,
            stop_at_uploaded,
            stop_at_downloaded,
            stop_at_seed_time,
            idle_when_no_leechers: p.idle_when_no_leechers.unwrap_or(false),
            idle_when_no_seeders: p.idle_when_no_seeders.unwrap_or(false),
            scrape_interval: p
                .scrape_interval
                .filter(|seconds| seconds.is_finite() && *seconds >= 1.0)
                .map_or_else(default_scrape_interval, |seconds| seconds as u64),
            update_interval_seconds: p.update_interval_seconds.unwrap_or(5),
            post_stop_action: match p.post_stop_action.as_deref() {
                Some("stop_seeding") => PostStopAction::StopSeeding,
                Some("delete_instance") => PostStopAction::DeleteInstance,
                _ => PostStopAction::Idle,
            },
            archive_on_delete: p.archive_on_delete.unwrap_or(false),
            archive_dir: p.archive_dir,
            tracker_error_action: match p.tracker_error_action.as_deref() {
                Some("stop") => TrackerErrorAction::Stop,
                _ => TrackerErrorAction::Retry,
            },
            progressive_rates: p.progressive_rates_enabled.unwrap_or(false),
            target_upload_rate: p.target_upload_rate,
            target_download_rate: p.target_download_rate,
            progressive_duration: (p.progressive_duration_hours.unwrap_or(1.0) * 3600.0) as u64,
        }
    }
}

const fn default_randomize_rates() -> bool {
    true
}

const fn default_progressive_duration() -> u64 {
    3600 // 1 hour
}

const fn default_random_range() -> f64 {
    20.0
}

const fn default_random_ratio_range() -> f64 {
    10.0
}

const fn default_scrape_interval() -> u64 {
    60 // 60 seconds
}

const fn default_update_interval_seconds() -> u64 {
    5
}

impl FakerConfig {
    /// This configuration with only the given fields replaced (a full configuration replaces
    /// everything). Whoever changes one setting thus never writes back an old copy of the others.
    ///
    /// # Errors
    /// When a field does not have the right type.
    pub fn with_changes(&self, changes: &serde_json::Value) -> serde_json::Result<Self> {
        let mut merged = serde_json::to_value(self)?;
        if let (Some(fields), Some(changes)) = (merged.as_object_mut(), changes.as_object()) {
            let changed = |key: &str| changes.contains_key(key);
            for (key, value) in changes {
                fields.insert(key.clone(), value.clone());
            }
            // With progressive rates a torrent ends on the target, not on the configured rate:
            // the target follows, otherwise the change of the rate would be undone
            if fields.get("progressive_rates").and_then(serde_json::Value::as_bool) == Some(true) {
                for (rate, target) in [
                    ("upload_rate", "target_upload_rate"),
                    ("download_rate", "target_download_rate"),
                ] {
                    if let (Some(value), false) = (changes.get(rate), changed(target)) {
                        fields.insert(target.to_string(), value.clone());
                    }
                }
            }
            // The precomputed ratio belongs to the previous settings
            if !changed("effective_stop_at_ratio")
                && ["stop_at_ratio", "randomize_ratio", "random_ratio_range_percent"]
                    .into_iter()
                    .any(changed)
            {
                fields.insert("effective_stop_at_ratio".to_string(), serde_json::Value::Null);
            }
        }
        serde_json::from_value(merged)
    }
}

impl Default for FakerConfig {
    fn default() -> Self {
        Self {
            upload_rate: 50.0,    // 50 KB/s
            download_rate: 100.0, // 100 KB/s
            port: 6881,
            vpn_port_sync: false,
            client_type: ClientType::default(),
            client_version: None,
            initial_uploaded: 0,
            initial_downloaded: 0,
            initial_elapsed_secs: 0,
            completion_percent: 0.0,
            num_want: 50,
            randomize_rates: true,
            random_range_percent: 20.0,
            randomize_ratio: false,
            random_ratio_range_percent: 10.0,
            stop_at_ratio: None,
            effective_stop_at_ratio: None,
            stop_at_uploaded: None,
            stop_at_downloaded: None,
            stop_at_seed_time: None,
            idle_when_no_leechers: false,
            idle_when_no_seeders: false,
            scrape_interval: 60,
            update_interval_seconds: 5,
            progressive_rates: false,
            target_upload_rate: None,
            target_download_rate: None,
            progressive_duration: 3600,
            post_stop_action: PostStopAction::Idle,
            archive_on_delete: false,
            archive_dir: None,
            tracker_error_action: TrackerErrorAction::Retry,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostStopAction {
    #[default]
    Idle,
    StopSeeding,
    DeleteInstance,
}

/// Behaviour when the tracker returns an error (announce or scrape)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackerErrorAction {
    /// The faker keeps running (seed time keeps counting, rates at 0) and re-announces every
    /// 30s until the tracker answers again, whatever the error
    #[default]
    Retry,
    /// Original behaviour: the faker is stopped. "Tracker unavailable" is recovered
    /// automatically with a growing delay (30s, 60s, 120s, then every 5 min); "Torrent not found
    /// on tracker" stays stopped until restarted by hand
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FakerState {
    Idle,
    Starting,
    Running,
    Stopping,
    Paused,
    Stopped,
}

/// Number of points kept in each stats history (graphs)
const HISTORY_LEN: usize = 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FakerStats {
    // === CUMULATIVE STATS (lifetime totals for display) ===
    pub uploaded: u64,   // Total uploaded across all sessions
    pub downloaded: u64, // Total downloaded across all sessions
    pub ratio: f64,      // Cumulative ratio: uploaded / torrent_size

    // === TORRENT STATE ===
    pub left: u64,               // Bytes left to download for THIS torrent
    pub torrent_completion: f64, // 0-100% of torrent downloaded
    pub seeders: i64,            // Seeders from tracker
    pub leechers: i64,           // Leechers from tracker
    pub state: FakerState,

    // === IDLE STATE ===
    pub is_idling: bool,               // True when idling due to no peers
    pub idling_reason: Option<String>, // "no_leechers" or "no_seeders"

    // === TRACKER STATE ===
    #[serde(default)]
    pub tracker_error: Option<String>,
    #[serde(default)]
    pub tracker_retry_attempt: u32,
    #[serde(default)]
    pub tracker_retry_at_ms: Option<u64>,

    // === SESSION STATS (current session only) ===
    pub session_uploaded: u64,   // Uploaded in current session
    pub session_downloaded: u64, // Downloaded in current session
    pub session_ratio: f64,      // Session ratio: session_uploaded / what the torrent has
    #[serde(default)]
    pub session_time: Duration, // Seed time since the last start
    pub elapsed_time: Duration,  // Cumulative seed time (kept across stop/start and restarts)

    // === RATES ===
    pub current_upload_rate: f64,   // Current upload rate KB/s
    pub current_download_rate: f64, // Current download rate KB/s
    pub average_upload_rate: f64,   // Average upload rate KB/s (session)
    pub average_download_rate: f64, // Average download rate KB/s (session)

    // === PROGRESS (session-based for stop conditions) ===
    pub upload_progress: f64,    // 0-100% toward stop_at_uploaded
    pub download_progress: f64,  // 0-100% toward stop_at_downloaded
    pub ratio_progress: f64,     // 0-100% toward stop_at_ratio
    pub seed_time_progress: f64, // 0-100% toward stop_at_seed_time

    // === EFFECTIVE TARGETS (after randomization) ===
    pub effective_stop_at_ratio: Option<f64>, // Actual ratio target used by backend (after randomization)

    // === ETA ===
    pub eta_ratio: Option<Duration>,
    pub eta_uploaded: Option<Duration>,
    pub eta_seed_time: Option<Duration>,
    pub eta_download_completion: Option<Duration>,

    // === HISTORY (for graphs) ===
    pub upload_rate_history: Vec<f64>,
    pub download_rate_history: Vec<f64>,
    pub ratio_history: Vec<f64>,
    pub history_timestamps: Vec<u64>, // Unix timestamps in milliseconds

    // === STOP CONDITION STATE ===
    #[serde(default)]
    pub stop_condition_met: bool,
    #[serde(default)]
    pub post_stop_action: PostStopAction,

    // === INTERNAL ===
    #[serde(skip)]
    pub last_announce: Option<Instant>,
    #[serde(skip)]
    pub next_announce: Option<Instant>,
    pub announce_count: u32,
}

impl FakerStats {
    /// Overall progress (0-100) shown in list views.
    ///
    /// - Still downloading: download completion of the torrent.
    /// - Seeding with stop conditions: the highest progress among the *enabled*
    ///   conditions, i.e. the one that will be reached first.
    /// - Seeding with no stop condition: 100.
    ///
    /// Disabled conditions are ignored (their `*_progress` is 0.0, which would
    /// be indistinguishable from an enabled condition that has just started).
    #[must_use]
    pub fn overall_progress(&self, config: &FakerConfig) -> f64 {
        if self.torrent_completion < 100.0 {
            return self.torrent_completion.clamp(0.0, 100.0);
        }

        [
            config.stop_at_uploaded.map(|_| self.upload_progress),
            config.stop_at_downloaded.map(|_| self.download_progress),
            config.stop_at_ratio.map(|_| self.ratio_progress),
            config.stop_at_seed_time.map(|_| self.seed_time_progress),
        ]
        .into_iter()
        .flatten()
        .reduce(f64::max)
        .unwrap_or(100.0)
        .clamp(0.0, 100.0)
    }
}

pub struct RatioFaker {
    torrent: Arc<TorrentInfo>,
    config: FakerConfig,
    tracker_client: Arc<TrackerClient>,

    // Runtime state
    stats: FakerStats,

    // Session data
    peer_id: String,
    key: String,
    tracker_id: Option<String>,

    // Timing
    start_time: Instant,
    elapsed_offset: Duration,
    last_update: Instant,
    session_base: Duration,
    announce_interval: Duration,

    // Scrape
    last_scrape: Instant,
    /// After an error, no scrape until then.
    scrape_retry_at: Option<Instant>,

    /// Stop ratio and random range the current target was drawn from.
    stop_ratio_base: Option<(f64, f64)>,

    /// Bumped by every start/stop/pause/resume. A tracker answer that comes back after the
    /// session changed is stale and must be ignored.
    epoch: u64,

    /// Restored running session whose first announce is queued (see `mark_pending_start`).
    restore_pending: bool,

    /// Peers of the last tracker answer, for the peer exchange.
    known_peers: Vec<SocketAddr>,
    /// The same for the other trackers of the list, by URL (see `all_trackers`).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    extra_peers: Vec<(String, Vec<SocketAddr>)>,
}

#[derive(Debug, Clone, Copy)]
struct UpdateOutcome {
    completed: bool,
    stop: bool,
    scrape_due: bool,
    announce_due: bool,
}

struct TickInputs {
    elapsed: Duration,
    elapsed_secs: u64,
    left: u64,
    seeders: i64,
    leechers: i64,
    announce_count: u32,
    torrent_size: u64,
    start_time: Instant,
    elapsed_offset: Duration,
    session_base: Duration,
    config: FakerConfig,
}

/// Re-announce delay while the faker keeps running ([`TrackerErrorAction::Retry`])
const TRACKER_RETRY_SCHEDULE_SECS: [u64; 1] = [30];
/// Recovery delays of a faker stopped by a tracker error ([`TrackerErrorAction::Stop`])
const TRACKER_RECOVERY_SCHEDULE_SECS: [u64; 4] = [30, 60, 120, 300];

struct AnnouncePlan {
    tracker_client: Arc<TrackerClient>,
    tracker_url: String,
    request: AnnounceRequest,
}

impl AnnouncePlan {
    async fn execute(&self) -> Result<AnnounceResponse> {
        #[cfg(not(target_arch = "wasm32"))]
        let _slot = crate::tracker_gate::acquire(&self.tracker_url).await;
        self.tracker_client
            .announce(&self.tracker_url, &self.request)
            .await
            .map_err(FakerError::from)
    }
}

struct ScrapePlan {
    tracker_client: Arc<TrackerClient>,
    tracker_url: String,
    info_hash: [u8; 20],
}

impl ScrapePlan {
    async fn execute(&self) -> Result<crate::protocol::ScrapeResponse> {
        #[cfg(not(target_arch = "wasm32"))]
        let _slot = crate::tracker_gate::acquire(&self.tracker_url).await;
        self.tracker_client
            .scrape(&self.tracker_url, &self.info_hash)
            .await
            .map_err(FakerError::from)
    }
}

/// Time without scrape after an error.
const SCRAPE_RETRY_DELAY: Duration = Duration::from_mins(30);

/// Announce interval used when the tracker does not give a usable one.
const DEFAULT_ANNOUNCE_INTERVAL: Duration = Duration::from_mins(30);
/// Bounds of the interval asked by a tracker, in seconds.
const MIN_ANNOUNCE_SECS: u64 = 60;
const MAX_ANNOUNCE_SECS: u64 = 24 * 3600;

/// Ratio of what was sent over what the torrent has: the bytes complete at the start plus those
/// downloaded since, so its whole size once it is complete.
fn ratio(uploaded: u64, completed: u64) -> f64 {
    if completed > 0 {
        uploaded as f64 / completed as f64
    } else {
        0.0
    }
}

/// Seconds left before a target ratio at these rates (bytes/s). While the torrent downloads, what
/// it has grows too: the target may only be reached once the download is over, or never when it
/// does not move.
fn secs_to_ratio(target: f64, stats: &FakerStats, size: u64, up: f64, down: f64) -> Option<f64> {
    let uploaded = stats.uploaded as f64;
    let left = stats.left as f64;
    let completed = size as f64 - left;
    if up <= 0.0 || size == 0 {
        return None;
    }
    if left > 0.0 {
        let gain = target.mul_add(-down, up);
        let secs = target.mul_add(completed, -uploaded) / gain;
        if gain > 0.0 && (down <= 0.0 || secs <= left / down) {
            return Some(secs.max(0.0));
        }
    }
    Some((target.mul_add(size as f64, -uploaded) / up).max(0.0))
}

/// Delay before the next announce, from the `interval` of a tracker. The value comes from outside:
/// a negative or huge one must not overflow the clock, nor a tiny one flood the tracker.
fn announce_interval(seconds: i64) -> Duration {
    match u64::try_from(seconds) {
        Ok(secs) if secs > 0 => {
            Duration::from_secs(secs.clamp(MIN_ANNOUNCE_SECS, MAX_ANNOUNCE_SECS))
        }
        _ => DEFAULT_ANNOUNCE_INTERVAL,
    }
}

impl RatioFaker {
    fn current_timestamp_millis() -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::time::{SystemTime, UNIX_EPOCH};
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
        }
        #[cfg(target_arch = "wasm32")]
        {
            js_sys::Date::now() as u64
        }
    }

    fn tracker_error_is_retryable(message: &str) -> bool {
        message == "Tracker unavailable"
    }

    fn tracker_retry_delay_secs(action: TrackerErrorAction, attempt: u32) -> u64 {
        let schedule: &[u64] = match action {
            TrackerErrorAction::Retry => &TRACKER_RETRY_SCHEDULE_SECS,
            TrackerErrorAction::Stop => &TRACKER_RECOVERY_SCHEDULE_SECS,
        };
        let idx = attempt.saturating_sub(1) as usize;
        schedule.get(idx).copied().unwrap_or_else(|| *schedule.last().unwrap_or(&30))
    }

    fn arm_tracker_retry(&mut self) {
        self.stats.tracker_retry_attempt = self.stats.tracker_retry_attempt.saturating_add(1);
        let delay_secs = Self::tracker_retry_delay_secs(
            self.config.tracker_error_action,
            self.stats.tracker_retry_attempt,
        );
        self.stats.tracker_retry_at_ms =
            Some(Self::current_timestamp_millis().saturating_add(delay_secs.saturating_mul(1000)));
    }

    const fn clear_tracker_retry(&mut self) {
        self.stats.tracker_retry_attempt = 0;
        self.stats.tracker_retry_at_ms = None;
    }

    fn seed_tracker_retry_if_needed(&mut self) {
        if self.stats.tracker_retry_at_ms.is_none()
            && self.stats.tracker_error.as_deref().is_some_and(Self::tracker_error_is_retryable)
        {
            self.arm_tracker_retry();
        }
    }

    fn tracker_retry_due(&self, now_ms: u64) -> bool {
        self.stats.tracker_retry_at_ms.is_some_and(|retry_at_ms| now_ms >= retry_at_ms)
    }

    fn tracker_error_message(error: &TrackerError) -> String {
        let message = match error {
            TrackerError::TrackerFailure(reason) | TrackerError::InvalidResponse(reason) => {
                if Self::is_missing_torrent_message(reason) {
                    "Torrent not found on tracker"
                } else {
                    "Tracker unavailable"
                }
            }
            TrackerError::HttpError(_)
            | TrackerError::BencodeError(_)
            | TrackerError::UrlError(_) => "Tracker unavailable",
        };

        message.to_string()
    }

    fn is_missing_torrent_message(message: &str) -> bool {
        let message = message.to_ascii_lowercase();
        message.contains("torrent not found")
            || message.contains("not registered")
            || message.contains("unregistered torrent")
            || message.contains("unknown torrent")
            || message.contains("torrent deleted")
            || message.contains("torrent does not exist")
    }

    fn mark_tracker_degraded(&mut self, message: &str) {
        self.stats.tracker_error = Some(message.to_string());
        self.arm_tracker_retry();

        let delay_secs = Self::tracker_retry_delay_secs(
            self.config.tracker_error_action,
            self.stats.tracker_retry_attempt,
        );
        self.stats.next_announce = Some(Instant::now() + Duration::from_secs(delay_secs));
        self.stats.is_idling = false;
        self.stats.idling_reason = None;
        self.stats.current_upload_rate = 0.0;
        self.stats.current_download_rate = 0.0;
        log_warn!(
            "Tracker issue ({}): faker keeps running, announce retry #{} in {}s",
            message,
            self.stats.tracker_retry_attempt,
            delay_secs
        );
    }

    /// Original behaviour ([`TrackerErrorAction::Stop`]): the faker is stopped. A retryable error
    /// arms an automatic recovery (see `recover_tracker`), the others need a manual restart.
    fn mark_tracker_invalid(&mut self, message: &str) {
        self.stats.tracker_error = Some(message.to_string());
        if Self::tracker_error_is_retryable(message) {
            self.arm_tracker_retry();
        } else {
            self.clear_tracker_retry();
        }
        self.stats.state = FakerState::Stopped;
        self.stats.is_idling = false;
        self.stats.idling_reason = None;
        self.stats.current_upload_rate = 0.0;
        self.stats.current_download_rate = 0.0;
        self.stats.next_announce = None;
        self.stats.last_announce = None;
        log_warn!("Stopping faker because tracker issue requires attention: {}", message);
    }

    fn apply_tracker_error(&mut self, error: &FakerError) {
        if let FakerError::TrackerError(tracker_error) = error {
            let message = Self::tracker_error_message(tracker_error);
            match self.config.tracker_error_action {
                TrackerErrorAction::Retry => {
                    log_warn!("Tracker issue requires attention: {}", message);
                    self.mark_tracker_degraded(&message);
                }
                TrackerErrorAction::Stop => self.mark_tracker_invalid(&message),
            }
        }
    }

    fn clear_tracker_error(&mut self) {
        self.stats.tracker_error = None;
        self.clear_tracker_retry();
    }

    fn stop_ratio_base(config: &FakerConfig) -> Option<(f64, f64)> {
        config
            .stop_at_ratio
            .filter(|_| config.randomize_ratio)
            .map(|ratio| (ratio, config.random_ratio_range_percent))
    }

    fn resolve_stop_ratio(config: &mut FakerConfig) {
        if config.randomize_ratio {
            if let Some(base_ratio) = config.stop_at_ratio {
                let effective = if let Some(precomputed) = config.effective_stop_at_ratio {
                    log_info!(
                        "Using pre-computed stop ratio: base={:.4}, effective={:.4}",
                        base_ratio,
                        precomputed
                    );
                    precomputed
                } else {
                    let range = config.random_ratio_range_percent.clamp(0.0, 100.0) / 100.0;
                    let mut rng = rand::rng();
                    let variation: f64 = rng.random::<f64>().mul_add(2.0, -1.0).mul_add(range, 1.0);
                    let computed = (base_ratio * variation * 10000.0).round() / 10000.0;
                    log_info!(
                        "Randomized stop ratio: base={:.4}, range=±{:.0}%, effective={:.4}",
                        base_ratio,
                        config.random_ratio_range_percent,
                        computed
                    );
                    computed
                };
                config.stop_at_ratio = Some(effective);
            }
        }
    }

    /// Create a new `RatioFaker`.
    ///
    /// * `torrent` — shared torrent metadata (`Arc` avoids duplicating large data per instance).
    /// * `config` — faker configuration (rates, stop conditions, etc.).
    /// * `http_client` — if `Some`, reuses the provided `reqwest::Client`.
    pub fn new(
        torrent: Arc<TorrentInfo>,
        config: FakerConfig,
        http_client: Option<reqwest::Client>,
    ) -> Result<Self> {
        log_debug!(
            "Creating RatioFaker for '{}' (size: {} bytes)",
            torrent.name,
            torrent.total_size
        );
        log_trace!(
            "Config: upload_rate={} KB/s, download_rate={} KB/s, client={:?}",
            config.upload_rate,
            config.download_rate,
            config.client_type
        );

        // Create client configuration
        let client_config = ClientConfig::get(&config.client_type, config.client_version.clone());

        // Generate session identifiers
        let peer_id = client_config.generate_peer_id();
        let key = ClientConfig::generate_key();

        log_trace!("Generated peer_id: {}, key: {}", peer_id, key);

        // Create tracker client
        let tracker_client = TrackerClient::new(client_config, http_client)
            .map_err(|e| FakerError::ConfigError(e.to_string()))?;

        let mut config = config;
        let stop_ratio_base = Self::stop_ratio_base(&config);
        Self::resolve_stop_ratio(&mut config);

        // Calculate how much of THIS torrent is already downloaded
        let completion = config.completion_percent.clamp(0.0, 100.0) / 100.0;
        let torrent_downloaded = (torrent.total_size as f64 * completion) as u64;
        let left = torrent.total_size.saturating_sub(torrent_downloaded);

        let stats = FakerStats {
            // Cumulative stats from previous sessions
            uploaded: config.initial_uploaded,
            downloaded: config.initial_downloaded,
            ratio: ratio(config.initial_uploaded, torrent.total_size - left),

            // Torrent state
            left,
            torrent_completion: if torrent.total_size > 0 {
                ((torrent.total_size - left) as f64 / torrent.total_size as f64) * 100.0
            } else {
                100.0
            },
            seeders: 0,
            leechers: 0,
            state: FakerState::Stopped,

            // Idle state
            is_idling: false,
            idling_reason: None,
            tracker_error: None,
            tracker_retry_attempt: 0,
            tracker_retry_at_ms: None,

            // Session stats (starts fresh at 0)
            session_uploaded: 0,
            session_downloaded: 0,
            session_ratio: 0.0,
            session_time: Duration::ZERO,
            elapsed_time: Duration::from_secs(config.initial_elapsed_secs),

            // Rates
            current_upload_rate: 0.0,
            current_download_rate: 0.0,
            average_upload_rate: 0.0,
            average_download_rate: 0.0,

            // Progress
            upload_progress: 0.0,
            download_progress: 0.0,
            ratio_progress: 0.0,
            seed_time_progress: 0.0,

            // Effective targets
            effective_stop_at_ratio: config.stop_at_ratio,

            // ETA
            eta_ratio: None,
            eta_uploaded: None,
            eta_seed_time: None,
            eta_download_completion: None,

            // History
            upload_rate_history: Vec::new(),
            download_rate_history: Vec::new(),
            ratio_history: Vec::new(),
            history_timestamps: Vec::new(),

            // Internal
            last_announce: None,
            next_announce: None,
            announce_count: 0,

            stop_condition_met: false,
            post_stop_action: config.post_stop_action,
        };

        let elapsed_offset = Duration::from_secs(config.initial_elapsed_secs);

        Ok(Self {
            torrent,
            config,
            tracker_client: Arc::new(tracker_client),
            stats,
            peer_id,
            key,
            tracker_id: None,
            start_time: Instant::now(),
            elapsed_offset,
            last_update: Instant::now(),
            session_base: Duration::ZERO,
            announce_interval: DEFAULT_ANNOUNCE_INTERVAL,
            last_scrape: Instant::now(),
            scrape_retry_at: None,
            stop_ratio_base,
            epoch: 0,
            restore_pending: false,
            known_peers: Vec::new(),
            extra_peers: Vec::new(),
        })
    }

    /// Start the ratio faking session
    pub async fn start(&mut self) -> Result<()> {
        if let Some(plan) = self.begin_start() {
            let result = plan.execute().await;
            self.apply_start_result(result);
        }
        Ok(())
    }

    fn begin_start(&mut self) -> Option<AnnouncePlan> {
        if matches!(self.stats.state, FakerState::Running | FakerState::Starting) {
            return None;
        }

        log_info!("Starting ratio faker for torrent: {}", self.torrent.name);
        self.epoch += 1;
        self.restore_pending = false;

        self.reset_session_state_for_start(true);
        self.begin_session(Instant::now());
        // The limits are on the totals: their progress does not start again from 0
        Self::update_progress_and_eta_with_size(
            &mut self.stats,
            &self.config,
            self.torrent.total_size,
        );

        Some(self.build_announce_plan(TrackerEvent::Started))
    }

    fn reset_session_state_for_start(&mut self, clear_tracker_retry: bool) {
        self.stats.session_uploaded = 0;
        self.stats.session_downloaded = 0;
        self.stats.session_ratio = 0.0;
        self.stats.session_time = Duration::ZERO;
        self.stats.current_upload_rate = 0.0;
        self.stats.current_download_rate = 0.0;
        self.stats.average_upload_rate = 0.0;
        self.stats.average_download_rate = 0.0;
        self.stats.upload_progress = 0.0;
        self.stats.download_progress = 0.0;
        self.stats.ratio_progress = 0.0;
        self.stats.seed_time_progress = 0.0;
        self.stats.eta_ratio = None;
        self.stats.eta_uploaded = None;
        self.stats.eta_seed_time = None;
        self.stats.eta_download_completion = None;
        self.stats.upload_rate_history.clear();
        self.stats.download_rate_history.clear();
        self.stats.ratio_history.clear();
        self.stats.history_timestamps.clear();
        self.stats.last_announce = None;
        self.stats.next_announce = None;
        self.stats.announce_count = 0;
        self.stats.stop_condition_met = false;
        self.stats.is_idling = false;
        self.stats.idling_reason = None;
        self.stats.tracker_error = None;
        if clear_tracker_retry {
            self.clear_tracker_retry();
        }
        self.stats.state = FakerState::Starting;
    }

    const fn rebase_timers_from_elapsed(&mut self, now: Instant) {
        self.start_time = now;
        self.elapsed_offset = self.stats.elapsed_time;
        self.last_update = now;
    }

    const fn begin_session(&mut self, now: Instant) {
        self.session_base = self.stats.elapsed_time;
        self.start_time = now;
        self.elapsed_offset = self.stats.elapsed_time;
        self.last_update = now;
    }

    /// The stop conditions are checked before the first update of the stats.
    fn refresh_ratio(&mut self) {
        let completed = self.torrent.total_size.saturating_sub(self.stats.left);
        self.stats.ratio = ratio(self.stats.uploaded, completed);
    }

    /// What was already sent before this application, chosen by the user.
    fn set_initial_uploaded(&mut self, uploaded: u64) {
        self.stats.uploaded = uploaded;
        self.refresh_ratio();
    }

    pub fn restore_runtime(&mut self, mut stats: FakerStats) {
        let now = Instant::now();

        stats.post_stop_action = self.config.post_stop_action;
        stats.last_announce = None;
        stats.next_announce = None;

        if matches!(stats.state, FakerState::Starting) {
            stats.state = FakerState::Running;
        }
        // Saved while its stop announce was still pending (shutdown cut short): the session is
        // over, it must not stay "stopping" forever
        if matches!(stats.state, FakerState::Stopping) {
            stats.state = FakerState::Stopped;
        }

        // Saved by a version that did not keep the time of the session
        if stats.session_time.is_zero() && stats.session_uploaded + stats.session_downloaded > 0 {
            stats.session_time = stats.elapsed_time;
        }

        self.session_base = stats.elapsed_time.saturating_sub(stats.session_time);
        self.stats = stats;
        self.refresh_ratio();
        self.seed_tracker_retry_if_needed();
        self.rebase_timers_from_elapsed(now);
        self.tracker_id = None;
        self.announce_interval = DEFAULT_ANNOUNCE_INTERVAL;
        self.last_scrape = now;
        self.scrape_retry_at = None;
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn begin_restore_running(&mut self) -> AnnouncePlan {
        log_info!("Restoring active ratio faker for torrent: {}", self.torrent.name);

        self.restore_pending = false;
        self.rebase_timers_from_elapsed(Instant::now());
        self.stats.state = FakerState::Running;

        self.build_announce_plan(TrackerEvent::Started)
    }

    fn apply_start_result(&mut self, result: Result<AnnounceResponse>) {
        match result {
            Ok(response) => {
                self.clear_tracker_error();
                self.announce_interval = announce_interval(response.interval);
                self.tracker_id = response.tracker_id;

                self.known_peers = response.peers;
                self.stats.seeders = response.complete;
                self.stats.leechers = response.incomplete;
                self.stats.last_announce = Some(Instant::now());
                self.stats.next_announce = Some(Instant::now() + self.announce_interval);
                self.stats.announce_count += 1;

                log_info!(
                    "Started successfully. Seeders: {}, Leechers: {}, Interval: {}s",
                    response.complete,
                    response.incomplete,
                    response.interval
                );
            }
            Err(e) => {
                self.apply_tracker_error(&e);
                if matches!(self.stats.state, FakerState::Stopped) {
                    log_warn!("Initial announce failed, stopping faker: {}", e);
                } else {
                    log_warn!("Initial announce failed, will retry on next cycle: {}", e);
                    if self.stats.tracker_error.is_none() {
                        self.stats.next_announce = Some(Instant::now() + Duration::from_secs(30));
                    }
                }
            }
        }

        if !matches!(self.stats.state, FakerState::Stopped) {
            self.stats.state = FakerState::Running;
        }
    }

    /// Stop the ratio faking session
    pub async fn stop(&mut self) -> Result<()> {
        if let Some(plan) = self.begin_stop() {
            let result = plan.execute().await;
            self.apply_stop_result(result);
        }
        Ok(())
    }

    fn begin_stop(&mut self) -> Option<AnnouncePlan> {
        if matches!(self.stats.state, FakerState::Stopped) {
            log_debug!("Already stopped, skipping stop");
            // Stopped by a tracker error: a manual stop also cancels the automatic recovery
            self.epoch += 1;
            self.clear_tracker_error();
            return None;
        }

        // The "stopped" announce is on its way: the tracker is not told twice
        if matches!(self.stats.state, FakerState::Stopping) {
            return None;
        }

        log_info!("Stopping ratio faker");

        self.epoch += 1;
        // Not only the retry: the error alone arms it again after a restart, and the torrent
        // would start by itself
        self.clear_tracker_error();
        self.stats.state = FakerState::Stopping;

        Some(self.build_announce_plan(TrackerEvent::Stopped))
    }

    fn apply_stop_result(&mut self, result: Result<AnnounceResponse>) {
        match result {
            Ok(_) => {
                self.stats.announce_count += 1;
                log_info!("Stop announce sent successfully");
            }
            Err(e) => {
                log_warn!("Stop announce failed (tracker will time out peer): {}", e);
            }
        }

        self.stats.state = FakerState::Stopped;
        self.stats.is_idling = false;
        self.stats.idling_reason = None;
        self.stats.current_upload_rate = 0.0;
        self.stats.current_download_rate = 0.0;
        self.stats.next_announce = None;
    }

    async fn apply_post_stop_action(&mut self) -> Result<()> {
        self.stats.stop_condition_met = true;
        match self.config.post_stop_action {
            PostStopAction::Idle => {
                log_info!("Stop condition met, idling (post_stop_action=idle)");
                self.stats.is_idling = true;
                self.stats.idling_reason = Some("stop_condition_met".to_string());
                self.stats.current_upload_rate = 0.0;
                self.stats.current_download_rate = 0.0;
            }
            PostStopAction::StopSeeding | PostStopAction::DeleteInstance => {
                log_info!("Stop condition met, stopping faker");
                self.stop().await?;
            }
        }
        Ok(())
    }

    /// Update the fake stats (call this periodically)
    pub async fn update(&mut self) -> Result<()> {
        self.run_update(true).await
    }

    async fn run_update(&mut self, with_announce: bool) -> Result<()> {
        let now = Instant::now();
        let outcome = self.tick(now);

        if outcome.completed {
            let result = self.build_announce_plan(TrackerEvent::Completed).execute().await;
            self.apply_completed_announce_result(result);
        }

        if outcome.scrape_due {
            let result = self.build_scrape_plan().execute().await;
            self.apply_scrape_result(&result, now);
        }

        // A scrape error may have stopped the faker (TrackerErrorAction::Stop)
        let stopped = matches!(self.stats.state, FakerState::Stopped);

        if with_announce && outcome.announce_due && !stopped {
            let result = self.build_periodic_announce_plan().execute().await;
            self.apply_periodic_announce_result(result);
        }

        if outcome.stop && !stopped {
            self.apply_post_stop_action().await?;
        }

        Ok(())
    }

    /// The "completed" announce is best effort: a failure does not stop the session.
    fn apply_completed_announce_result(&mut self, result: Result<AnnounceResponse>) {
        match result {
            Ok(response) => {
                self.known_peers = response.peers;
                self.stats.seeders = response.complete;
                self.stats.leechers = response.incomplete;
                self.stats.announce_count += 1;
            }
            Err(e) => log_warn!("Completion announce failed, continuing: {}", e),
        }
    }

    fn tick(&mut self, now: Instant) -> UpdateOutcome {
        let elapsed = now.duration_since(self.last_update);
        self.last_update = now;

        if self.stats.tracker_error.is_some() {
            self.stats.current_upload_rate = 0.0;
            self.stats.current_download_rate = 0.0;
            // Stopped by the tracker error (TrackerErrorAction::Stop): nothing runs, no seed time
            // and no announce until `recover_tracker` or a manual start
            if matches!(self.stats.state, FakerState::Stopped) {
                return UpdateOutcome {
                    completed: false,
                    stop: false,
                    scrape_due: false,
                    announce_due: false,
                };
            }
            let inputs = self.build_tick_inputs(elapsed);
            Self::apply_derived_updates(&mut self.stats, now, &inputs);
            let announce_due = self.stats.next_announce.is_none_or(|next| now >= next);
            return UpdateOutcome {
                completed: false,
                stop: false,
                scrape_due: false,
                announce_due,
            };
        }

        if self.check_stop_conditions(&self.stats) {
            self.stats.current_upload_rate = 0.0;
            self.stats.current_download_rate = 0.0;
            return UpdateOutcome {
                completed: false,
                stop: true,
                scrape_due: false,
                announce_due: false,
            };
        }

        let inputs = self.build_tick_inputs(elapsed);
        let (base_upload_rate, base_download_rate) = self.calc_base_rates(&inputs);
        let (upload_rate, download_rate) =
            self.apply_randomized_rates(base_upload_rate, base_download_rate, inputs.left);
        let (mut upload_rate, mut download_rate, is_idling, idling_reason) =
            Self::apply_idling_rules(&inputs, upload_rate, download_rate);

        // Preserve idling state if stop condition was met with post_stop_action=Idle
        let (is_idling, idling_reason) = if self.stats.stop_condition_met
            && self.config.post_stop_action == PostStopAction::Idle
        {
            upload_rate = 0.0;
            download_rate = 0.0;
            (true, Some("stop_condition_met".to_string()))
        } else {
            (is_idling, idling_reason)
        };

        self.stats.is_idling = is_idling;
        self.stats.idling_reason = idling_reason;

        let completed = Self::apply_rate_and_transfer_updates(
            &mut self.stats,
            upload_rate,
            download_rate,
            inputs.elapsed,
        );

        Self::apply_derived_updates(&mut self.stats, now, &inputs);

        self.compute_tick_outcome(&self.stats, now, &inputs, completed)
    }

    fn build_tick_inputs(&self, elapsed: Duration) -> TickInputs {
        let stats = &self.stats;
        let elapsed_secs = stats.elapsed_time.saturating_sub(self.session_base).as_secs();

        TickInputs {
            elapsed,
            elapsed_secs,
            left: stats.left,
            seeders: stats.seeders,
            leechers: stats.leechers,
            announce_count: stats.announce_count,
            torrent_size: self.torrent.total_size,
            start_time: self.start_time,
            elapsed_offset: self.elapsed_offset,
            session_base: self.session_base,
            config: self.config.clone(),
        }
    }

    fn calc_base_rates(&self, inputs: &TickInputs) -> (f64, f64) {
        let config = &inputs.config;
        let rate = |start: f64, target: Option<f64>| {
            if !config.progressive_rates {
                return start;
            }
            let target = target.unwrap_or(start);
            self.calculate_progressive_rate(
                Self::ramp_start(start, target),
                target,
                inputs.elapsed_secs,
                config.progressive_duration,
            )
        };

        (
            rate(config.upload_rate, config.target_upload_rate),
            rate(config.download_rate, config.target_download_rate),
        )
    }

    /// A target equal to the configured rate means "climb to this rate": start from half of it,
    /// so the configured rate stays the one that rules and screens show.
    fn ramp_start(rate: f64, target: f64) -> f64 {
        if (target - rate).abs() < f64::EPSILON {
            rate * 0.5
        } else {
            rate
        }
    }

    fn apply_randomized_rates(
        &self,
        base_upload_rate: f64,
        base_download_rate: f64,
        left: u64,
    ) -> (f64, f64) {
        let upload_rate = self.apply_randomization(base_upload_rate);
        let download_rate =
            if left == 0 { 0.0 } else { self.apply_randomization(base_download_rate) };

        (upload_rate, download_rate)
    }

    fn apply_idling_rules(
        inputs: &TickInputs,
        upload_rate: f64,
        download_rate: f64,
    ) -> (f64, f64, bool, Option<String>) {
        let mut upload = upload_rate;
        let mut download = download_rate;
        let mut is_idling = false;
        let mut idling_reason = None;

        let config = &inputs.config;

        if config.idle_when_no_leechers && inputs.leechers == 0 && inputs.announce_count > 0 {
            log_debug!(
                "Idling: no leechers to upload to (leechers={}, announce_count={})",
                inputs.leechers,
                inputs.announce_count
            );
            upload = 0.0;
            is_idling = true;
            idling_reason = Some("no_leechers".to_string());
        }

        if config.idle_when_no_seeders
            && inputs.seeders == 0
            && inputs.left > 0
            && inputs.announce_count > 0
        {
            log_debug!(
                "Idling: no seeders to download from (seeders={}, left={}, announce_count={})",
                inputs.seeders,
                inputs.left,
                inputs.announce_count
            );
            download = 0.0;
            if !is_idling {
                is_idling = true;
                idling_reason = Some("no_seeders".to_string());
            }
        }

        (upload, download, is_idling, idling_reason)
    }

    fn apply_rate_and_transfer_updates(
        stats: &mut FakerStats,
        upload_rate: f64,
        download_rate: f64,
        elapsed: Duration,
    ) -> bool {
        Self::update_rate_stats(stats, upload_rate, download_rate);

        let upload_delta = (upload_rate * 1024.0 * elapsed.as_secs_f64()) as u64;
        let download_delta = (download_rate * 1024.0 * elapsed.as_secs_f64()) as u64;

        log_trace!(
            "Update: elapsed={:.2}s, upload_rate={:.2} KB/s, download_rate={:.2} KB/s, upload_delta={} bytes",
            elapsed.as_secs_f64(),
            upload_rate,
            download_rate,
            upload_delta
        );

        Self::update_transfer_stats(stats, upload_delta, download_delta)
    }

    fn apply_derived_updates(stats: &mut FakerStats, now: Instant, inputs: &TickInputs) {
        Self::update_derived_stats_with_size(
            stats,
            now,
            inputs.torrent_size,
            &inputs.config,
            inputs.start_time,
            inputs.elapsed_offset,
            inputs.session_base,
        );
    }

    fn compute_tick_outcome(
        &self,
        stats: &FakerStats,
        now: Instant,
        inputs: &TickInputs,
        completed: bool,
    ) -> UpdateOutcome {
        let stop = self.check_stop_conditions(stats);

        let scrape_due = self.scrape_retry_at.is_none_or(|retry_at| now >= retry_at)
            && now.duration_since(self.last_scrape).as_secs() >= inputs.config.scrape_interval
            && crate::protocol::supports_scrape(self.torrent.get_tracker_url());

        let announce_due = stats.next_announce.is_some_and(|next_announce| now >= next_announce);

        UpdateOutcome { completed, stop, scrape_due, announce_due }
    }

    fn build_periodic_announce_plan(&self) -> AnnouncePlan {
        // "started" until an announce succeeds in this session: also after a restore (resume of
        // a paused torrent, retry), the tracker having received "stopped" at the shutdown
        let started = self.stats.announce_count == 0 || self.stats.last_announce.is_none();
        self.build_announce_plan(if started { TrackerEvent::Started } else { TrackerEvent::None })
    }

    fn build_announce_plan(&self, event: TrackerEvent) -> AnnouncePlan {
        AnnouncePlan {
            tracker_client: Arc::clone(&self.tracker_client),
            tracker_url: self.torrent.get_tracker_url().to_string(),
            request: self.build_announce_request(event),
        }
    }

    fn build_scrape_plan(&self) -> ScrapePlan {
        ScrapePlan {
            tracker_client: Arc::clone(&self.tracker_client),
            tracker_url: self.torrent.get_tracker_url().to_string(),
            info_hash: self.torrent.info_hash,
        }
    }

    fn apply_scrape_result(
        &mut self,
        result: &Result<crate::protocol::ScrapeResponse>,
        now: Instant,
    ) {
        match result {
            Ok(scrape_response) => {
                self.clear_tracker_error();
                self.stats.seeders = scrape_response.complete;
                self.stats.leechers = scrape_response.incomplete;
                self.last_scrape = now;
                self.scrape_retry_at = None;
                log_debug!(
                    "Scrape updated peer counts: seeders={}, leechers={}",
                    scrape_response.complete,
                    scrape_response.incomplete
                );
            }
            Err(e) => {
                // Original behaviour: a scrape error stops the faker too. In retry mode the
                // faker only stops scraping for a while (the tracker may not support it, or be
                // overloaded), the announces carry on.
                if self.config.tracker_error_action == TrackerErrorAction::Stop {
                    self.apply_tracker_error(e);
                }
                log_warn!(
                    "Scrape failed, next one in {} min: {}",
                    SCRAPE_RETRY_DELAY.as_secs() / 60,
                    e
                );
                self.scrape_retry_at = Some(now + SCRAPE_RETRY_DELAY);
            }
        }
    }

    fn apply_periodic_announce_result(&mut self, result: Result<AnnounceResponse>) {
        match result {
            Ok(response) => {
                self.clear_tracker_error();
                self.announce_interval = announce_interval(response.interval);
                if response.tracker_id.is_some() {
                    self.tracker_id = response.tracker_id;
                }
                self.known_peers = response.peers;
                self.stats.seeders = response.complete;
                self.stats.leechers = response.incomplete;
                self.stats.last_announce = Some(Instant::now());
                self.stats.next_announce = Some(Instant::now() + self.announce_interval);
                self.stats.announce_count += 1;

                log_info!(
                    "Periodic announce complete. Seeders: {}, Leechers: {}",
                    response.complete,
                    response.incomplete
                );
            }
            Err(e) => {
                self.apply_tracker_error(&e);
                if matches!(self.stats.state, FakerState::Stopped) {
                    log_warn!("Periodic announce failed, stopping faker: {}", e);
                } else {
                    log_warn!("Periodic announce failed, will retry next cycle: {}", e);
                    if self.stats.tracker_error.is_none() {
                        self.stats.next_announce = Some(Instant::now() + Duration::from_secs(30));
                    }
                }
            }
        }
    }

    pub const fn announce_count(&self) -> u32 {
        self.stats.announce_count
    }

    pub fn tracker_retry_due_now(&self) -> bool {
        self.tracker_retry_due(Self::current_timestamp_millis())
    }

    pub fn can_retry_tracker(&self) -> bool {
        matches!(self.stats.state, FakerState::Stopped)
            && self.stats.tracker_error.as_deref().is_some_and(Self::tracker_error_is_retryable)
    }

    pub fn recover_tracker(&mut self) -> Result<()> {
        if !self.can_retry_tracker() {
            return Err(FakerError::InvalidState("tracker retry not available".to_string()));
        }

        self.epoch += 1;
        self.reset_session_state_for_start(false);
        self.begin_session(Instant::now());
        Ok(())
    }

    /// Re-arm a session stopped by a tracker error and announce it (without this announce it
    /// would stay "starting")
    pub async fn recover_tracker_and_announce(&mut self) -> Result<FakerStats> {
        self.recover_tracker()?;
        let result = self.build_periodic_announce_plan().execute().await;
        self.apply_start_result(result);
        Ok(self.stats_snapshot())
    }

    /// Update only the stats without announcing to tracker (for live updates)
    pub async fn update_stats_only(&mut self) -> Result<()> {
        self.run_update(false).await
    }

    /// Get current stats
    pub fn get_stats(&self) -> FakerStats {
        self.stats.clone()
    }

    /// Borrow the current stats (no copy of the histories)
    pub const fn stats(&self) -> &FakerStats {
        &self.stats
    }

    /// Current state of the session
    pub const fn state(&self) -> FakerState {
        self.stats.state
    }

    /// Build a stats snapshot from config without cloning runtime stats
    pub const fn stats_from_config(config: &FakerConfig) -> FakerStats {
        FakerStats {
            uploaded: config.initial_uploaded,
            downloaded: config.initial_downloaded,
            // Not known without the size of the torrent (see `restore_runtime`)
            ratio: 0.0,
            left: 0,
            torrent_completion: config.completion_percent.clamp(0.0, 100.0),
            seeders: 0,
            leechers: 0,
            state: FakerState::Stopped,
            is_idling: false,
            idling_reason: None,
            tracker_error: None,
            tracker_retry_attempt: 0,
            tracker_retry_at_ms: None,
            session_uploaded: 0,
            session_downloaded: 0,
            session_ratio: 0.0,
            session_time: Duration::ZERO,
            elapsed_time: Duration::from_secs(config.initial_elapsed_secs),
            current_upload_rate: 0.0,
            current_download_rate: 0.0,
            average_upload_rate: 0.0,
            average_download_rate: 0.0,
            upload_progress: 0.0,
            download_progress: 0.0,
            ratio_progress: 0.0,
            seed_time_progress: 0.0,
            effective_stop_at_ratio: config.stop_at_ratio,
            eta_ratio: None,
            eta_uploaded: None,
            eta_seed_time: None,
            eta_download_completion: None,
            upload_rate_history: Vec::new(),
            download_rate_history: Vec::new(),
            ratio_history: Vec::new(),
            history_timestamps: Vec::new(),
            last_announce: None,
            next_announce: None,
            announce_count: 0,
            stop_condition_met: false,
            post_stop_action: config.post_stop_action,
        }
    }

    /// Non-async stats snapshot (for synchronous exit-save contexts)
    pub fn stats_snapshot(&self) -> FakerStats {
        self.stats.clone()
    }

    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }

    pub fn info_hash(&self) -> [u8; 20] {
        self.torrent.info_hash
    }

    pub const fn port(&self) -> u16 {
        self.config.port
    }

    /// Get torrent info
    pub const fn get_torrent(&self) -> &Arc<TorrentInfo> {
        &self.torrent
    }

    /// Replace the torrent after its trackers were edited. Nothing is sent: the new URL is used
    /// from the next announce that was already planned. A tracker that never saw this session is
    /// then told "started"; one that only got another passkey keeps the session going.
    pub fn set_torrent(&mut self, torrent: Arc<TorrentInfo>) {
        let previous = std::mem::replace(&mut self.torrent, torrent);
        self.forget_left_tracker(previous.get_tracker_url());
    }

    /// Nothing known from `tracker_url` is kept once the torrent has another tracker. Also called
    /// after its answers: the trackers may have been edited while one was on its way.
    fn forget_left_tracker(&mut self, tracker_url: &str) {
        let host = crate::grid::primary_tracker_host;
        if host(tracker_url) != host(self.torrent.get_tracker_url()) {
            self.tracker_id = None;
            self.stats.last_announce = None;
            // The peers of a tracker are not shared once it is left
            self.known_peers.clear();
        }
    }

    /// Update the faker's configuration in-place without recreating the entire struct.
    ///
    /// This avoids re-allocating the `reqwest::Client` and other internal state.
    /// Only recreates the `TrackerClient` if the `client_type` changed (which changes peer ID / User-Agent).
    pub fn update_config(
        &mut self,
        config: FakerConfig,
        http_client: Option<reqwest::Client>,
    ) -> Result<()> {
        let mut config = config;
        let client_type_changed = config.client_type != self.config.client_type
            || config.client_version != self.config.client_version;

        if client_type_changed {
            let client_config =
                ClientConfig::get(&config.client_type, config.client_version.clone());
            self.peer_id = client_config.generate_peer_id();
            self.key = ClientConfig::generate_key();
            self.tracker_client = Arc::new(
                TrackerClient::new(client_config, http_client)
                    .map_err(|e| FakerError::ConfigError(e.to_string()))?,
            );
            // Another peer for the tracker: its next announce is a "started"
            self.tracker_id = None;
            self.stats.last_announce = None;
        }

        // Recompute left/torrent_completion when completion_percent is really changed, so it
        // takes effect without having to recreate the faker. Otherwise the bytes left are kept:
        // changing another setting must not move a running download backwards.
        let completion = config.completion_percent.clamp(0.0, 100.0);
        if (completion - self.stats.torrent_completion).abs() > 1e-9 {
            let size = self.torrent.total_size;
            let downloaded = (size as f64 * (completion / 100.0)) as u64;
            self.stats.left = size.saturating_sub(downloaded);
            self.stats.torrent_completion = if size > 0 {
                ((size - self.stats.left) as f64 / size as f64) * 100.0
            } else {
                100.0
            };
            self.refresh_ratio();
        }

        // Same stop ratio settings: keep the target already drawn, instead of a new one each time
        // any setting changes
        let base = Self::stop_ratio_base(&config);
        if base.is_some()
            && base == self.stop_ratio_base
            && config.effective_stop_at_ratio.is_none()
        {
            config.effective_stop_at_ratio = self.config.stop_at_ratio;
        }
        self.stop_ratio_base = base;
        Self::resolve_stop_ratio(&mut config);
        self.stats.effective_stop_at_ratio = config.stop_at_ratio;
        self.stats.post_stop_action = config.post_stop_action;

        self.config = config;
        self.release_lifted_limit();
        Ok(())
    }

    /// Replace the HTTP client used for tracker traffic.
    ///
    /// Used when the global proxy settings change so running instances pick up
    /// the new client without losing their peer id or session state.
    pub fn set_http_client(&mut self, http_client: Option<reqwest::Client>) -> Result<()> {
        let client_config =
            ClientConfig::get(&self.config.client_type, self.config.client_version.clone());
        self.tracker_client = Arc::new(
            TrackerClient::new(client_config, http_client)
                .map_err(|e| FakerError::ConfigError(e.to_string()))?,
        );
        Ok(())
    }

    fn build_announce_request(&self, event: TrackerEvent) -> AnnounceRequest {
        log_debug!(
            "Preparing announce: event={:?}, uploaded={}, downloaded={}, left={}",
            event,
            self.stats.uploaded,
            self.stats.downloaded,
            self.stats.left
        );

        AnnounceRequest {
            info_hash: self.torrent.info_hash,
            peer_id: self.peer_id.clone(),
            port: self.config.port,
            uploaded: self.stats.uploaded,
            downloaded: self.stats.downloaded,
            left: self.stats.left,
            compact: true,
            no_peer_id: false,
            event,
            ip: None,
            numwant: Some(self.config.num_want),
            key: Some(self.key.clone()),
            tracker_id: self.tracker_id.clone(),
        }
    }

    /// Scrape the tracker for stats
    pub async fn scrape(&self) -> Result<crate::protocol::ScrapeResponse> {
        let plan = self.build_scrape_plan();
        let response = plan.execute().await?;
        log_info!(
            "Scrape complete. Seeders: {}, Leechers: {}, Downloaded: {}",
            response.complete,
            response.incomplete,
            response.downloaded
        );
        Ok(response)
    }

    /// Pause the faker
    pub fn pause(&mut self) -> Result<()> {
        log_info!("Pausing ratio faker");
        self.epoch += 1;
        self.stats.state = FakerState::Paused;
        self.stats.is_idling = false;
        self.stats.idling_reason = None;
        self.stats.current_upload_rate = 0.0;
        self.stats.current_download_rate = 0.0;
        Ok(())
    }

    /// Resume the faker
    pub fn resume(&mut self) -> Result<()> {
        log_info!("Resuming ratio faker");
        self.epoch += 1;
        let now = Instant::now();
        self.stats.state = FakerState::Running;
        self.rebase_timers_from_elapsed(now);
        if self.stats.next_announce.is_none() {
            self.stats.next_announce = Some(now);
        }
        Ok(())
    }

    /// Like [`Self::pause`], asked from outside: only a session that runs can be paused (a stopped
    /// one would then be resumed without ever starting).
    pub fn pause_active(&mut self) -> Result<()> {
        match self.stats.state {
            FakerState::Running | FakerState::Starting | FakerState::Idle => self.pause(),
            FakerState::Paused => Ok(()),
            FakerState::Stopping | FakerState::Stopped => {
                Err(FakerError::InvalidState("the instance is not running".to_string()))
            }
        }
    }

    /// Like [`Self::resume`], asked from outside: only a paused session can be resumed.
    pub fn resume_paused(&mut self) -> Result<()> {
        match self.stats.state {
            FakerState::Paused => self.resume(),
            FakerState::Running | FakerState::Starting | FakerState::Idle => Ok(()),
            FakerState::Stopping | FakerState::Stopped => {
                Err(FakerError::InvalidState("the instance is not paused".to_string()))
            }
        }
    }

    /// Apply randomization to a rate if enabled
    fn apply_randomization(&self, base_rate: f64) -> f64 {
        if self.config.randomize_rates {
            let mut rng = rand::rng();
            let range = self.config.random_range_percent / 100.0;
            let variation = 1.0 + rng.random::<f64>().mul_add(range * 2.0, -range);
            base_rate * variation
        } else {
            base_rate
        }
    }

    /// Update rate statistics and history
    fn update_rate_stats(stats: &mut FakerStats, upload_rate: f64, download_rate: f64) {
        stats.current_upload_rate = upload_rate;
        stats.current_download_rate = download_rate;

        // Record timestamp for this data point (Unix millis)
        let timestamp = Self::current_timestamp_millis();
        Self::add_to_history(&mut stats.history_timestamps, timestamp);

        Self::add_to_history(&mut stats.upload_rate_history, upload_rate);
        Self::add_to_history(&mut stats.download_rate_history, download_rate);
    }

    /// Update transfer stats (uploaded, downloaded, left). Returns true if just completed.
    #[allow(clippy::unused_self)]
    fn update_transfer_stats(
        stats: &mut FakerStats,
        upload_delta: u64,
        download_delta: u64,
    ) -> bool {
        stats.uploaded += upload_delta;
        stats.session_uploaded += upload_delta;

        if stats.left > 0 {
            let actual_download = download_delta.min(stats.left);
            stats.downloaded += actual_download;
            stats.session_downloaded += actual_download;
            stats.left = stats.left.saturating_sub(actual_download);

            stats.left == 0
        } else {
            false
        }
    }

    /// Update derived statistics (ratio, elapsed time, average rates, progress)
    #[allow(clippy::too_many_arguments)]
    fn update_derived_stats_with_size(
        stats: &mut FakerStats,
        now: Instant,
        torrent_size: u64,
        config: &FakerConfig,
        start_time: Instant,
        elapsed_offset: Duration,
        session_base: Duration,
    ) {
        // Cumulative ratio (for display in Total Stats)
        let completed = torrent_size.saturating_sub(stats.left);
        let current_ratio = ratio(stats.uploaded, completed);
        stats.ratio = current_ratio;
        Self::add_to_history(&mut stats.ratio_history, current_ratio);

        // Session ratio: the uploads of the session over the same bytes
        stats.session_ratio = ratio(stats.session_uploaded, completed);

        stats.elapsed_time = elapsed_offset + now.duration_since(start_time);

        // Torrent completion percentage
        stats.torrent_completion = if torrent_size > 0 {
            ((torrent_size - stats.left) as f64 / torrent_size as f64) * 100.0
        } else {
            100.0
        };

        stats.session_time = stats.elapsed_time.saturating_sub(session_base);
        let session_secs = stats.session_time.as_secs_f64();
        if session_secs > 0.0 {
            stats.average_upload_rate = (stats.session_uploaded as f64 / 1024.0) / session_secs;
            stats.average_download_rate = (stats.session_downloaded as f64 / 1024.0) / session_secs;
        }

        Self::update_progress_and_eta_with_size(stats, config, torrent_size);
    }

    /// Add a value to a history vec, keeping only the last [`HISTORY_LEN`] items
    fn add_to_history<T>(history: &mut Vec<T>, value: T) {
        if history.len() >= HISTORY_LEN {
            history.drain(..=history.len() - HISTORY_LEN);
        }
        history.push(value);
    }

    /// Get current timestamp in milliseconds (cross-platform)
    /// A torrent held idle by a stop condition goes on when the new settings no longer stop it
    /// (limit raised or removed). Until then it would stay idle for good.
    fn release_lifted_limit(&mut self) {
        let active = !matches!(self.stats.state, FakerState::Stopped | FakerState::Stopping);
        if !active || !self.stats.stop_condition_met {
            return;
        }
        let holds = self.config.post_stop_action == PostStopAction::Idle;
        if holds && Self::limit_reached(&self.config, &self.stats) {
            return;
        }
        // Lifted, or no longer held: the next update applies the new action
        log_info!("The torrent is no longer held by its stop condition");
        self.stats.stop_condition_met = false;
        if self.stats.idling_reason.as_deref() == Some("stop_condition_met") {
            self.stats.is_idling = false;
            self.stats.idling_reason = None;
        }
    }

    fn limit_reached(config: &FakerConfig, stats: &FakerStats) -> bool {
        config.stop_at_ratio.is_some_and(|target| stats.ratio >= target - 0.001)
            || config.stop_at_uploaded.is_some_and(|target| stats.uploaded >= target)
            || config.stop_at_downloaded.is_some_and(|target| stats.downloaded >= target)
            || config.stop_at_seed_time.is_some_and(|target| stats.elapsed_time.as_secs() >= target)
    }

    fn check_stop_conditions(&self, stats: &FakerStats) -> bool {
        // Don't re-trigger if already met
        if stats.stop_condition_met {
            return false;
        }

        // Check ratio target (cumulative across all sessions)
        if let Some(target_ratio) = self.config.stop_at_ratio {
            if stats.ratio >= target_ratio - 0.001 {
                log_info!(
                    "Target ratio reached: {:.3} >= {:.3} (cumulative)",
                    stats.ratio,
                    target_ratio
                );
                return true;
            }
        }

        // Check uploaded target (cumulative across all sessions)
        if let Some(target_uploaded) = self.config.stop_at_uploaded {
            if stats.uploaded >= target_uploaded {
                log_info!(
                    "Target uploaded reached: {} >= {} bytes (cumulative)",
                    stats.uploaded,
                    target_uploaded
                );
                return true;
            }
        }

        // Check downloaded target (cumulative across all sessions)
        if let Some(target_downloaded) = self.config.stop_at_downloaded {
            if stats.downloaded >= target_downloaded {
                log_info!(
                    "Target downloaded reached: {} >= {} bytes (cumulative)",
                    stats.downloaded,
                    target_downloaded
                );
                return true;
            }
        }

        // Check seed time target
        if let Some(target_seed_time) = self.config.stop_at_seed_time {
            if stats.elapsed_time.as_secs() >= target_seed_time {
                log_info!(
                    "Target seed time reached: {}s >= {}s",
                    stats.elapsed_time.as_secs(),
                    target_seed_time
                );
                return true;
            }
        }

        false
    }

    /// Calculate progressive rate (linear interpolation)
    #[allow(clippy::unused_self)]
    fn calculate_progressive_rate(
        &self,
        start_rate: f64,
        target_rate: f64,
        elapsed_secs: u64,
        duration_secs: u64,
    ) -> f64 {
        if elapsed_secs >= duration_secs {
            return target_rate;
        }

        let progress = elapsed_secs as f64 / duration_secs as f64;
        (target_rate - start_rate).mul_add(progress, start_rate)
    }

    /// Update progress percentages and ETAs
    fn update_progress_and_eta_with_size(
        stats: &mut FakerStats,
        config: &FakerConfig,
        torrent_size: u64,
    ) {
        // The limits stop on the totals, and so do their progress and time left: the session only
        // gives the average rates
        // Upload progress
        if let Some(target) = config.stop_at_uploaded {
            stats.upload_progress = ((stats.uploaded as f64 / target as f64) * 100.0).min(100.0);

            // Calculate ETA
            if stats.average_upload_rate > 0.0 {
                let remaining = target.saturating_sub(stats.uploaded);
                let eta_secs = (remaining as f64 / 1024.0) / stats.average_upload_rate;
                stats.eta_uploaded = Duration::try_from_secs_f64(eta_secs).ok();
            }
        } else {
            stats.upload_progress = 0.0;
            stats.eta_uploaded = None;
        }

        // Download progress
        if let Some(target) = config.stop_at_downloaded {
            stats.download_progress =
                ((stats.downloaded as f64 / target as f64) * 100.0).min(100.0);
        } else {
            stats.download_progress = 0.0;
        }

        // Ratio progress (use cumulative ratio for progress tracking)
        if let Some(target_ratio) = config.stop_at_ratio {
            stats.ratio_progress = ((stats.ratio / target_ratio) * 100.0).min(100.0);

            // Calculate ETA for ratio (based on cumulative stats)
            let up = stats.average_upload_rate * 1024.0;
            let down = stats.average_download_rate * 1024.0;
            if up > 0.0 && torrent_size > 0 {
                stats.eta_ratio = secs_to_ratio(target_ratio, stats, torrent_size, up, down)
                    .and_then(|secs| Duration::try_from_secs_f64(secs).ok());
            }
        } else {
            stats.ratio_progress = 0.0;
            stats.eta_ratio = None;
        }

        // Seed time progress
        if let Some(target_time) = config.stop_at_seed_time {
            let elapsed = stats.elapsed_time.as_secs();
            stats.seed_time_progress = ((elapsed as f64 / target_time as f64) * 100.0).min(100.0);

            let remaining = target_time.saturating_sub(elapsed);
            stats.eta_seed_time = Some(Duration::from_secs(remaining));
        } else {
            stats.seed_time_progress = 0.0;
            stats.eta_seed_time = None;
        }

        // Download completion ETA (time until torrent fully downloaded)
        if stats.left > 0 && stats.average_download_rate > 0.0 {
            let eta_secs = (stats.left as f64 / 1024.0) / stats.average_download_rate;
            stats.eta_download_completion = Duration::try_from_secs_f64(eta_secs).ok();
        } else {
            stats.eta_download_completion = None;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct RatioFakerHandle {
    inner: Arc<Mutex<RatioFaker>>,
    stats_tx: watch::Sender<FakerStats>,
    stats_rx: watch::Receiver<FakerStats>,
}

#[cfg(not(target_arch = "wasm32"))]
impl RatioFakerHandle {
    pub fn new(faker: RatioFaker) -> Self {
        let stats = faker.stats_snapshot();
        let (stats_tx, stats_rx) = watch::channel(stats);
        Self { inner: Arc::new(Mutex::new(faker)), stats_tx, stats_rx }
    }

    pub fn stats_snapshot(&self) -> FakerStats {
        self.stats_rx.borrow().clone()
    }

    /// Read the latest stats without cloning the full snapshot (histories included).
    pub fn with_stats<R>(&self, f: impl FnOnce(&FakerStats) -> R) -> R {
        let stats = self.stats_rx.borrow();
        f(&stats)
    }

    /// Latest published state, without copying the stats.
    pub fn state(&self) -> FakerState {
        self.stats_rx.borrow().state
    }

    /// Publish the faker's current stats to the readers of this handle.
    fn publish(&self, faker: &RatioFaker) {
        let _ = self.stats_tx.send(faker.stats_snapshot());
    }

    /// Runs `work` in its own task, with the log context of the caller. An action that waits for
    /// a tracker must reach its end: a request dropped on the way (page closed, timeout of the
    /// client) would leave the session "starting" or "stopping" for ever.
    async fn detached<T, F>(work: F) -> Result<T>
    where
        T: Send + 'static,
        F: std::future::Future<Output = Result<T>> + Send + 'static,
    {
        tokio::spawn(crate::logger::with_current_instance(work))
            .await
            .map_err(|e| FakerError::InvalidState(format!("task failed: {e}")))?
    }

    pub async fn start(&self) -> Result<()> {
        let this = self.clone();
        Self::detached(async move { this.run_start().await }).await
    }

    /// Starts the session, or takes back one that ran before the restart of the application (see
    /// [`Self::mark_pending_start`]).
    pub async fn start_or_restore(&self) -> Result<()> {
        let restore = {
            let guard = self.inner.lock().await;
            guard.restore_pending && matches!(guard.stats.state, FakerState::Starting)
        };
        if restore {
            self.restore_running().await
        } else {
            self.start().await
        }
    }

    async fn run_start(&self) -> Result<()> {
        let (plan, epoch) = {
            let mut guard = self.inner.lock().await;
            let plan = guard.begin_start();
            self.publish(&guard);
            (plan, guard.epoch)
        };

        if let Some(plan) = plan {
            let result = plan.execute().await;
            let mut guard = self.inner.lock().await;
            if guard.epoch != epoch {
                return Ok(());
            }
            guard.apply_start_result(result);
            guard.forget_left_tracker(&plan.tracker_url);
            self.publish(&guard);
        }
        Ok(())
    }

    pub async fn set_torrent(&self, torrent: Arc<TorrentInfo>) {
        let mut guard = self.inner.lock().await;
        guard.set_torrent(torrent);
        self.publish(&guard);
    }

    pub async fn recover_tracker(&self) -> Result<FakerStats> {
        let this = self.clone();
        Self::detached(async move { this.run_recover_tracker().await }).await
    }

    async fn run_recover_tracker(&self) -> Result<FakerStats> {
        let (plan, epoch) = {
            let mut guard = self.inner.lock().await;
            guard.recover_tracker()?;
            self.publish(&guard);
            (guard.build_periodic_announce_plan(), guard.epoch)
        };

        let result = plan.execute().await;
        let mut guard = self.inner.lock().await;
        if guard.epoch != epoch {
            return Ok(guard.stats_snapshot());
        }
        guard.apply_start_result(result);
        guard.forget_left_tracker(&plan.tracker_url);
        let stats = guard.stats_snapshot();
        let _ = self.stats_tx.send(stats.clone());
        Ok(stats)
    }

    pub async fn stop(&self) -> Result<()> {
        let this = self.clone();
        Self::detached(async move {
            let plan = {
                let mut guard = this.inner.lock().await;
                let plan = guard.begin_stop();
                this.publish(&guard);
                plan
            };
            if let Some(plan) = plan {
                this.finish_stop(plan).await;
            } else {
                // Already stopping: done when that stop is
                let mut stats = this.stats_rx.clone();
                let _ = stats.wait_for(|s| s.state != FakerState::Stopping).await;
            }
            Ok(())
        })
        .await
    }

    /// Sends the "stopped" announce and ends the session.
    async fn finish_stop(&self, plan: AnnouncePlan) {
        let result = plan.execute().await;
        let mut guard = self.inner.lock().await;
        // A start issued while the announce was pending wins
        if matches!(guard.stats.state, FakerState::Stopping) {
            guard.apply_stop_result(result);
        }
        self.publish(&guard);
    }

    pub async fn pause(&self) -> Result<()> {
        let mut guard = self.inner.lock().await;
        let result = guard.pause();
        self.publish(&guard);
        result
    }

    pub async fn resume(&self) -> Result<()> {
        let mut guard = self.inner.lock().await;
        let result = guard.resume();
        self.publish(&guard);
        result
    }

    /// See [`RatioFaker::pause_active`].
    pub async fn pause_active(&self) -> Result<()> {
        let mut guard = self.inner.lock().await;
        let result = guard.pause_active();
        self.publish(&guard);
        result
    }

    /// See [`RatioFaker::resume_paused`].
    pub async fn resume_paused(&self) -> Result<()> {
        let mut guard = self.inner.lock().await;
        let result = guard.resume_paused();
        self.publish(&guard);
        result
    }

    pub async fn restore_running(&self) -> Result<()> {
        let this = self.clone();
        Self::detached(async move { this.run_restore().await }).await
    }

    async fn run_restore(&self) -> Result<()> {
        let (plan, epoch) = {
            let mut guard = self.inner.lock().await;
            // Stopped or paused while waiting for its turn: do not bring it back
            if !matches!(guard.stats.state, FakerState::Starting | FakerState::Running) {
                return Ok(());
            }
            guard.epoch += 1;
            let plan = guard.begin_restore_running();
            (plan, guard.epoch)
        };

        let result = plan.execute().await;
        let mut guard = self.inner.lock().await;
        if guard.epoch != epoch {
            return Ok(());
        }
        guard.apply_start_result(result);
        guard.forget_left_tracker(&plan.tracker_url);
        self.publish(&guard);
        Ok(())
    }

    pub async fn restore_snapshot(&self, stats: FakerStats) {
        let mut guard = self.inner.lock().await;
        guard.restore_runtime(stats);
        self.publish(&guard);
    }

    /// Restored running session whose announce is queued (see [`Self::restore_running`]): it is
    /// shown as starting and the schedulers, which only update running sessions, leave it alone
    /// until then (no second announce in parallel). Returns whether it was marked.
    pub async fn mark_pending_start(&self) -> bool {
        let mut guard = self.inner.lock().await;
        let marked = matches!(guard.stats.state, FakerState::Running);
        if marked {
            guard.stats.state = FakerState::Starting;
            guard.restore_pending = true;
            self.publish(&guard);
        }
        marked
    }

    /// `epoch` is the one of the update that met the condition: a start, a pause or a stop asked
    /// since then wins.
    async fn apply_post_stop_action(&self, epoch: u64) {
        let mut guard = self.inner.lock().await;
        if guard.epoch != epoch {
            return;
        }
        match guard.config.post_stop_action {
            PostStopAction::Idle => {
                log_info!("Stop condition met, idling (post_stop_action=idle)");
                guard.stats.stop_condition_met = true;
                guard.stats.is_idling = true;
                guard.stats.idling_reason = Some("stop_condition_met".to_string());
                guard.stats.current_upload_rate = 0.0;
                guard.stats.current_download_rate = 0.0;
            }
            PostStopAction::StopSeeding | PostStopAction::DeleteInstance => {
                log_info!("Stop condition met, stopping faker");
                guard.stats.stop_condition_met = true;
                let plan = guard.begin_stop();
                self.publish(&guard);
                drop(guard);
                if let Some(plan) = plan {
                    self.finish_stop(plan).await;
                }
            }
        }
    }

    /// Regular update: transfer stats, scrape and periodic announce when due.
    pub async fn update(&self) -> Result<()> {
        self.run_update(true).await
    }

    /// Like [`Self::update`] but never sends the periodic announce.
    pub async fn update_stats_only(&self) -> Result<()> {
        self.run_update(false).await
    }

    async fn run_update(&self, with_announce: bool) -> Result<()> {
        let now = Instant::now();
        let (outcome, epoch) = {
            let mut guard = self.inner.lock().await;
            // The caller's snapshot may be outdated (stopped or paused since)
            if !matches!(guard.stats.state, FakerState::Running) {
                return Ok(());
            }
            (guard.tick(now), guard.epoch)
        };

        let announce_due = with_announce && outcome.announce_due;
        if outcome.completed || outcome.scrape_due || outcome.stop || announce_due {
            let this = self.clone();
            return Self::detached(async move {
                this.finish_update(now, outcome, announce_due, epoch).await;
                Ok(())
            })
            .await;
        }

        self.publish(&*self.inner.lock().await);
        Ok(())
    }

    /// The part of an update that talks to the tracker.
    async fn finish_update(
        &self,
        now: Instant,
        outcome: UpdateOutcome,
        announce_due: bool,
        epoch: u64,
    ) {
        if outcome.completed {
            let plan = self.inner.lock().await.build_announce_plan(TrackerEvent::Completed);
            let result = plan.execute().await;
            let mut guard = self.inner.lock().await;
            guard.apply_completed_announce_result(result);
            guard.forget_left_tracker(&plan.tracker_url);
        }

        if outcome.scrape_due {
            let plan = self.inner.lock().await.build_scrape_plan();
            let result = plan.execute().await;
            let mut guard = self.inner.lock().await;
            if guard.epoch == epoch {
                guard.apply_scrape_result(&result, now);
            }
        }

        // A scrape error may have stopped the faker (TrackerErrorAction::Stop)
        let stopped = {
            let guard = self.inner.lock().await;
            guard.epoch != epoch || matches!(guard.stats.state, FakerState::Stopped)
        };

        if announce_due && !stopped {
            let plan = self.inner.lock().await.build_periodic_announce_plan();
            let result = plan.execute().await;
            let mut guard = self.inner.lock().await;
            if guard.epoch == epoch {
                guard.apply_periodic_announce_result(result);
                guard.forget_left_tracker(&plan.tracker_url);
            }
        }

        if outcome.stop && !stopped {
            self.apply_post_stop_action(epoch).await;
        }

        self.publish(&*self.inner.lock().await);
    }

    pub async fn scrape(&self) -> Result<crate::protocol::ScrapeResponse> {
        let (plan, epoch) = {
            let guard = self.inner.lock().await;
            (guard.build_scrape_plan(), guard.epoch)
        };
        let result = plan.execute().await;
        let now = Instant::now();
        let mut guard = self.inner.lock().await;
        if guard.epoch == epoch {
            guard.apply_scrape_result(&result, now);
        }
        self.publish(&guard);
        result
    }

    pub async fn update_config(
        &self,
        config: FakerConfig,
        http_client: Option<reqwest::Client>,
    ) -> Result<()> {
        let mut guard = self.inner.lock().await;
        let result = guard.update_config(config, http_client);
        self.publish(&guard);
        result
    }

    pub async fn set_initial_uploaded(&self, uploaded: u64) {
        let mut guard = self.inner.lock().await;
        guard.set_initial_uploaded(uploaded);
        self.publish(&guard);
    }

    /// Replace the HTTP client used for tracker traffic.
    pub async fn set_http_client(&self, http_client: Option<reqwest::Client>) -> Result<()> {
        let mut guard = self.inner.lock().await;
        guard.set_http_client(http_client)
    }

    pub async fn can_retry_tracker(&self) -> bool {
        let guard = self.inner.lock().await;
        guard.can_retry_tracker()
    }

    pub async fn tracker_retry_due_now(&self) -> bool {
        let guard = self.inner.lock().await;
        guard.tracker_retry_due_now()
    }

    pub async fn peer_id(&self) -> String {
        let guard = self.inner.lock().await;
        guard.peer_id().to_string()
    }

    pub async fn peer_id_bytes(
        &self,
    ) -> std::result::Result<[u8; 20], crate::protocol::PeerProtocolError> {
        let peer_id = self.peer_id().await;
        peer_id_to_array(&peer_id)
    }

    pub async fn info_hash(&self) -> [u8; 20] {
        let guard = self.inner.lock().await;
        guard.info_hash()
    }

    /// Peers of the last answer of each tracker
    pub async fn known_peers(&self) -> Vec<SocketAddr> {
        let guard = self.inner.lock().await;
        let extra = guard.extra_peers.iter().flat_map(|(_, peers)| peers);
        guard.known_peers.iter().chain(extra).copied().collect()
    }

    pub async fn set_extra_peers(&self, tracker_url: &str, peers: Vec<SocketAddr>) {
        let mut guard = self.inner.lock().await;
        guard.extra_peers.retain(|(url, _)| url != tracker_url);
        guard.extra_peers.push((tracker_url.to_string(), peers));
    }

    /// Forgets the peers of the trackers that are not in this list
    pub async fn keep_extra_peers(&self, tracker_urls: &[String]) {
        let mut guard = self.inner.lock().await;
        guard.extra_peers.retain(|(url, _)| tracker_urls.contains(url));
    }

    /// Trackers to announce to in addition to the first one: none while the torrent does not run
    pub async fn extra_trackers(&self) -> Vec<String> {
        let guard = self.inner.lock().await;
        if matches!(guard.stats.state, FakerState::Running | FakerState::Idle) {
            guard.torrent.extra_trackers()
        } else {
            Vec::new()
        }
    }

    /// Announce to another tracker than the first one, without any effect on the session
    pub async fn announce_to(
        &self,
        tracker_url: &str,
        event: TrackerEvent,
    ) -> std::result::Result<AnnounceResponse, crate::protocol::TrackerError> {
        let (client, request) = {
            let guard = self.inner.lock().await;
            let request =
                AnnounceRequest { tracker_id: None, ..guard.build_announce_request(event) };
            (Arc::clone(&guard.tracker_client), request)
        };
        let _slot = crate::tracker_gate::acquire(tracker_url).await;
        client.announce(tracker_url, &request).await
    }

    pub async fn effective_port(&self) -> u16 {
        let guard = self.inner.lock().await;
        guard.port()
    }

    pub async fn set_runtime_port(&self, port: u16) {
        let mut guard = self.inner.lock().await;
        guard.config.port = port;
        self.publish(&guard);
    }

    pub async fn is_peer_connectable(&self) -> bool {
        let guard = self.inner.lock().await;
        handle_is_connectable(guard.stats.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn restored_running_session_waits_as_starting_until_announced() {
        let torrent = Arc::new(TorrentInfo {
            info_hash: [12u8; 20],
            announce: "https://tracker.test/announce".to_string(),
            announce_list: None,
            name: "pending".to_string(),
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
        });
        let Ok(faker) = RatioFaker::new(torrent, FakerConfig::default(), None) else {
            unreachable!("valid faker")
        };
        let handle = RatioFakerHandle::new(faker);

        let mut stats = handle.stats_snapshot();
        stats.state = FakerState::Running;
        stats.elapsed_time = Duration::from_mins(1);
        handle.restore_snapshot(stats.clone()).await;
        assert!(handle.mark_pending_start().await);
        assert!(matches!(handle.stats_snapshot().state, FakerState::Starting));

        // Also when it was cut during its first announce: left "running" without any announce
        // planned, it would never be announced
        stats.elapsed_time = Duration::ZERO;
        handle.restore_snapshot(stats.clone()).await;
        assert!(handle.mark_pending_start().await);
        assert!(handle.start_or_restore().await.is_ok());
        assert_eq!(handle.state(), FakerState::Running);
        assert!(handle.stats_snapshot().next_announce.is_some());

        // Saved while stopping (shutdown cut short): restored as stopped
        stats.state = FakerState::Stopping;
        handle.restore_snapshot(stats).await;
        assert!(matches!(handle.stats_snapshot().state, FakerState::Stopped));
    }

    /// Local tracker answering every announce after `delay`.
    #[cfg(not(target_arch = "wasm32"))]
    async fn slow_tracker_handle(delay: Duration) -> RatioFakerHandle {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let Ok(listener) = tokio::net::TcpListener::bind("127.0.0.1:0").await else {
            unreachable!("bind")
        };
        let Ok(addr) = listener.local_addr() else { unreachable!("addr") };
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    tokio::time::sleep(delay).await;
                    let body = "d8:completei1e10:incompletei1e8:intervali1800e\
5:peers6:\x01\x02\x03\x04\x1a\x5010:tracker id3:olde";
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                });
            }
        });

        let torrent = Arc::new(TorrentInfo {
            info_hash: [13u8; 20],
            announce: format!("http://{addr}/announce"),
            announce_list: None,
            name: "slow".to_string(),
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
        });
        let Ok(faker) = RatioFaker::new(torrent, FakerConfig::default(), None) else {
            unreachable!("valid faker")
        };
        RatioFakerHandle::new(faker)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn late_start_answer_does_not_revive_a_stopped_faker() {
        let handle = slow_tracker_handle(Duration::from_millis(300)).await;
        let starting = handle.clone();
        let start = tokio::spawn(async move { starting.start().await });
        tokio::time::sleep(Duration::from_millis(50)).await;

        let stopping = handle.clone();
        let stop = tokio::spawn(async move { stopping.stop().await });
        while !start.is_finished() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!matches!(handle.stats_snapshot().state, FakerState::Running));

        let _ = stop.await;
        assert!(matches!(handle.stats_snapshot().state, FakerState::Stopped));
        assert!(handle.stats_snapshot().next_announce.is_none());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn late_answer_of_a_tracker_that_was_left_is_not_the_one_of_the_new_tracker() {
        let handle = slow_tracker_handle(Duration::from_millis(300)).await;
        let starting = handle.clone();
        let start = tokio::spawn(async move { starting.start().await });
        tokio::time::sleep(Duration::from_millis(100)).await;

        let torrent = Arc::clone(handle.inner.lock().await.get_torrent());
        let urls = ["https://new.test/announce".to_string()];
        handle.set_torrent(Arc::new(torrent.with_trackers(&urls).unwrap())).await;
        assert!(start.await.unwrap().is_ok());

        assert_eq!(handle.state(), FakerState::Running);
        assert_eq!(handle.known_peers().await, Vec::<SocketAddr>::new());
        let plan = handle.inner.lock().await.build_periodic_announce_plan();
        assert_eq!(plan.tracker_url, urls[0]);
        assert!(matches!(plan.request.event, TrackerEvent::Started));
        assert_eq!(plan.request.tracker_id, None);
    }

    #[test]
    fn the_tracker_id_of_any_announce_is_sent_back() {
        let mut faker = sample_faker(31, FakerConfig::default());
        let with_id = |id: Option<&str>| AnnounceResponse {
            tracker_id: id.map(ToString::to_string),
            ..announce_ok()
        };
        faker.apply_periodic_announce_result(Ok(with_id(Some("one"))));
        assert_eq!(faker.tracker_id.as_deref(), Some("one"));
        // Not repeated: still the same
        faker.apply_periodic_announce_result(Ok(with_id(None)));
        assert_eq!(faker.tracker_id.as_deref(), Some("one"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn cancelled_stop_still_ends_stopped() {
        let handle = slow_tracker_handle(Duration::from_millis(200)).await;
        let _ = handle.start().await;
        let cancelled = tokio::time::timeout(Duration::from_millis(50), handle.stop()).await;
        assert!(cancelled.is_err());
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(matches!(handle.stats_snapshot().state, FakerState::Stopped));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_request_dropped_on_the_way_does_not_leave_the_session_half_started() {
        let cut = Duration::from_millis(50);
        let handle = slow_tracker_handle(Duration::from_millis(200)).await;
        assert!(tokio::time::timeout(cut, handle.start()).await.is_err());
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(handle.state(), FakerState::Running);
        assert!(handle.stats_snapshot().next_announce.is_some());

        // Taken back after a restart
        let mut stats = handle.stats_snapshot();
        stats.elapsed_time = Duration::from_mins(1);
        handle.restore_snapshot(stats).await;
        assert!(handle.mark_pending_start().await);
        assert!(tokio::time::timeout(cut, handle.start_or_restore()).await.is_err());
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(handle.state(), FakerState::Running);
        assert!(handle.stats_snapshot().next_announce.is_some());

        // Stopped by its limit, during an update asked by a page
        {
            let mut guard = handle.inner.lock().await;
            guard.config.stop_at_seed_time = Some(0);
            guard.config.post_stop_action = PostStopAction::StopSeeding;
        }
        assert!(tokio::time::timeout(cut, handle.update_stats_only()).await.is_err());
        assert_eq!(handle.state(), FakerState::Stopping);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(handle.state(), FakerState::Stopped);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_second_start_or_stop_is_not_announced_again() {
        let handle = slow_tracker_handle(Duration::from_millis(200)).await;
        let (first, second) = tokio::join!(handle.start(), handle.start_or_restore());
        assert!(first.is_ok() && second.is_ok());
        assert_eq!(handle.stats_snapshot().announce_count, 1);

        let epoch = handle.inner.lock().await.epoch;
        let (first, second) = tokio::join!(handle.stop(), handle.stop());
        assert!(first.is_ok() && second.is_ok());
        assert_eq!(handle.state(), FakerState::Stopped);
        assert_eq!(handle.stats_snapshot().announce_count, 2);
        // The second one waited for the first instead of beginning another
        assert_eq!(handle.inner.lock().await.epoch, epoch + 1);
    }

    #[test]
    fn a_torrent_stopped_by_hand_during_an_error_stays_stopped_after_a_restart() {
        let stop = FakerConfig {
            tracker_error_action: TrackerErrorAction::Stop,
            ..FakerConfig::default()
        };
        for config in [FakerConfig::default(), stop.clone()] {
            let mut faker = sample_faker(32, config.clone());
            faker.stats.state = FakerState::Running;
            faker.stats.tracker_error = Some("Tracker unavailable".to_string());
            assert!(faker.begin_stop().is_some());
            faker.apply_stop_result(Err(http_error()));

            let mut restored = sample_faker(32, config);
            restored.restore_runtime(faker.stats_snapshot());
            assert!(!restored.can_retry_tracker());
            assert_eq!(restored.stats.tracker_retry_at_ms, None);
        }

        // Stopped by the error itself: still taken back
        let mut faker = sample_faker(33, stop.clone());
        faker.stats.state = FakerState::Running;
        faker.apply_tracker_error(&http_error());
        let mut restored = sample_faker(33, stop);
        restored.restore_runtime(faker.stats_snapshot());
        assert!(restored.can_retry_tracker());
    }

    #[test]
    fn another_client_is_announced_as_a_new_peer() {
        let mut faker = sample_faker(34, FakerConfig::default());
        faker.apply_start_result(Ok(announce_ok()));
        faker.tracker_id = Some("old".to_string());
        let event = |faker: &RatioFaker| faker.build_periodic_announce_plan().request.event;
        assert!(matches!(event(&faker), TrackerEvent::None));

        let config = FakerConfig {
            client_type: ClientType::new("transmission".to_string()),
            client_version: None,
            ..FakerConfig::default()
        };
        faker.update_config(config, None).unwrap();
        assert!(matches!(event(&faker), TrackerEvent::Started));
        assert_eq!(faker.build_periodic_announce_plan().request.tracker_id, None);
    }

    #[test]
    fn a_limit_changed_while_the_torrent_is_not_idling_is_followed() {
        let config = FakerConfig {
            stop_at_ratio: Some(2.0),
            completion_percent: 100.0,
            ..FakerConfig::default()
        };
        // Paused, then with a tracker error: the idling is no longer shown
        for state in [FakerState::Paused, FakerState::Running] {
            let mut faker = sample_faker(74, config.clone());
            faker.stats.state = state;
            faker.stats.ratio = 3.0;
            faker.stats.stop_condition_met = true;
            let lifted = FakerConfig { stop_at_ratio: Some(5.0), ..config.clone() };
            faker.update_config(lifted, None).unwrap();
            assert!(!faker.stats.stop_condition_met);
        }

        // Held, then told to stop at the limit instead
        let mut faker = sample_faker(75, config.clone());
        faker.stats.state = FakerState::Running;
        faker.set_initial_uploaded(4096);
        faker.stats.stop_condition_met = true;
        faker.stats.is_idling = true;
        faker.stats.idling_reason = Some("stop_condition_met".to_string());
        let stops = FakerConfig { post_stop_action: PostStopAction::StopSeeding, ..config };
        faker.update_config(stops, None).unwrap();
        assert!(faker.tick(Instant::now()).stop);
    }

    #[test]
    fn a_huge_time_left_is_not_a_panic() {
        let mut stats = sample_faker(76, FakerConfig::default()).stats_snapshot();
        stats.left = u64::MAX;
        stats.average_download_rate = 1e-300;
        let config = FakerConfig::default();
        RatioFaker::update_progress_and_eta_with_size(&mut stats, &config, u64::MAX);
        assert_eq!(stats.eta_download_completion, None);
    }

    #[test]
    fn changing_a_setting_keeps_the_others() {
        let config = FakerConfig { upload_rate: 10.0, port: 5000, ..FakerConfig::default() };
        let next = config.with_changes(&serde_json::json!({ "upload_rate": 0 })).unwrap();
        assert!(next.upload_rate.abs() < f64::EPSILON);
        assert_eq!((next.port, next.target_upload_rate), (5000, None));
        assert!(config.with_changes(&serde_json::json!({ "upload_rate": "x" })).is_err());
    }

    #[test]
    fn the_target_follows_a_rate_changed_with_progressive_rates() {
        let config = FakerConfig {
            progressive_rates: true,
            target_upload_rate: Some(50.0),
            target_download_rate: Some(80.0),
            ..FakerConfig::default()
        };
        let next = config.with_changes(&serde_json::json!({ "upload_rate": 1.1 })).unwrap();
        assert_eq!((next.target_upload_rate, next.target_download_rate), (Some(1.1), Some(80.0)));
        let both = serde_json::json!({ "upload_rate": 5, "target_upload_rate": 9 });
        assert_eq!(config.with_changes(&both).unwrap().target_upload_rate, Some(9.0));
    }

    #[tokio::test]
    async fn only_an_active_session_is_paused_and_a_paused_one_resumed() {
        let handle = RatioFakerHandle::new(sample_faker(81, FakerConfig::default()));
        assert!(handle.pause_active().await.is_err());
        assert!(handle.resume_paused().await.is_err());
        assert_eq!(handle.state(), FakerState::Stopped);

        handle.inner.lock().await.stats.state = FakerState::Running;
        for _ in 0..2 {
            handle.pause_active().await.unwrap();
            assert_eq!(handle.state(), FakerState::Paused);
        }
        for _ in 0..2 {
            handle.resume_paused().await.unwrap();
            assert_eq!(handle.state(), FakerState::Running);
        }
    }

    #[tokio::test]
    async fn a_start_during_the_automatic_stop_wins() {
        let handle = slow_tracker_handle(Duration::from_millis(300)).await;
        {
            let mut guard = handle.inner.lock().await;
            guard.stats.state = FakerState::Running;
            guard.config.stop_at_seed_time = Some(0);
            guard.config.post_stop_action = PostStopAction::StopSeeding;
        }
        let updating = handle.clone();
        let update = tokio::spawn(async move { updating.update_stats_only().await });
        while handle.inner.lock().await.stats.state != FakerState::Stopping {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        handle.inner.lock().await.config.stop_at_seed_time = None;
        handle.start().await.unwrap();
        update.await.unwrap().unwrap();
        assert_eq!(handle.state(), FakerState::Running);
    }

    #[test]
    fn a_new_stop_ratio_drops_the_precomputed_one() {
        let config = FakerConfig {
            randomize_ratio: true,
            stop_at_ratio: Some(9.0),
            effective_stop_at_ratio: Some(9.4),
            ..FakerConfig::default()
        };
        let next = config.with_changes(&serde_json::json!({ "stop_at_ratio": 5 })).unwrap();
        assert_eq!((next.stop_at_ratio, next.effective_stop_at_ratio), (Some(5.0), None));
        let other = config.with_changes(&serde_json::json!({ "port": 1 })).unwrap();
        assert_eq!(other.effective_stop_at_ratio, Some(9.4));
    }

    #[test]
    fn a_drawn_stop_ratio_survives_the_other_changes() {
        let config = FakerConfig {
            randomize_ratio: true,
            random_ratio_range_percent: 50.0,
            stop_at_ratio: Some(4.0),
            ..FakerConfig::default()
        };
        let mut faker = sample_faker(71, config.clone());
        let drawn = faker.stats.effective_stop_at_ratio;
        for port in 1..20 {
            faker.update_config(FakerConfig { port, ..config.clone() }, None).unwrap();
            assert_eq!(faker.stats.effective_stop_at_ratio, drawn);
        }
    }

    #[test]
    fn a_torrent_held_by_a_limit_goes_on_when_the_limit_is_lifted() {
        let config = FakerConfig { stop_at_ratio: Some(2.0), ..FakerConfig::default() };
        let mut faker = sample_faker(73, config.clone());
        faker.stats.state = FakerState::Running;
        faker.stats.ratio = 3.0;
        faker.stats.stop_condition_met = true;
        faker.stats.is_idling = true;
        faker.stats.idling_reason = Some("stop_condition_met".to_string());

        // Another setting, or a limit still too low: it stays held
        faker.update_config(FakerConfig { port: 7000, ..config.clone() }, None).unwrap();
        assert!(faker.stats.stop_condition_met && faker.stats.is_idling);
        let low = FakerConfig { stop_at_ratio: Some(2.5), ..config.clone() };
        faker.update_config(low, None).unwrap();
        assert!(faker.stats.stop_condition_met);

        faker.update_config(FakerConfig { stop_at_ratio: None, ..config }, None).unwrap();
        assert!(!faker.stats.stop_condition_met && !faker.stats.is_idling);
        assert_eq!(faker.stats.idling_reason, None);
    }

    #[test]
    fn changing_a_setting_never_moves_a_download() {
        let config = FakerConfig { completion_percent: 40.0, ..FakerConfig::default() };
        let mut faker = sample_faker(72, config.clone());
        let size = faker.torrent.total_size;
        faker.stats.left = size / 3 + 1;
        faker.stats.torrent_completion = ((size - faker.stats.left) as f64 / size as f64) * 100.0;
        let left = faker.stats.left;
        let live = faker.stats.torrent_completion;
        let same = FakerConfig { completion_percent: live, port: 7000, ..config.clone() };
        faker.update_config(same, None).unwrap();
        assert_eq!(faker.stats.left, left);
        faker.update_config(FakerConfig { completion_percent: 100.0, ..config }, None).unwrap();
        assert_eq!(faker.stats.left, 0);
    }

    #[test]
    fn a_target_equal_to_the_rate_is_climbed_to_from_half() {
        assert!((RatioFaker::ramp_start(50.0, 50.0) - 25.0).abs() < f64::EPSILON);
        assert!((RatioFaker::ramp_start(20.0, 50.0) - 20.0).abs() < f64::EPSILON);
        assert!(RatioFaker::ramp_start(0.0, 0.0).abs() < f64::EPSILON);
    }

    #[test]
    fn history_keeps_only_the_last_points() {
        let mut history: Vec<u64> = (0..70).collect();
        RatioFaker::add_to_history(&mut history, 70);
        assert_eq!(history.len(), HISTORY_LEN);
        assert_eq!(history.first(), Some(&11));
        assert_eq!(history.last(), Some(&70));

        let mut short = vec![1.0, 2.0];
        RatioFaker::add_to_history(&mut short, 3.0);
        assert_eq!(short, vec![1.0, 2.0, 3.0]);
    }

    #[test]
    fn test_faker_config_default() {
        let config = FakerConfig::default();
        assert_eq!(config.upload_rate, 50.0);
        assert_eq!(config.download_rate, 100.0);
        assert!(!config.vpn_port_sync);
        assert_eq!(config.update_interval_seconds, 5);
    }

    #[test]
    fn a_preset_without_client_takes_the_default_client_and_keeps_its_port() {
        let default = crate::default_client_definition();
        let preset = PresetSettings {
            port: Some(1234),
            selected_client_version: Some("0.0.1".to_string()),
            use_latest_client_version: Some(false),
            ..PresetSettings::default()
        };
        let config: FakerConfig = preset.into();
        assert_eq!(config.client_type.id(), default.id);
        assert_eq!(config.client_version, Some(default.default_version.clone()));
        // The port of the preset is kept without client too
        assert_eq!(config.port, 1234);
        let no_port: FakerConfig = PresetSettings::default().into();
        assert_eq!(no_port.port, default.default_port.unwrap_or(6881));

        // A client that no longer exists counts as no client
        let deleted = PresetSettings {
            selected_client: Some(ClientType::new("deleted-client")),
            port: Some(1234),
            ..PresetSettings::default()
        };
        let config: FakerConfig = deleted.into();
        assert_eq!(config.client_type.id(), default.id);
        assert_eq!(config.port, 1234);
    }

    #[test]
    fn a_preset_client_brings_its_own_version_and_port() {
        let transmission = crate::client_definition("transmission");
        assert!(transmission.is_some());
        let Some(transmission) = transmission else {
            return;
        };
        let oldest = transmission.versions.last().cloned();
        let preset = |port, version: Option<String>, latest| PresetSettings {
            selected_client: Some(ClientType::new("transmission")),
            selected_client_version: version,
            use_latest_client_version: latest,
            port,
            ..PresetSettings::default()
        };

        // No port in the preset: the port of the client
        let config: FakerConfig = preset(None, None, None).into();
        assert_eq!(config.port, transmission.default_port.unwrap_or(6881));
        assert_eq!(config.client_version, transmission.versions.first().cloned());
        // The port of the preset wins over the port of the client
        let config: FakerConfig = preset(Some(7000), None, None).into();
        assert_eq!(config.port, 7000);
        // A pinned version is kept, otherwise the newest one is used
        let config: FakerConfig = preset(None, oldest.clone(), Some(false)).into();
        assert_eq!(config.client_version, oldest);
        let config: FakerConfig = preset(None, oldest, Some(true)).into();
        assert_eq!(config.client_version, transmission.versions.first().cloned());
        // A pinned version the client no longer lists falls back on the newest one
        let config: FakerConfig = preset(None, Some("0.0.1".to_string()), Some(false)).into();
        assert_eq!(config.client_version, transmission.versions.first().cloned());
    }

    #[test]
    fn with_default_client_sets_the_client_version_and_port() {
        let default = crate::default_client_definition();
        let config = FakerConfig { port: 1, ..FakerConfig::default() }.with_default_client();
        assert_eq!(config.client_type.id(), default.id);
        assert_eq!(config.client_version, Some(default.default_version));
        assert_eq!(config.port, default.default_port.unwrap_or(6881));
    }

    #[test]
    fn test_preset_settings_to_faker_config_defaults() {
        let preset = PresetSettings::default();
        let config: FakerConfig = preset.into();

        assert_eq!(config.upload_rate, 50.0);
        assert_eq!(config.download_rate, 100.0);
        assert_eq!(config.port, 6881);
        assert!(!config.vpn_port_sync);
        assert_eq!(config.client_type, ClientType::new("qbittorrent"));
        assert_eq!(config.completion_percent, 100.0);
        assert!(config.randomize_rates);
        assert_eq!(config.random_range_percent, 20.0);
        assert!(!config.randomize_ratio);
        assert_eq!(config.random_ratio_range_percent, 10.0);
        assert!(config.stop_at_ratio.is_none());
        assert!(config.stop_at_uploaded.is_none());
        assert!(!config.progressive_rates);
        assert_eq!(config.update_interval_seconds, 5);
    }

    #[test]
    fn test_preset_settings_to_faker_config_with_values() {
        let preset = PresetSettings {
            upload_rate: Some(100.0),
            download_rate: Some(200.0),
            port: Some(51413),
            vpn_port_sync: Some(true),
            selected_client: Some(ClientType::new("transmission")),
            completion_percent: Some(50.0),
            randomize_rates: Some(false),
            stop_at_ratio_enabled: Some(true),
            stop_at_ratio: Some(2.5),
            stop_at_uploaded_enabled: Some(true),
            stop_at_uploaded_gb: Some(10.0),
            stop_at_seed_time_enabled: Some(true),
            stop_at_seed_time_hours: Some(24.0),
            progressive_rates_enabled: Some(true),
            target_upload_rate: Some(500.0),
            progressive_duration_hours: Some(2.0),
            update_interval_seconds: Some(30),
            ..Default::default()
        };
        let config: FakerConfig = preset.into();

        assert_eq!(config.upload_rate, 100.0);
        assert_eq!(config.download_rate, 200.0);
        assert_eq!(config.port, 51413);
        assert!(config.vpn_port_sync);
        assert_eq!(config.client_type, ClientType::new("transmission"));
        assert_eq!(config.completion_percent, 50.0);
        assert!(!config.randomize_rates);
        assert_eq!(config.stop_at_ratio, Some(2.5));
        // 10 GB in bytes
        assert_eq!(config.stop_at_uploaded, Some(10 * 1024 * 1024 * 1024));
        // 24 hours in seconds
        assert_eq!(config.stop_at_seed_time, Some(24 * 3600));
        assert!(config.progressive_rates);
        assert_eq!(config.target_upload_rate, Some(500.0));
        // 2 hours in seconds
        assert_eq!(config.progressive_duration, 2 * 3600);
        assert_eq!(config.update_interval_seconds, 30);
    }

    #[test]
    fn test_preset_settings_size_limits_use_the_interface_names() {
        let json = r#"{"stopAtUploadedEnabled":true,"stopAtUploadedGB":10.0,
            "stopAtDownloadedEnabled":true,"stopAtDownloadedGB":2.0}"#;
        let preset: PresetSettings = serde_json::from_str(json).unwrap_or_default();
        assert_eq!(preset.stop_at_uploaded_gb, Some(10.0));
        assert_eq!(preset.stop_at_downloaded_gb, Some(2.0));

        let config: FakerConfig = preset.clone().into();
        assert_eq!(config.stop_at_uploaded, Some(10 * 1024 * 1024 * 1024));
        assert_eq!(config.stop_at_downloaded, Some(2 * 1024 * 1024 * 1024));

        let saved = serde_json::to_value(&preset).unwrap_or_default();
        assert_eq!(saved["stopAtUploadedGB"], 10.0);
        assert_eq!(saved["stopAtDownloadedGB"], 2.0);
        assert!(saved.get("stopAtUploadedGb").is_none());
    }

    #[test]
    fn test_preset_settings_keep_the_scrape_interval() {
        let preset: PresetSettings =
            serde_json::from_str(r#"{"scrapeInterval":120}"#).unwrap_or_default();
        assert_eq!(preset.scrape_interval, Some(120.0));
        let config: FakerConfig = preset.clone().into();
        assert_eq!(config.scrape_interval, 120);

        let saved = serde_json::to_value(&preset).unwrap_or_default();
        assert_eq!(saved["scrapeInterval"], 120.0);

        let missing: FakerConfig = PresetSettings::default().into();
        assert_eq!(missing.scrape_interval, 60);
        let invalid: FakerConfig =
            PresetSettings { scrape_interval: Some(0.0), ..PresetSettings::default() }.into();
        assert_eq!(invalid.scrape_interval, 60);
    }

    #[test]
    fn test_preset_settings_still_read_the_old_size_limit_names() {
        let json = r#"{"stopAtUploadedGb":5.0,"stopAtDownloadedGb":1.0}"#;
        let preset: PresetSettings = serde_json::from_str(json).unwrap_or_default();
        assert_eq!(preset.stop_at_uploaded_gb, Some(5.0));
        assert_eq!(preset.stop_at_downloaded_gb, Some(1.0));
    }

    #[test]
    fn test_preset_settings_disabled_stop_conditions() {
        let preset = PresetSettings {
            stop_at_ratio_enabled: Some(false),
            stop_at_ratio: Some(2.0),
            stop_at_uploaded_enabled: Some(false),
            stop_at_uploaded_gb: Some(50.0),
            ..Default::default()
        };
        let config: FakerConfig = preset.into();

        // Even though values are set, they should be None because enabled is false
        assert!(config.stop_at_ratio.is_none());
        assert!(config.stop_at_uploaded.is_none());
    }

    #[test]
    fn test_faker_config_deserializes_missing_vpn_port_sync_as_false() {
        let json = r#"{
            "upload_rate": 50.0,
            "download_rate": 100.0,
            "port": 6881,
            "client_type": "qbittorrent",
            "client_version": null,
            "initial_uploaded": 0,
            "initial_downloaded": 0,
            "completion_percent": 100.0,
            "num_want": 50,
            "randomize_rates": true,
            "random_range_percent": 20.0,
            "randomize_ratio": false,
            "random_ratio_range_percent": 10.0,
            "stop_at_ratio": null,
            "effective_stop_at_ratio": null,
            "stop_at_uploaded": null,
            "stop_at_downloaded": null,
            "stop_at_seed_time": null,
            "idle_when_no_leechers": false,
            "idle_when_no_seeders": false,
            "scrape_interval": 60,
            "progressive_rates": false,
            "target_upload_rate": null,
            "target_download_rate": null,
            "progressive_duration": 3600
        }"#;

        let parsed = serde_json::from_str::<FakerConfig>(json);
        assert!(parsed.is_ok());
        let parsed = parsed.unwrap_or_default();
        assert!(!parsed.vpn_port_sync);
    }

    #[test]
    fn update_config_uses_precomputed_effective_stop_ratio() {
        let torrent = Arc::new(TorrentInfo {
            info_hash: [7u8; 20],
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
        });

        let faker = RatioFaker::new(
            torrent,
            FakerConfig {
                stop_at_ratio: Some(2.0),
                randomize_ratio: true,
                effective_stop_at_ratio: Some(1.8689),
                ..FakerConfig::default()
            },
            None,
        );
        assert!(faker.is_ok());
        let mut faker = faker.unwrap_or_else(|_| panic!("failed to create faker"));

        let updated = faker.update_config(
            FakerConfig {
                stop_at_ratio: Some(2.0),
                randomize_ratio: true,
                effective_stop_at_ratio: Some(1.8689),
                ..FakerConfig::default()
            },
            None,
        );
        assert!(updated.is_ok());

        assert_eq!(faker.config.stop_at_ratio, Some(1.8689));
        assert_eq!(faker.stats.effective_stop_at_ratio, Some(1.8689));
    }

    #[test]
    fn start_resets_session_stats_but_keeps_cumulative_ratio_progress() {
        let torrent = Arc::new(TorrentInfo {
            info_hash: [9u8; 20],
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
        });

        let faker = RatioFaker::new(
            torrent,
            FakerConfig {
                initial_uploaded: 10 * 1024,
                initial_downloaded: 5 * 1024,
                completion_percent: 100.0,
                stop_at_ratio: Some(20.0),
                ..FakerConfig::default()
            },
            None,
        );
        assert!(faker.is_ok());
        let mut faker = faker.unwrap_or_else(|_| panic!("failed to create faker"));

        faker.stats.session_uploaded = 1234;
        faker.stats.session_downloaded = 567;
        faker.stats.session_ratio = 1.5;
        faker.stats.ratio_progress = 42.0;
        faker.stats.announce_count = 9;

        let plan = faker.begin_start();
        assert!(plan.is_some());
        assert_eq!(faker.stats.session_uploaded, 0);
        assert_eq!(faker.stats.session_downloaded, 0);
        assert_eq!(faker.stats.session_ratio, 0.0);
        assert_eq!(faker.stats.ratio_progress, 50.0);
        assert_eq!(faker.stats.announce_count, 0);
        assert!(faker.stats.ratio > 0.0);
        assert!(!faker.check_stop_conditions(&faker.stats));
    }

    #[test]
    fn tick_stops_without_extra_transfer_when_condition_already_met() {
        let torrent = Arc::new(TorrentInfo {
            info_hash: [11u8; 20],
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
        });

        let faker = RatioFaker::new(
            torrent,
            FakerConfig {
                stop_at_ratio: Some(1.0),
                initial_uploaded: 2048,
                completion_percent: 100.0,
                ..FakerConfig::default()
            },
            None,
        );
        assert!(faker.is_ok());
        let mut faker = faker.unwrap_or_else(|_| panic!("failed to create faker"));

        faker.stats.state = FakerState::Running;
        faker.stats.ratio = 2.0;
        faker.last_update =
            faker.last_update.checked_sub(Duration::from_secs(5)).unwrap_or_else(Instant::now);

        let uploaded_before = faker.stats.uploaded;
        let downloaded_before = faker.stats.downloaded;

        let outcome = faker.tick(Instant::now());

        assert!(outcome.stop);
        assert_eq!(faker.stats.uploaded, uploaded_before);
        assert_eq!(faker.stats.downloaded, downloaded_before);
        assert_eq!(faker.stats.current_upload_rate, 0.0);
        assert_eq!(faker.stats.current_download_rate, 0.0);
    }

    #[test]
    fn tracker_error_message_marks_missing_torrents_as_invalid() {
        let message = RatioFaker::tracker_error_message(&TrackerError::TrackerFailure(
            "Torrent not registered here".to_string(),
        ));

        assert_eq!(message, "Torrent not found on tracker");
    }

    fn sample_faker(hash: u8, config: FakerConfig) -> RatioFaker {
        let torrent = Arc::new(TorrentInfo {
            info_hash: [hash; 20],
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
        });

        RatioFaker::new(torrent, config, None).unwrap_or_else(|_| panic!("failed to create faker"))
    }

    fn http_error() -> FakerError {
        FakerError::TrackerError(TrackerError::HttpError("connection refused".to_string()))
    }

    fn announce_ok() -> AnnounceResponse {
        AnnounceResponse {
            interval: 1800,
            min_interval: None,
            tracker_id: None,
            complete: 12,
            incomplete: 4,
            warning: None,
            peers: Vec::new(),
        }
    }

    #[test]
    fn editing_the_trackers_never_brings_an_announce_forward() {
        let mut faker = sample_faker(30, FakerConfig::default());
        let next = Some(Instant::now() + Duration::from_mins(10));
        faker.stats.announce_count = 1;
        faker.stats.last_announce = Some(Instant::now());
        faker.stats.next_announce = next;

        let with = |faker: &RatioFaker, url: &str| {
            Arc::new(faker.torrent.with_trackers(&[url.to_string()]).unwrap_or_default())
        };
        faker.set_torrent(with(&faker, "https://new.test/key1/announce"));
        assert_eq!(faker.stats.next_announce, next);
        let plan = faker.build_periodic_announce_plan();
        assert_eq!(plan.tracker_url, "https://new.test/key1/announce");
        assert!(matches!(plan.request.event, TrackerEvent::Started));

        // Another passkey on the same tracker: the session goes on
        faker.stats.last_announce = Some(Instant::now());
        faker.set_torrent(with(&faker, "https://new.test/key2/announce"));
        assert_eq!(faker.stats.next_announce, next);
        let plan = faker.build_periodic_announce_plan();
        assert_eq!(plan.tracker_url, "https://new.test/key2/announce");
        assert!(matches!(plan.request.event, TrackerEvent::None));
    }

    #[test]
    fn tracker_invalid_keeps_faker_running_and_clears_runtime_rates() {
        let mut faker = sample_faker(30, FakerConfig::default());

        faker.stats.state = FakerState::Running;
        faker.stats.is_idling = true;
        faker.stats.idling_reason = Some("no_leechers".to_string());
        faker.stats.current_upload_rate = 123.0;
        faker.stats.current_download_rate = 45.0;
        faker.stats.last_announce = Some(Instant::now());
        faker.stats.next_announce = Some(Instant::now() + Duration::from_mins(10));

        faker.apply_tracker_error(&FakerError::TrackerError(TrackerError::InvalidResponse(
            "Torrent deleted".to_string(),
        )));

        assert!(matches!(faker.stats.state, FakerState::Running));
        assert_eq!(faker.stats.tracker_error.as_deref(), Some("Torrent not found on tracker"));
        assert!(!faker.stats.is_idling);
        assert!(faker.stats.idling_reason.is_none());
        assert_eq!(faker.stats.current_upload_rate, 0.0);
        assert_eq!(faker.stats.current_download_rate, 0.0);
        assert!(faker.stats.last_announce.is_some());
        assert_eq!(faker.stats.tracker_retry_attempt, 1);

        // The previous schedule is replaced by the first backoff step (30s)
        let Some(next) = faker.stats.next_announce else {
            panic!("a retry announce must be scheduled");
        };
        assert!(next > Instant::now());
        assert!(next <= Instant::now() + Duration::from_secs(31));
    }

    #[test]
    fn tracker_unreachable_keeps_faker_running_and_arms_retry() {
        let mut faker = sample_faker(31, FakerConfig::default());

        faker.stats.state = FakerState::Running;
        faker.stats.current_upload_rate = 123.0;
        faker.stats.current_download_rate = 45.0;
        faker.stats.next_announce = Some(Instant::now() + Duration::from_mins(10));

        faker.apply_tracker_error(&http_error());

        assert!(matches!(faker.stats.state, FakerState::Running));
        assert_eq!(faker.stats.tracker_error.as_deref(), Some("Tracker unavailable"));
        assert_eq!(faker.stats.tracker_retry_attempt, 1);
        assert!(faker.stats.tracker_retry_at_ms.is_some());
        assert_eq!(faker.stats.current_upload_rate, 0.0);
        assert_eq!(faker.stats.current_download_rate, 0.0);
        assert!(faker.stats.next_announce.is_some_and(|next| next > Instant::now()));
    }

    #[test]
    fn tracker_missing_arms_retry_without_stopping() {
        let mut faker = sample_faker(32, FakerConfig::default());
        faker.stats.state = FakerState::Running;

        faker.apply_tracker_error(&FakerError::TrackerError(TrackerError::TrackerFailure(
            "Torrent deleted".to_string(),
        )));

        assert_eq!(faker.stats.tracker_error.as_deref(), Some("Torrent not found on tracker"));
        assert!(matches!(faker.stats.state, FakerState::Running));
        assert_eq!(faker.stats.tracker_retry_attempt, 1);
        assert!(faker.stats.tracker_retry_at_ms.is_some());
        assert!(!faker.can_retry_tracker());
    }

    #[test]
    fn successful_announce_clears_tracker_retry_state() {
        let mut faker = sample_faker(33, FakerConfig::default());
        faker.stats.state = FakerState::Running;

        faker.apply_tracker_error(&http_error());
        assert_eq!(faker.stats.tracker_retry_attempt, 1);

        faker.apply_periodic_announce_result(Ok(announce_ok()));

        assert!(matches!(faker.stats.state, FakerState::Running));
        assert!(faker.stats.tracker_error.is_none());
        assert_eq!(faker.stats.tracker_retry_attempt, 0);
        assert!(faker.stats.tracker_retry_at_ms.is_none());
        assert_eq!(faker.stats.seeders, 12);
        assert_eq!(faker.stats.leechers, 4);
        assert_eq!(faker.stats.announce_count, 1);
        // Back on the tracker's announce interval
        assert!(faker
            .stats
            .next_announce
            .is_some_and(|next| next > Instant::now() + Duration::from_secs(1700)));
    }

    #[test]
    fn tracker_retry_delay_is_fixed() {
        for attempt in [1, 2, 3, 4, 5, 50] {
            assert_eq!(
                RatioFaker::tracker_retry_delay_secs(TrackerErrorAction::Retry, attempt),
                30
            );
        }
    }

    #[test]
    fn tracker_retry_delay_stays_fixed_after_many_failures() {
        let mut faker = sample_faker(34, FakerConfig::default());
        faker.stats.state = FakerState::Running;

        for _ in 0..6 {
            faker.apply_tracker_error(&http_error());
        }

        assert_eq!(faker.stats.tracker_retry_attempt, 6);
        let retry_at = faker.stats.tracker_retry_at_ms.unwrap_or_default();
        let now = RatioFaker::current_timestamp_millis();
        let delay_ms = retry_at.saturating_sub(now);
        assert!(delay_ms <= 30_000);
        assert!(delay_ms > 0);
        assert!(faker.stats.next_announce.is_some_and(|next| {
            next > Instant::now() + Duration::from_secs(25)
                && next <= Instant::now() + Duration::from_secs(31)
        }));
    }

    #[test]
    fn tracker_announce_failures_keep_fixed_delay() {
        let mut faker = sample_faker(35, FakerConfig::default());
        faker.stats.state = FakerState::Running;

        faker.apply_periodic_announce_result(Err(http_error()));
        assert_eq!(faker.stats.tracker_retry_attempt, 1);
        assert!(matches!(faker.stats.state, FakerState::Running));

        faker.apply_periodic_announce_result(Err(http_error()));
        assert_eq!(faker.stats.tracker_retry_attempt, 2);
        assert!(faker.stats.next_announce.is_some_and(|next| {
            next > Instant::now() + Duration::from_secs(25)
                && next <= Instant::now() + Duration::from_secs(31)
        }));

        faker.apply_periodic_announce_result(Err(http_error()));
        assert_eq!(faker.stats.tracker_retry_attempt, 3);
        assert!(faker.stats.next_announce.is_some_and(|next| {
            next > Instant::now() + Duration::from_secs(25)
                && next <= Instant::now() + Duration::from_secs(31)
        }));
        assert!(matches!(faker.stats.state, FakerState::Running));
    }

    #[test]
    fn start_failure_keeps_faker_running_and_retries_for_tracker_issues() {
        let mut faker = sample_faker(36, FakerConfig::default());

        faker.begin_start();
        faker.apply_start_result(Err(http_error()));

        assert!(matches!(faker.stats.state, FakerState::Running));
        assert_eq!(faker.stats.tracker_error.as_deref(), Some("Tracker unavailable"));
        assert_eq!(faker.stats.tracker_retry_attempt, 1);
        assert!(faker.stats.next_announce.is_some_and(|next| {
            next > Instant::now() && next <= Instant::now() + Duration::from_secs(31)
        }));
    }

    #[test]
    fn tick_while_tracker_down_keeps_seed_clock_and_retries_announce() {
        let mut faker =
            sample_faker(37, FakerConfig { initial_elapsed_secs: 600, ..FakerConfig::default() });
        faker.begin_session(Instant::now());
        faker.stats.state = FakerState::Running;
        faker.apply_tracker_error(&http_error());

        let uploaded_before = faker.stats.uploaded;
        let downloaded_before = faker.stats.downloaded;

        // Backoff delay not elapsed yet: no announce, no transfer, no stop
        let outcome = faker.tick(Instant::now());
        assert!(!outcome.announce_due);
        assert!(!outcome.scrape_due);
        assert!(!outcome.completed);
        assert!(!outcome.stop);

        // Backoff delay elapsed: the retry announce is due
        faker.stats.next_announce =
            Some(Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now));
        let outcome = faker.tick(Instant::now());
        assert!(outcome.announce_due);
        assert!(!outcome.stop);

        // The seed clock kept running from the saved time, nothing was transferred
        assert!(faker.stats.elapsed_time >= Duration::from_mins(10));
        assert_eq!(faker.stats.uploaded, uploaded_before);
        assert_eq!(faker.stats.downloaded, downloaded_before);
        assert_eq!(faker.stats.current_upload_rate, 0.0);
        assert_eq!(faker.stats.current_download_rate, 0.0);
    }

    #[test]
    fn tick_while_tracker_down_without_schedule_retries_immediately() {
        let mut faker = sample_faker(38, FakerConfig::default());
        faker.stats.state = FakerState::Running;
        faker.stats.tracker_error = Some("Tracker unavailable".to_string());
        faker.stats.next_announce = None;

        let outcome = faker.tick(Instant::now());

        assert!(outcome.announce_due);
    }

    #[test]
    fn retry_announce_uses_started_event_until_one_announce_succeeds() {
        let mut faker = sample_faker(39, FakerConfig::default());

        faker.begin_start();
        faker.apply_start_result(Err(http_error()));
        assert_eq!(faker.stats.announce_count, 0);
        assert!(matches!(
            faker.build_periodic_announce_plan().request.event,
            TrackerEvent::Started
        ));

        faker.apply_periodic_announce_result(Ok(announce_ok()));
        assert!(matches!(faker.build_periodic_announce_plan().request.event, TrackerEvent::None));
    }

    #[test]
    fn restored_session_announces_started_first() {
        let mut faker = sample_faker(41, FakerConfig::default());
        let mut stats = faker.stats_snapshot();
        stats.state = FakerState::Paused;
        stats.announce_count = 12;
        stats.uploaded = 5_000;
        stats.elapsed_time = Duration::from_hours(3);
        faker.restore_runtime(stats);

        assert!(matches!(faker.stats.state, FakerState::Paused));
        assert_eq!(faker.stats.uploaded, 5_000);
        assert_eq!(faker.stats.elapsed_time, Duration::from_hours(3));

        faker.resume().unwrap_or_else(|_| unreachable!());
        assert!(matches!(
            faker.build_periodic_announce_plan().request.event,
            TrackerEvent::Started
        ));

        faker.apply_periodic_announce_result(Ok(announce_ok()));
        assert!(matches!(faker.build_periodic_announce_plan().request.event, TrackerEvent::None));
        assert!(faker.stats.elapsed_time >= Duration::from_hours(3));
    }

    #[test]
    fn scrape_failure_does_not_mark_tracker_down() {
        let mut faker = sample_faker(40, FakerConfig::default());
        faker.stats.state = FakerState::Running;

        let result: Result<crate::protocol::ScrapeResponse> = Err(http_error());
        faker.apply_scrape_result(&result, Instant::now());

        assert!(matches!(faker.stats.state, FakerState::Running));
        assert!(faker.stats.tracker_error.is_none());
        assert_eq!(faker.stats.tracker_retry_attempt, 0);
        assert!(faker.scrape_retry_at.is_some());
    }

    #[test]
    fn seed_time_larger_than_instant_origin_is_not_lost() {
        let saved = Duration::from_hours(876_000);
        let mut faker = sample_faker(
            41,
            FakerConfig { initial_elapsed_secs: saved.as_secs(), ..FakerConfig::default() },
        );

        let _plan = faker.begin_start();
        faker.stats.state = FakerState::Running;
        let _outcome = faker.tick(Instant::now());

        assert!(faker.stats.elapsed_time >= saved);
        assert!(faker.stats.elapsed_time < saved + Duration::from_mins(1));
    }

    #[test]
    fn announce_interval_is_bounded() {
        for (given, expected) in [
            (-1, 1800),
            (i64::MIN, 1800),
            (0, 1800),
            (1, 60),
            (900, 900),
            (1800, 1800),
            (i64::MAX, 86_400),
        ] {
            assert_eq!(super::announce_interval(given).as_secs(), expected, "interval {given}");
        }
    }

    #[test]
    fn the_ratio_counts_what_the_torrent_has() {
        const GB: u64 = 1 << 30;
        let faker = |completion_percent: f64, downloaded: u64| {
            let mut torrent = (*sample_faker(80, FakerConfig::default()).torrent).clone();
            torrent.total_size = 10 * GB;
            let config = FakerConfig {
                initial_uploaded: 5 * GB,
                initial_downloaded: downloaded,
                completion_percent,
                upload_rate: 0.0,
                ..FakerConfig::default()
            };
            RatioFaker::new(Arc::new(torrent), config, None).unwrap()
        };
        let close = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{a} != {b}");

        // Complete: over the whole size, whatever was downloaded here
        close(faker(100.0, 0).stats.ratio, 0.5);
        close(faker(100.0, GB).stats.ratio, 0.5);
        close(faker(0.0, 0).stats.ratio, 0.0);

        // Same value at the creation, after an update, and after a restart
        let mut half = faker(50.0, GB);
        close(half.stats.ratio, 1.0);
        half.stats.state = FakerState::Running;
        half.tick(Instant::now());
        close(half.stats.ratio, 1.0);
        let mut saved = half.stats_snapshot();
        saved.ratio = 0.5;
        half.restore_runtime(saved);
        close(half.stats.ratio, 1.0);

        // The download counts as it goes
        RatioFaker::update_transfer_stats(&mut half.stats, 0, 5 * GB);
        half.refresh_ratio();
        close(half.stats.ratio, 0.5);
    }

    #[test]
    fn the_time_left_before_a_ratio_follows_the_download() {
        let secs = |left: u64, down: f64| {
            let mut stats = RatioFaker::stats_from_config(&FakerConfig::default());
            stats.uploaded = 500;
            stats.left = left;
            super::secs_to_ratio(2.0, &stats, 1000, 10.0, down).unwrap()
        };
        // Complete: (2 x 1000 - 500) / 10
        assert_eq!(secs(0, 0.0), 150.0);
        // Half of it, without download: (2 x 500 - 500) / 10
        assert_eq!(secs(500, 0.0), 50.0);
        // Half of it, reached while downloading: (2 x 500 - 500) / (10 - 2 x 1)
        assert_eq!(secs(500, 1.0), 62.5);
        // The download is faster: only reached once it is over
        assert_eq!(secs(500, 100.0), 150.0);
    }

    #[tokio::test]
    async fn the_limits_follow_the_totals_and_the_session_starts_again() {
        const GB: u64 = 1 << 30;
        let handle = RatioFakerHandle::new(sample_faker(
            82,
            FakerConfig {
                initial_uploaded: 9 * GB,
                initial_downloaded: 3 * GB,
                initial_elapsed_secs: 36_000,
                stop_at_uploaded: Some(10 * GB),
                stop_at_downloaded: Some(4 * GB),
                ..FakerConfig::default()
            },
        ));
        let mut faker = handle.inner.lock().await;

        // Right from the start, before the first update
        assert!(faker.begin_start().is_some());
        assert_eq!(faker.stats.upload_progress, 90.0);
        assert_eq!(faker.stats.download_progress, 75.0);
        assert_eq!(faker.stats.session_time, Duration::ZERO);
        assert_eq!(faker.stats.elapsed_time, Duration::from_hours(10));

        faker.stats.state = FakerState::Running;
        let (config, base) = (faker.config.clone(), faker.session_base);
        RatioFaker::update_transfer_stats(&mut faker.stats, GB / 2, 0);
        let start = faker.start_time;
        RatioFaker::update_derived_stats_with_size(
            &mut faker.stats,
            start + Duration::from_secs(512),
            10 * GB,
            &config,
            start,
            base,
            base,
        );
        assert_eq!(faker.stats.upload_progress, 95.0);
        assert_eq!(faker.stats.session_uploaded, GB / 2);
        assert_eq!(faker.stats.session_time, Duration::from_secs(512));
        // 0.5 GB left at 1 MB/s
        assert_eq!(faker.stats.average_upload_rate, 1024.0);
        assert_eq!(faker.stats.eta_uploaded, Some(Duration::from_secs(512)));

        // The session goes on after a restart of the application
        let saved = faker.stats_snapshot();
        faker.restore_runtime(saved);
        assert_eq!(faker.session_base, Duration::from_hours(10));
        // Without the time of the session (earlier version), as before
        let mut saved = faker.stats_snapshot();
        saved.session_time = Duration::ZERO;
        faker.restore_runtime(saved);
        assert_eq!(faker.session_base, Duration::ZERO);
    }

    #[test]
    fn stats_from_config_keeps_saved_seed_time() {
        let stats = RatioFaker::stats_from_config(&FakerConfig {
            initial_elapsed_secs: 5400,
            ..FakerConfig::default()
        });

        assert_eq!(stats.elapsed_time, Duration::from_mins(90));
    }

    #[test]
    fn overall_progress_uses_highest_enabled_condition_while_seeding() {
        let config = FakerConfig {
            completion_percent: 100.0,
            stop_at_seed_time: Some(3600),
            stop_at_uploaded: Some(1024),
            ..FakerConfig::default()
        };
        let mut stats = RatioFaker::stats_from_config(&config);
        stats.seed_time_progress = 35.0;
        stats.upload_progress = 60.0;
        // Ratio is not enabled in the config, so its progress must be ignored.
        stats.ratio_progress = 90.0;

        assert_eq!(stats.overall_progress(&config), 60.0);
    }

    #[test]
    fn overall_progress_is_100_without_stop_conditions() {
        let config = FakerConfig { completion_percent: 100.0, ..FakerConfig::default() };
        let stats = RatioFaker::stats_from_config(&config);

        assert_eq!(stats.overall_progress(&config), 100.0);
    }

    #[test]
    fn overall_progress_follows_download_while_leeching() {
        let config = FakerConfig {
            completion_percent: 40.0,
            stop_at_seed_time: Some(3600),
            ..FakerConfig::default()
        };
        let mut stats = RatioFaker::stats_from_config(&config);
        stats.seed_time_progress = 80.0;

        assert_eq!(stats.overall_progress(&config), stats.torrent_completion);
    }

    #[test]
    fn restore_runtime_seeds_retry_for_tracker_unavailable() {
        let torrent = Arc::new(TorrentInfo {
            info_hash: [18u8; 20],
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
        });

        let faker = RatioFaker::new(torrent, FakerConfig::default(), None);
        assert!(faker.is_ok());
        let mut faker = faker.unwrap_or_else(|_| panic!("failed to create faker"));

        let mut stats = faker.stats_snapshot();
        stats.state = FakerState::Stopped;
        stats.tracker_error = Some("Tracker unavailable".to_string());
        stats.tracker_retry_attempt = 0;
        stats.tracker_retry_at_ms = None;

        faker.restore_runtime(stats);

        assert_eq!(faker.stats.tracker_error.as_deref(), Some("Tracker unavailable"));
        assert_eq!(faker.stats.tracker_retry_attempt, 1);
        assert!(faker.stats.tracker_retry_at_ms.is_some());
        assert!(faker.can_retry_tracker());
    }

    #[test]
    fn pause_clears_current_rates() {
        let torrent = Arc::new(TorrentInfo {
            info_hash: [15u8; 20],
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
        });

        let faker = RatioFaker::new(torrent, FakerConfig::default(), None);
        assert!(faker.is_ok());
        let mut faker = faker.unwrap_or_else(|_| panic!("failed to create faker"));

        faker.stats.state = FakerState::Running;
        faker.stats.current_upload_rate = 42.0;
        faker.stats.current_download_rate = 24.0;

        let paused = faker.pause();
        assert!(paused.is_ok());

        assert!(matches!(faker.stats.state, FakerState::Paused));
        assert_eq!(faker.stats.current_upload_rate, 0.0);
        assert_eq!(faker.stats.current_download_rate, 0.0);
    }

    #[test]
    fn stop_result_clears_current_rates() {
        let torrent = Arc::new(TorrentInfo {
            info_hash: [16u8; 20],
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
        });

        let faker = RatioFaker::new(torrent, FakerConfig::default(), None);
        assert!(faker.is_ok());
        let mut faker = faker.unwrap_or_else(|_| panic!("failed to create faker"));

        faker.stats.state = FakerState::Running;
        faker.stats.current_upload_rate = 42.0;
        faker.stats.current_download_rate = 24.0;

        faker.apply_stop_result(Err(FakerError::TrackerError(TrackerError::HttpError(
            "connection refused".to_string(),
        ))));

        assert!(matches!(faker.stats.state, FakerState::Stopped));
        assert_eq!(faker.stats.current_upload_rate, 0.0);
        assert_eq!(faker.stats.current_download_rate, 0.0);
    }

    #[test]
    fn start_keeps_cumulative_seed_time() {
        let torrent = Arc::new(TorrentInfo {
            info_hash: [22u8; 20],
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
        });
        let faker = RatioFaker::new(
            torrent,
            FakerConfig { stop_at_seed_time: Some(3600), ..FakerConfig::default() },
            None,
        );
        let mut faker = faker.unwrap_or_else(|_| panic!("failed to create faker"));
        faker.stats.elapsed_time = Duration::from_mins(30);

        assert!(faker.begin_start().is_some());
        assert_eq!(faker.stats.elapsed_time, Duration::from_mins(30));
        assert_eq!(faker.session_base, Duration::from_mins(30));
        assert!(!faker.check_stop_conditions(&faker.stats));
    }

    // === TrackerErrorAction::Stop (original behaviour) ===

    fn stop_mode_config() -> FakerConfig {
        FakerConfig { tracker_error_action: TrackerErrorAction::Stop, ..FakerConfig::default() }
    }

    #[test]
    fn stop_mode_tracker_invalid_stops_faker_and_clears_runtime_rates() {
        let mut faker = sample_faker(60, stop_mode_config());

        faker.stats.state = FakerState::Running;
        faker.stats.is_idling = true;
        faker.stats.idling_reason = Some("no_leechers".to_string());
        faker.stats.current_upload_rate = 123.0;
        faker.stats.current_download_rate = 45.0;
        faker.stats.last_announce = Some(Instant::now());
        faker.stats.next_announce = Some(Instant::now() + Duration::from_mins(1));

        faker.apply_tracker_error(&FakerError::TrackerError(TrackerError::InvalidResponse(
            "Torrent deleted".to_string(),
        )));

        assert!(matches!(faker.stats.state, FakerState::Stopped));
        assert_eq!(faker.stats.tracker_error.as_deref(), Some("Torrent not found on tracker"));
        assert!(!faker.stats.is_idling);
        assert!(faker.stats.idling_reason.is_none());
        assert_eq!(faker.stats.current_upload_rate, 0.0);
        assert_eq!(faker.stats.current_download_rate, 0.0);
        assert!(faker.stats.last_announce.is_none());
        assert!(faker.stats.next_announce.is_none());
    }

    #[test]
    fn stop_mode_tracker_unreachable_stops_faker_and_arms_recovery() {
        let mut faker = sample_faker(61, stop_mode_config());

        faker.stats.state = FakerState::Running;
        faker.stats.current_upload_rate = 123.0;
        faker.stats.next_announce = Some(Instant::now() + Duration::from_mins(1));

        faker.apply_tracker_error(&http_error());

        assert!(matches!(faker.stats.state, FakerState::Stopped));
        assert_eq!(faker.stats.tracker_error.as_deref(), Some("Tracker unavailable"));
        assert_eq!(faker.stats.tracker_retry_attempt, 1);
        assert!(faker.stats.tracker_retry_at_ms.is_some());
        assert_eq!(faker.stats.current_upload_rate, 0.0);
        assert!(faker.stats.next_announce.is_none());
        assert!(faker.can_retry_tracker());
    }

    #[test]
    fn stop_mode_tracker_missing_does_not_arm_recovery() {
        let mut faker = sample_faker(62, stop_mode_config());

        faker.apply_tracker_error(&FakerError::TrackerError(TrackerError::TrackerFailure(
            "Torrent deleted".to_string(),
        )));

        assert_eq!(faker.stats.tracker_error.as_deref(), Some("Torrent not found on tracker"));
        assert_eq!(faker.stats.tracker_retry_attempt, 0);
        assert!(faker.stats.tracker_retry_at_ms.is_none());
        assert!(!faker.can_retry_tracker());
    }

    #[test]
    fn stop_mode_start_failure_keeps_faker_stopped() {
        let mut faker = sample_faker(63, stop_mode_config());

        faker.begin_start();
        faker.apply_start_result(Err(http_error()));

        assert!(matches!(faker.stats.state, FakerState::Stopped));
        assert_eq!(faker.stats.tracker_error.as_deref(), Some("Tracker unavailable"));
        assert!(faker.stats.next_announce.is_none());
    }

    #[test]
    fn stop_mode_periodic_announce_failure_stops_faker() {
        let mut faker = sample_faker(64, stop_mode_config());
        faker.stats.state = FakerState::Running;

        faker.apply_periodic_announce_result(Err(http_error()));

        assert!(matches!(faker.stats.state, FakerState::Stopped));
        assert!(faker.stats.next_announce.is_none());
    }

    #[test]
    fn stop_mode_scrape_failure_stops_faker() {
        let mut faker = sample_faker(65, stop_mode_config());
        faker.stats.state = FakerState::Running;

        faker.apply_scrape_result(&Err(http_error()), Instant::now());

        assert!(matches!(faker.stats.state, FakerState::Stopped));
        assert!(faker.scrape_retry_at.is_some());
    }

    #[test]
    fn retry_mode_scrape_failure_keeps_faker_running() {
        let mut faker = sample_faker(66, FakerConfig::default());
        faker.stats.state = FakerState::Running;

        faker.apply_scrape_result(&Err(http_error()), Instant::now());

        assert!(matches!(faker.stats.state, FakerState::Running));
        assert!(faker.stats.tracker_error.is_none());
        assert!(faker.scrape_retry_at.is_some());
    }

    #[test]
    fn scrape_is_tried_again_after_a_failure() {
        let mut faker =
            sample_faker(67, FakerConfig { scrape_interval: 60, ..FakerConfig::default() });
        faker.stats.state = FakerState::Running;
        let start = Instant::now();
        faker.last_scrape = start;
        faker.apply_scrape_result(&Err(http_error()), start);

        assert!(!faker.tick(start + Duration::from_mins(29)).scrape_due);
        let later = start + Duration::from_mins(31);
        assert!(faker.tick(later).scrape_due);

        let answer = crate::protocol::ScrapeResponse {
            complete: 5,
            incomplete: 3,
            downloaded: 0,
            name: None,
        };
        faker.apply_scrape_result(&Ok(answer), later);
        assert!(faker.tick(later + Duration::from_mins(2)).scrape_due);
    }

    #[test]
    fn stop_mode_recovery_backoff_grows_then_caps() {
        for (attempt, expected) in [(1, 30), (2, 60), (3, 120), (4, 300), (5, 300), (50, 300)] {
            assert_eq!(
                RatioFaker::tracker_retry_delay_secs(TrackerErrorAction::Stop, attempt),
                expected
            );
        }
    }

    #[test]
    fn stop_mode_recovery_failures_increase_backoff_attempts() {
        let mut faker = sample_faker(67, stop_mode_config());

        faker.apply_tracker_error(&http_error());
        assert_eq!(faker.stats.tracker_retry_attempt, 1);

        faker.recover_tracker().unwrap_or_else(|_| panic!("failed to arm recovery"));
        faker.apply_start_result(Err(http_error()));
        assert!(matches!(faker.stats.state, FakerState::Stopped));
        assert_eq!(faker.stats.tracker_retry_attempt, 2);

        faker.recover_tracker().unwrap_or_else(|_| panic!("failed to arm recovery"));
        faker.apply_start_result(Err(http_error()));
        assert_eq!(faker.stats.tracker_retry_attempt, 3);
        let delay_ms = faker
            .stats
            .tracker_retry_at_ms
            .unwrap_or_default()
            .saturating_sub(RatioFaker::current_timestamp_millis());
        assert!(delay_ms > 60_000 && delay_ms <= 120_000);
    }

    #[test]
    fn stop_mode_successful_recovery_clears_tracker_state() {
        let mut faker = sample_faker(68, stop_mode_config());

        faker.apply_tracker_error(&http_error());
        faker.recover_tracker().unwrap_or_else(|_| panic!("failed to arm recovery"));
        faker.apply_start_result(Ok(announce_ok()));

        assert!(matches!(faker.stats.state, FakerState::Running));
        assert!(faker.stats.tracker_error.is_none());
        assert_eq!(faker.stats.tracker_retry_attempt, 0);
        assert!(faker.stats.tracker_retry_at_ms.is_none());
    }

    #[test]
    fn stop_mode_stopped_faker_does_not_count_seed_time_or_announce() {
        let mut faker = sample_faker(69, stop_mode_config());
        faker.stats.state = FakerState::Running;
        faker.stats.elapsed_time = Duration::from_mins(10);

        faker.apply_tracker_error(&http_error());
        faker.start_time =
            faker.start_time.checked_sub(Duration::from_mins(5)).unwrap_or_else(Instant::now);

        let outcome = faker.tick(Instant::now());

        assert!(!outcome.announce_due);
        assert!(!outcome.stop);
        assert_eq!(faker.stats.elapsed_time, Duration::from_mins(10));
    }

    #[test]
    fn stop_mode_recovery_keeps_cumulative_seed_time() {
        let mut faker = sample_faker(70, stop_mode_config());
        faker.stats.state = FakerState::Running;
        faker.stats.elapsed_time = Duration::from_mins(42);

        faker.apply_tracker_error(&http_error());
        faker.recover_tracker().unwrap_or_else(|_| panic!("failed to arm recovery"));

        assert_eq!(faker.stats.elapsed_time, Duration::from_mins(42));
        assert_eq!(faker.session_base, Duration::from_mins(42));
    }

    #[test]
    fn preset_settings_read_tracker_error_action() {
        let stop = PresetSettings {
            tracker_error_action: Some("stop".to_string()),
            ..PresetSettings::default()
        };
        assert_eq!(FakerConfig::from(stop).tracker_error_action, TrackerErrorAction::Stop);

        let unset = PresetSettings::default();
        assert_eq!(FakerConfig::from(unset).tracker_error_action, TrackerErrorAction::Retry);
    }

    #[test]
    fn faker_config_without_tracker_error_action_defaults_to_retry() {
        let mut value = serde_json::to_value(FakerConfig::default()).unwrap_or_default();
        if let Some(map) = value.as_object_mut() {
            map.remove("tracker_error_action");
        }
        let config: FakerConfig =
            serde_json::from_value(value).unwrap_or_else(|_| panic!("config should deserialize"));
        assert_eq!(config.tracker_error_action, TrackerErrorAction::Retry);

        let value = serde_json::to_value(stop_mode_config()).unwrap_or_default();
        assert_eq!(value["tracker_error_action"], "stop");
    }
}
