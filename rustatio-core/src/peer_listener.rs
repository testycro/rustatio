use crate::peer_sharing::{self, PeerSharing};
use crate::protocol::PeerHandshake;
use crate::{log_debug, log_info, log_warn, FakerState, RatioFakerHandle};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch, Semaphore};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const KEEP_OPEN_DELAY: Duration = Duration::from_secs(2);
const BIND_RETRY_DELAY: Duration = Duration::from_millis(500);
/// Max peer connections handled at once; extra connections are dropped.
const MAX_CONCURRENT_PEERS: usize = 128;
/// Of these, those kept open to exchange peers: the others are always answered as usual.
const MAX_PEX_PEERS: usize = 64;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PeerListenerStatus {
    pub enabled: bool,
    pub desired_port: Option<u16>,
    pub bound_port: Option<u16>,
    pub active_torrents: usize,
    pub last_error: Option<String>,
}

#[async_trait]
pub trait PeerLookup: Send + Sync {
    async fn snapshot(&self) -> PeerCatalog;
}

pub type PeerCatalog = HashMap<[u8; 20], Result<Arc<RatioFakerHandle>, String>>;

pub struct PeerListenerService {
    desired_port_tx: watch::Sender<Option<u16>>,
    status_tx: watch::Sender<PeerListenerStatus>,
    sharing_tx: watch::Sender<PeerSharing>,
    shutdown_tx: Option<mpsc::Sender<()>>,
    task_handle: Option<tokio::task::JoinHandle<()>>,
    dht_handle: Option<tokio::task::JoinHandle<()>>,
    /// Announces to the other trackers, and the way to end them
    extra_handle: Option<tokio::task::JoinHandle<()>>,
    closing_tx: watch::Sender<bool>,
}

impl PeerListenerService {
    pub fn new() -> Self {
        let (desired_port_tx, _) = watch::channel(None);
        let (status_tx, _) = watch::channel(PeerListenerStatus::default());
        let (sharing_tx, _) = watch::channel(PeerSharing::default());
        Self {
            desired_port_tx,
            status_tx,
            sharing_tx,
            shutdown_tx: None,
            task_handle: None,
            dht_handle: None,
            extra_handle: None,
            closing_tx: watch::channel(false).0,
        }
    }

    pub fn status(&self) -> PeerListenerStatus {
        self.status_tx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<PeerListenerStatus> {
        self.status_tx.subscribe()
    }

    pub fn start(&mut self, lookup: Arc<dyn PeerLookup>) {
        if self.task_handle.is_some() {
            return;
        }

        let (shutdown_tx, shutdown_rx) = mpsc::channel(1);
        let desired_port_rx = self.desired_port_tx.subscribe();
        let status_tx = self.status_tx.clone();
        let sharing_rx = self.sharing_tx.subscribe();
        self.dht_handle =
            Some(tokio::spawn(run_dht_loop(sharing_rx.clone(), status_tx.subscribe())));
        self.extra_handle = Some(tokio::spawn(crate::all_trackers::run(
            Arc::clone(&lookup),
            sharing_rx.clone(),
            self.closing_tx.subscribe(),
        )));
        let task = tokio::spawn(async move {
            run_listener_loop(desired_port_rx, status_tx, sharing_rx, lookup, shutdown_rx).await;
        });

        self.shutdown_tx = Some(shutdown_tx);
        self.task_handle = Some(task);
    }

    pub fn set_desired_port(&self, port: Option<u16>) {
        let _ = self.desired_port_tx.send(port);
    }

    /// Applied at once, also to the connections already open.
    pub fn set_sharing(&self, sharing: PeerSharing) {
        self.sharing_tx.send_replace(sharing.normalized());
    }

    pub async fn shutdown(&mut self) {
        if let Some(handle) = self.dht_handle.take() {
            handle.abort();
        }
        if let Some(handle) = self.extra_handle.take() {
            self.closing_tx.send_replace(true);
            let _ = tokio::time::timeout(Duration::from_secs(5), handle).await;
        }
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(()).await;
        }
        if let Some(handle) = self.task_handle.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), handle).await;
        }
    }
}

impl Default for PeerListenerService {
    fn default() -> Self {
        Self::new()
    }
}

/// The DHT node, stopped with the task that owns it
struct DhtTask(Option<tokio::task::JoinHandle<()>>);

impl Drop for DhtTask {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}

/// Keeps the DHT node on the port of the listener while it is enabled. Like the listener, it only
/// runs while a torrent does.
async fn run_dht_loop(
    mut sharing_rx: watch::Receiver<PeerSharing>,
    mut status_rx: watch::Receiver<PeerListenerStatus>,
) {
    let mut proxy_rx = crate::proxy::changes();
    let mut node = DhtTask(None);
    let mut refused = false;
    let mut port = None;
    loop {
        let enabled = sharing_rx.borrow().dht;
        // UDP does not go through the proxy: the node would show the real address
        let proxy = enabled && crate::proxy::in_use();
        if proxy && !refused {
            log_warn!("DHT relay not started: it cannot go through the proxy");
        }
        refused = proxy;
        let wanted = if enabled && !proxy { status_rx.borrow().bound_port } else { None };
        if port != wanted {
            if let Some(task) = node.0.take() {
                task.abort();
                // Ended: its port is free
                let _ = task.await;
                log_info!("DHT relay stopped");
            }
            port = wanted;
            if let Some(port) = wanted {
                match crate::dht::start(port).await {
                    Ok(started) => {
                        log_info!("DHT relay listening on UDP port {}", port);
                        node.0 = Some(started);
                    }
                    Err(e) => log_warn!("DHT relay not started on UDP port {}: {}", port, e),
                }
            }
        }
        let changed = tokio::select! {
            changed = sharing_rx.changed() => changed,
            changed = status_rx.changed() => changed,
            changed = proxy_rx.changed() => changed,
        };
        if changed.is_err() {
            break;
        }
    }
}

async fn run_listener_loop(
    mut desired_port_rx: watch::Receiver<Option<u16>>,
    status_tx: watch::Sender<PeerListenerStatus>,
    sharing_rx: watch::Receiver<PeerSharing>,
    lookup: Arc<dyn PeerLookup>,
    mut shutdown_rx: mpsc::Receiver<()>,
) {
    let mut bound_port: Option<u16> = None;
    let mut listener: Option<TcpListener> = None;
    let peer_slots = Arc::new(Semaphore::new(MAX_CONCURRENT_PEERS));
    let pex_slots = Arc::new(Semaphore::new(MAX_PEX_PEERS));

    loop {
        let desired = *desired_port_rx.borrow();
        let catalog = lookup.snapshot().await;
        let active_torrents = catalog.len();

        if desired == bound_port {
            let current = status_tx.borrow().clone();
            if current.active_torrents != active_torrents || current.desired_port != desired {
                let _ = status_tx.send(PeerListenerStatus {
                    enabled: desired.is_some(),
                    desired_port: desired,
                    bound_port,
                    active_torrents,
                    last_error: current.last_error,
                });
            }
        } else {
            listener = None;
            bound_port = None;

            if let Some(port) = desired {
                match TcpListener::bind(("0.0.0.0", port)).await {
                    Ok(sock) => {
                        bound_port = Some(port);
                        listener = Some(sock);
                        log_info!("Peer listener bound on port {}", port);
                        let _ = status_tx.send(PeerListenerStatus {
                            enabled: true,
                            desired_port: desired,
                            bound_port,
                            active_torrents,
                            last_error: None,
                        });
                    }
                    Err(err) => {
                        log_warn!("Failed to bind peer listener on port {}: {}", port, err);
                        let _ = status_tx.send(PeerListenerStatus {
                            enabled: true,
                            desired_port: desired,
                            bound_port: None,
                            active_torrents,
                            last_error: Some(err.to_string()),
                        });
                    }
                }
            } else {
                let _ = status_tx.send(PeerListenerStatus {
                    enabled: false,
                    desired_port: None,
                    bound_port: None,
                    active_torrents,
                    last_error: None,
                });
            }
        }

        match listener.as_mut() {
            Some(sock) => {
                tokio::select! {
                    _ = shutdown_rx.recv() => break,
                    changed = desired_port_rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                    accepted = sock.accept() => {
                        match accepted {
                            Ok((stream, addr)) => {
                                if let Ok(slot) = Arc::clone(&peer_slots).try_acquire_owned() {
                                    let task_lookup = Arc::clone(&lookup);
                                    let sharing = sharing_rx.clone();
                                    let pex_slots = Arc::clone(&pex_slots);
                                    tokio::spawn(async move {
                                        let _slot = slot;
                                        if let Err(err) = handle_peer(stream, addr.ip(), task_lookup.as_ref(), sharing, &pex_slots).await {
                                            log_debug!("Peer connection from {} closed: {}", addr, err);
                                        }
                                    });
                                } else {
                                    log_debug!("Peer connection from {} dropped: too many connections", addr);
                                }
                            }
                            Err(err) => {
                                log_warn!("Peer listener accept failed: {}", err);
                                let current = status_tx.borrow().clone();
                                let _ = status_tx.send(PeerListenerStatus {
                                    last_error: Some(err.to_string()),
                                    ..current
                                });
                                tokio::time::sleep(Duration::from_millis(250)).await;
                            }
                        }
                    }
                }
            }
            None => {
                tokio::select! {
                    _ = shutdown_rx.recv() => break,
                    changed = desired_port_rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                    () = tokio::time::sleep(BIND_RETRY_DELAY), if desired.is_some() => {}
                }
            }
        }
    }
}

async fn handle_peer(
    mut stream: TcpStream,
    from: IpAddr,
    lookup: &dyn PeerLookup,
    sharing: watch::Receiver<PeerSharing>,
    pex_slots: &Semaphore,
) -> Result<(), String> {
    let mut buf = [0u8; 68];
    tokio::time::timeout(HANDSHAKE_TIMEOUT, stream.read_exact(&mut buf))
        .await
        .map_err(|_| "handshake read timed out".to_string())?
        .map_err(|e| e.to_string())?;

    let hs = PeerHandshake::from_bytes(&buf).map_err(|e| e.to_string())?;
    // Fresh snapshot: torrents started since the last connection must be known.
    let catalog = lookup.snapshot().await;
    let Some(faker) = catalog.get(&hs.info_hash) else {
        return Err("unknown info_hash".to_string());
    };

    let faker = faker.as_ref().map_err(Clone::clone)?;

    if !faker.is_peer_connectable().await {
        return Err("instance not connectable".to_string());
    }

    let peer_id = faker.peer_id_bytes().await.map_err(|e| e.to_string())?;
    let wanted = sharing.borrow().pex && peer_sharing::supports_extensions(&hs.reserved);
    let pex = if wanted { pex_slots.try_acquire().ok() } else { None };
    let reserved = if pex.is_some() { peer_sharing::extension_bits() } else { [0u8; 8] };
    let reply = PeerHandshake::new(reserved, hs.info_hash, peer_id).to_bytes();
    stream.write_all(&reply).await.map_err(|e| e.to_string())?;
    stream.flush().await.map_err(|e| e.to_string())?;
    if pex.is_some() {
        return peer_sharing::exchange_peers(stream, faker, from, sharing).await;
    }
    tokio::time::sleep(KEEP_OPEN_DELAY).await;
    let _ = stream.shutdown().await;
    Ok(())
}

pub const fn handle_is_connectable(state: FakerState) -> bool {
    matches!(state, FakerState::Running | FakerState::Paused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::peer_id_to_array;
    use crate::{FakerConfig, RatioFaker, TorrentFile, TorrentInfo};

    struct StaticLookup {
        catalog: PeerCatalog,
    }

    #[async_trait]
    impl PeerLookup for StaticLookup {
        async fn snapshot(&self) -> PeerCatalog {
            self.catalog.clone()
        }
    }

    fn torrent() -> Arc<TorrentInfo> {
        Arc::new(TorrentInfo {
            info_hash: [7u8; 20],
            announce: "https://tracker.test/announce".to_string(),
            announce_list: None,
            name: "sample".to_string(),
            total_size: 1024,
            piece_length: 1024,
            num_pieces: 1,
            creation_date: None,
            comment: None,
            created_by: None,
            is_single_file: true,
            private: None,
            file_count: 1,
            files: vec![TorrentFile { path: vec!["sample.bin".to_string()], length: 1024 }],
        })
    }

    fn faker_handle() -> Arc<RatioFakerHandle> {
        let faker = RatioFaker::new(torrent(), FakerConfig::default(), None);
        assert!(faker.is_ok());
        Arc::new(RatioFakerHandle::new(faker.unwrap_or_else(|_| unreachable!())))
    }

    fn free_port() -> u16 {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0));
        assert!(listener.is_ok());
        let listener = listener.unwrap_or_else(|_| unreachable!());
        let addr = listener.local_addr();
        assert!(addr.is_ok());
        addr.unwrap_or_else(|_| unreachable!()).port()
    }

    #[tokio::test]
    async fn connectable_state_allows_running_and_paused() {
        assert!(handle_is_connectable(FakerState::Running));
        assert!(handle_is_connectable(FakerState::Paused));
        assert!(!handle_is_connectable(FakerState::Stopped));
    }

    #[tokio::test]
    async fn listener_binds_and_reports_status() {
        let mut svc = PeerListenerService::new();
        let lookup = Arc::new(StaticLookup { catalog: HashMap::new() });
        svc.start(lookup);
        let mut status_rx = svc.subscribe();
        let port = free_port();
        svc.set_desired_port(Some(port));
        let status = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if status_rx.changed().await.is_err() {
                    break svc.status();
                }
                let status = status_rx.borrow().clone();
                if status.bound_port == Some(port) {
                    break status;
                }
            }
        })
        .await
        .unwrap_or_else(|_| unreachable!());
        assert!(status.enabled);
        assert_eq!(status.desired_port, Some(port));
        assert_eq!(status.bound_port, Some(port));
        svc.shutdown().await;
    }

    #[tokio::test]
    async fn listener_handles_unknown_info_hash() {
        let mut catalog = HashMap::new();
        catalog.insert([9u8; 20], Ok(faker_handle()));
        let lookup = Arc::new(StaticLookup { catalog });
        let mut svc = PeerListenerService::new();
        svc.start(lookup);
        let port = free_port();
        svc.set_desired_port(Some(port));
        tokio::time::sleep(Duration::from_millis(300)).await;

        let stream = TcpStream::connect(("127.0.0.1", port)).await;
        assert!(stream.is_ok());
        let mut stream = stream.unwrap_or_else(|_| unreachable!());
        let hs = PeerHandshake::new([0u8; 8], [1u8; 20], *b"-UT0001-123456789012").to_bytes();
        let sent = stream.write_all(&hs).await;
        assert!(sent.is_ok());

        let mut buf = [0u8; 68];
        let read = tokio::time::timeout(Duration::from_secs(1), stream.read(&mut buf)).await;
        assert!(read.is_ok());
        assert_eq!(read.unwrap_or_else(|_| unreachable!()).unwrap_or(1), 0);

        svc.shutdown().await;
    }

    #[tokio::test]
    async fn listener_rebinds_when_desired_port_changes() {
        let mut svc = PeerListenerService::new();
        let lookup = Arc::new(StaticLookup { catalog: HashMap::new() });
        svc.start(lookup);
        let mut status_rx = svc.subscribe();
        let port_a = free_port();
        let port_b = free_port();

        svc.set_desired_port(Some(port_a));
        let first = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if status_rx.changed().await.is_err() {
                    break svc.status();
                }
                let status = status_rx.borrow().clone();
                if status.bound_port == Some(port_a) {
                    break status;
                }
            }
        })
        .await
        .unwrap_or_else(|_| unreachable!());
        assert_eq!(first.bound_port, Some(port_a));

        svc.set_desired_port(Some(port_b));
        let second = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if status_rx.changed().await.is_err() {
                    break svc.status();
                }
                let status = status_rx.borrow().clone();
                if status.bound_port == Some(port_b) {
                    break status;
                }
            }
        })
        .await
        .unwrap_or_else(|_| unreachable!());
        assert_eq!(second.bound_port, Some(port_b));

        svc.shutdown().await;
    }

    #[tokio::test]
    async fn peer_id_bytes_uses_string_accessor() {
        let arr = peer_id_to_array("-UT0001-123456789012");
        assert!(arr.is_ok());
        assert_eq!(arr.unwrap_or_else(|_| unreachable!()).len(), 20);
    }

    #[tokio::test]
    async fn listener_retries_bind_after_port_becomes_available() {
        let hold = std::net::TcpListener::bind(("127.0.0.1", 0));
        assert!(hold.is_ok());
        let hold = hold.unwrap_or_else(|_| unreachable!());
        let port = hold.local_addr().unwrap_or_else(|_| unreachable!()).port();

        let mut svc = PeerListenerService::new();
        let lookup = Arc::new(StaticLookup { catalog: HashMap::new() });
        svc.start(lookup);
        let mut status_rx = svc.subscribe();

        svc.set_desired_port(Some(port));
        let failed = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if status_rx.changed().await.is_err() {
                    break svc.status();
                }
                let status = status_rx.borrow().clone();
                if status.bound_port.is_none() && status.last_error.is_some() {
                    break status;
                }
            }
        })
        .await
        .unwrap_or_else(|_| unreachable!());
        assert_eq!(failed.desired_port, Some(port));
        assert_eq!(failed.bound_port, None);
        assert!(failed.last_error.is_some());

        drop(hold);

        let recovered = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if status_rx.changed().await.is_err() {
                    break svc.status();
                }
                let status = status_rx.borrow().clone();
                if status.bound_port == Some(port) {
                    break status;
                }
            }
        })
        .await
        .unwrap_or_else(|_| unreachable!());
        assert_eq!(recovered.bound_port, Some(port));
        assert_eq!(recovered.last_error, None);

        svc.shutdown().await;
    }

    #[tokio::test]
    async fn duplicate_info_hash_is_reported_as_conflict() {
        let mut catalog = HashMap::new();
        catalog.insert([7u8; 20], Err("duplicate active instances for info_hash".to_string()));
        let mut svc = PeerListenerService::new();
        let lookup = Arc::new(StaticLookup { catalog });
        svc.start(lookup);
        let port = free_port();
        svc.set_desired_port(Some(port));
        tokio::time::sleep(Duration::from_millis(300)).await;

        let stream = TcpStream::connect(("127.0.0.1", port)).await;
        assert!(stream.is_ok());
        let mut stream = stream.unwrap_or_else(|_| unreachable!());
        let hs = PeerHandshake::new([0u8; 8], [7u8; 20], *b"-UT0001-123456789012").to_bytes();
        let sent = stream.write_all(&hs).await;
        assert!(sent.is_ok());

        let mut buf = [0u8; 68];
        let read = tokio::time::timeout(Duration::from_secs(1), stream.read(&mut buf)).await;
        assert!(read.is_ok());
        assert_eq!(read.unwrap_or_else(|_| unreachable!()).unwrap_or(1), 0);

        svc.shutdown().await;
    }

    #[tokio::test]
    async fn dht_relay_follows_the_option_and_the_port() {
        let mut svc = PeerListenerService::new();
        svc.start(Arc::new(StaticLookup { catalog: HashMap::new() }));
        let port = free_port();
        svc.set_desired_port(Some(port));
        let udp_is_free = || std::net::UdpSocket::bind(("0.0.0.0", port)).is_ok();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(udp_is_free(), "off by default");

        let wait_until = |free: bool| async move {
            for _ in 0..100 {
                if std::net::UdpSocket::bind(("0.0.0.0", port)).is_ok() == free {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            false
        };
        svc.set_sharing(PeerSharing { dht: true, ..PeerSharing::default() });
        assert!(wait_until(false).await, "listening on the port of the listener");
        svc.set_sharing(PeerSharing::default());
        assert!(wait_until(true).await, "the port is free again");
        svc.shutdown().await;
    }
}
