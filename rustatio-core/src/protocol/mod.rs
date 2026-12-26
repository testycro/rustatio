pub mod bencode;
#[cfg(not(target_arch = "wasm32"))]
pub mod peer;
pub mod tracker;
#[cfg(not(target_arch = "wasm32"))]
pub mod udp_tracker;

// Re-export common types
pub use bencode::BencodeError;
#[cfg(not(target_arch = "wasm32"))]
pub use peer::{peer_id_to_array, PeerHandshake, PeerProtocolError};
pub use tracker::{
    supports_scrape, AnnounceRequest, AnnounceResponse, ScrapeResponse, TrackerClient,
    TrackerError, TrackerEvent,
};
