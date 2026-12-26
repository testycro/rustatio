//! Helping other peers find each other, like a real client: peer exchange (PEX, BEP 11) on the
//! incoming connections, and a DHT node (see `dht`) that only relays. Both are off by default.

use crate::RatioFakerHandle;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerSharing {
    /// Give the peers received from the tracker to the peers that connect
    #[serde(default)]
    pub pex: bool,
    /// Answer the requests of the DHT, without ever announcing a torrent there
    #[serde(default)]
    pub dht: bool,
    /// Announce public torrents to every tracker of their list, to share the peers of all of them
    /// by PEX: of no use without it
    #[serde(default)]
    pub all_trackers: bool,
}

impl PeerSharing {
    pub const fn announces_to_all(self) -> bool {
        self.pex && self.all_trackers
    }

    /// Nothing is saved while everything is off
    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub const fn is_off(&self) -> bool {
        !(self.pex || self.dht || self.all_trackers)
    }

    /// The same options, without the one that depends on another that is off
    #[must_use]
    pub const fn normalized(self) -> Self {
        Self { all_trackers: self.announces_to_all(), ..self }
    }
}

/// Bit of the handshake telling that extended messages (BEP 10) are understood
const EXTENSION_BYTE: usize = 5;
const EXTENSION_BIT: u8 = 0x10;
/// Peer wire message carrying an extension
const EXTENDED: u8 = 20;
/// Our number for the `ut_pex` messages we receive
const OUR_PEX_ID: u8 = 1;
/// Most addresses in one message, and the shortest time between two (BEP 11)
const MAX_PEX_PEERS: usize = 50;
const PEX_INTERVAL: Duration = Duration::from_mins(1);
/// Delay before a stopped torrent closes its connections
const PEX_CHECK: Duration = Duration::from_secs(5);
/// The slots are limited: a peer does not keep one forever
const PEX_KEEP_OPEN: Duration = Duration::from_mins(10);
const PEER_IDLE_TIMEOUT: Duration = Duration::from_secs(150);
/// Longest extension message read, the others are skipped
const MAX_EXTENDED_LEN: usize = 16 * 1024;
/// Longest message accepted, a bitfield being the largest one
const MAX_MESSAGE_LEN: usize = 2 * 1024 * 1024;

pub const fn supports_extensions(reserved: &[u8; 8]) -> bool {
    reserved[EXTENSION_BYTE] & EXTENSION_BIT != 0
}

pub const fn extension_bits() -> [u8; 8] {
    let mut reserved = [0; 8];
    reserved[EXTENSION_BYTE] = EXTENSION_BIT;
    reserved
}

fn extended_message(id: u8, payload: &[u8]) -> Vec<u8> {
    let len = u32::try_from(payload.len() + 2).unwrap_or(u32::MAX);
    let mut out = len.to_be_bytes().to_vec();
    out.extend_from_slice(&[EXTENDED, id]);
    out.extend_from_slice(payload);
    out
}

fn compact(peers: &BTreeSet<SocketAddr>, v6: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for peer in peers {
        match peer.ip() {
            IpAddr::V4(ip) if !v6 => out.extend_from_slice(&ip.octets()),
            IpAddr::V6(ip) if v6 => out.extend_from_slice(&ip.octets()),
            _ => continue,
        }
        out.extend_from_slice(&peer.port().to_be_bytes());
    }
    out
}

fn pex_payload(added: &BTreeSet<SocketAddr>, dropped: &BTreeSet<SocketAddr>) -> Vec<u8> {
    let (added4, added6) = (compact(added, false), compact(added, true));
    let mut out = vec![b'd'];
    // The keys of a dictionary are sorted. No flag is claimed for the peers: nothing is known.
    for (key, value) in [
        ("added", &added4),
        ("added.f", &vec![0; added4.len() / 6]),
        ("added6", &added6),
        ("added6.f", &vec![0; added6.len() / 18]),
        ("dropped", &compact(dropped, false)),
        ("dropped6", &compact(dropped, true)),
    ] {
        out.extend_from_slice(format!("{}:{key}{}:", key.len(), value.len()).as_bytes());
        out.extend_from_slice(value);
    }
    out.push(b'e');
    out
}

/// The number the peer gave to `ut_pex` in its extended handshake, 0 when it does not want it
fn pex_id(handshake: &[u8]) -> u8 {
    use serde_bencode::value::Value;
    let Ok(Value::Dict(dict)) = crate::protocol::bencode::parse(handshake) else {
        return 0;
    };
    let Some(Value::Dict(messages)) = dict.get(b"m".as_ref()) else {
        return 0;
    };
    match messages.get(b"ut_pex".as_ref()) {
        Some(Value::Int(id)) => u8::try_from(*id).unwrap_or(0),
        _ => 0,
    }
}

/// Reads what the peer sends until it leaves. Only its extended handshake matters.
async fn read_messages(
    mut stream: impl AsyncRead + Unpin,
    peer_pex_id: watch::Sender<u8>,
) -> Result<(), String> {
    let mut skipped = [0u8; 4096];
    loop {
        let mut header = [0u8; 4];
        tokio::time::timeout(PEER_IDLE_TIMEOUT, stream.read_exact(&mut header))
            .await
            .map_err(|_| "peer is idle".to_string())?
            .map_err(|e| e.to_string())?;
        let len = u32::from_be_bytes(header) as usize;
        if len > MAX_MESSAGE_LEN {
            return Err("message too long".to_string());
        }
        if len == 0 {
            continue;
        }
        let body = async {
            let kind = stream.read_u8().await?;
            let mut left = len - 1;
            if kind == EXTENDED && (1..=MAX_EXTENDED_LEN).contains(&left) {
                let mut message = vec![0u8; left];
                stream.read_exact(&mut message).await?;
                if message[0] == 0 {
                    let _ = peer_pex_id.send(pex_id(&message[1..]));
                }
                left = 0;
            }
            while left > 0 {
                let part = left.min(skipped.len());
                stream.read_exact(&mut skipped[..part]).await?;
                left -= part;
            }
            Ok::<_, std::io::Error>(())
        };
        tokio::time::timeout(PEER_IDLE_TIMEOUT, body)
            .await
            .map_err(|_| "message not complete in time".to_string())?
            .map_err(|e| e.to_string())?;
    }
}

/// Sends the peers of the tracker, then what changed.
async fn send_peers(
    mut stream: impl AsyncWrite + Unpin,
    mut peer_pex_id: watch::Receiver<u8>,
    faker: &RatioFakerHandle,
    recipient: IpAddr,
) -> Result<(), String> {
    let port = faker.effective_port().await;
    let handshake = format!("d1:md6:ut_pexi{OUR_PEX_ID}ee1:pi{port}ee");
    stream
        .write_all(&extended_message(0, handshake.as_bytes()))
        .await
        .map_err(|e| e.to_string())?;

    let id = *peer_pex_id.wait_for(|id| *id != 0).await.map_err(|e| e.to_string())?;
    let mut sent: BTreeSet<SocketAddr> = BTreeSet::new();
    loop {
        let known: BTreeSet<SocketAddr> =
            faker.known_peers().await.into_iter().filter(|peer| peer.ip() != recipient).collect();
        // The others wait for the next message
        let added: BTreeSet<SocketAddr> =
            known.difference(&sent).copied().take(MAX_PEX_PEERS).collect();
        let dropped: BTreeSet<SocketAddr> =
            sent.difference(&known).copied().take(MAX_PEX_PEERS).collect();
        let message = if added.is_empty() && dropped.is_empty() {
            // Nothing new: a keep-alive
            vec![0; 4]
        } else {
            extended_message(id, &pex_payload(&added, &dropped))
        };
        stream.write_all(&message).await.map_err(|e| e.to_string())?;
        sent.retain(|peer| !dropped.contains(peer));
        sent.extend(added);
        tokio::time::sleep(PEX_INTERVAL).await;
    }
}

/// Ends when the option is disabled or the torrent stops
async fn until_disabled(mut sharing: watch::Receiver<PeerSharing>, faker: &RatioFakerHandle) {
    while sharing.borrow_and_update().pex && faker.is_peer_connectable().await {
        if let Ok(Err(_)) = tokio::time::timeout(PEX_CHECK, sharing.changed()).await {
            return;
        }
    }
}

/// Peer exchange on a connection whose handshake is done
pub async fn exchange_peers(
    stream: tokio::net::TcpStream,
    faker: &RatioFakerHandle,
    recipient: IpAddr,
    sharing: watch::Receiver<PeerSharing>,
) -> Result<(), String> {
    let (reader, writer) = stream.into_split();
    let (id_tx, id_rx) = watch::channel(0);
    let exchange = async {
        tokio::select! {
            result = read_messages(reader, id_tx) => result,
            result = send_peers(writer, id_rx, faker, recipient) => result,
            () = until_disabled(sharing, faker) => Ok(()),
        }
    };
    tokio::time::timeout(PEX_KEEP_OPEN, exchange).await.unwrap_or(Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addresses(list: &[&str]) -> BTreeSet<SocketAddr> {
        list.iter().filter_map(|peer| peer.parse().ok()).collect()
    }

    #[test]
    fn pex_message_is_valid_and_sorted() {
        let added = addresses(&["1.2.3.4:6881", "[2001:db8::1]:51413"]);
        let payload = pex_payload(&added, &addresses(&["5.6.7.8:1"]));
        let entries = crate::protocol::bencode::dict_entries(&payload).unwrap_or_default();
        let keys: Vec<&[u8]> = entries.iter().map(|(key, _)| *key).collect();
        assert!(keys.is_sorted());
        assert_eq!(entries[0], (&b"added"[..], &b"6:\x01\x02\x03\x04\x1a\xe1"[..]));
        assert_eq!(entries[2].1.len(), "18:".len() + 18);
        assert_eq!(entries[4], (&b"dropped"[..], &b"6:\x05\x06\x07\x08\x00\x01"[..]));
    }

    #[test]
    fn pex_id_is_read_from_the_handshake() {
        assert_eq!(pex_id(b"d1:md6:ut_pexi3eee"), 3);
        assert_eq!(pex_id(b"d1:md6:ut_pexi0eee"), 0);
        assert_eq!(pex_id(b"d1:md6:ut_pexi999eee"), 0);
        assert_eq!(pex_id(b"garbage"), 0);
    }
}
