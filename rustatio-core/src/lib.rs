#[cfg(not(target_arch = "wasm32"))]
mod all_trackers;
pub mod config;
#[cfg(not(target_arch = "wasm32"))]
mod dht;
pub mod faker;
pub mod grid;
pub mod logger;
#[cfg(not(target_arch = "wasm32"))]
pub mod peer_listener;
#[cfg(not(target_arch = "wasm32"))]
pub mod peer_sharing;
pub mod protocol;
pub mod proxy;
pub mod torrent;
#[cfg(not(target_arch = "wasm32"))]
pub mod tracker_gate;
pub mod validation;

// Re-export main types explicitly to avoid ambiguous Result types
pub use config::{AppConfig, ClientSettings, ConfigError, FakerSettings, UiSettings};
#[cfg(not(target_arch = "wasm32"))]
pub use faker::RatioFakerHandle;
pub use faker::{
    resolve_preset_client, FakerConfig, FakerError, FakerState, FakerStats, PostStopAction,
    PresetSettings, RatioFaker, TrackerErrorAction,
};
pub use grid::{primary_tracker_host, GridImportSettings, GridMode, InstanceSummary};
#[cfg(not(target_arch = "wasm32"))]
pub use peer_listener::{PeerCatalog, PeerListenerService, PeerListenerStatus, PeerLookup};
#[cfg(not(target_arch = "wasm32"))]
pub use peer_sharing::PeerSharing;
pub use proxy::ProxySettings;
pub use torrent::{
    builtin_client_definitions, client_definition, client_definitions, default_client_definition,
    remove_client_definition, reset_client_definitions, set_client_definitions,
    upsert_client_definition, ClientConfig, ClientDefinition, ClientInfo, ClientType, HttpVersion,
    TorrentError, TorrentFile, TorrentInfo, TorrentSummary, VersionScheme,
};
pub use validation::*;

// Re-export reqwest::Client for downstream crates that need shared HTTP clients
#[cfg(any(feature = "native", feature = "wasm"))]
pub use reqwest;
