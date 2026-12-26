//! Announce to and scrape a `udp://` tracker (BEP 15)

use super::tracker::{
    compact_peers, AnnounceRequest, AnnounceResponse, ScrapeResponse, TrackerError, TrackerEvent,
};
use std::future::Future;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::UdpSocket;

const PROTOCOL_ID: u64 = 0x0417_2710_1980;
const CONNECT: u32 = 0;
const ANNOUNCE: u32 = 1;
const SCRAPE: u32 = 2;
/// For the whole request, as for the HTTP trackers
const TIMEOUT: Duration = Duration::from_secs(30);
/// Packets get lost: each try waits longer for its answer
const TRIES: [Duration; 3] =
    [Duration::from_secs(4), Duration::from_secs(8), Duration::from_secs(12)];

pub fn is_udp(tracker_url: &str) -> bool {
    tracker_url.get(..6).is_some_and(|scheme| scheme.eq_ignore_ascii_case("udp://"))
}

/// UDP cannot go through the proxy, and must not go around it
pub fn check_proxy() -> Result<(), TrackerError> {
    if crate::proxy::in_use() {
        return Err(proxy_refused());
    }
    Ok(())
}

fn proxy_refused() -> TrackerError {
    TrackerError::HttpError(
        "udp:// trackers cannot go through the proxy, request not sent".to_string(),
    )
}

fn invalid(message: &str) -> TrackerError {
    TrackerError::InvalidResponse(message.to_string())
}

fn network(error: &std::io::Error) -> TrackerError {
    TrackerError::HttpError(error.to_string())
}

fn no_answer() -> TrackerError {
    TrackerError::HttpError("the UDP tracker does not answer".to_string())
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Sends a request and waits for its answer: same transaction, and the action asked for
async fn exchange(
    socket: &UdpSocket,
    action: u32,
    request: impl Fn(u32) -> Vec<u8>,
) -> Result<Vec<u8>, TrackerError> {
    let mut buffer = [0u8; 4096];
    for wait in TRIES {
        if crate::proxy::is_set() {
            return Err(proxy_refused());
        }
        let transaction: u32 = rand::random();
        socket.send(&request(transaction)).await.map_err(|e| network(&e))?;
        let answer = async {
            loop {
                let len = socket.recv(&mut buffer).await.map_err(|e| network(&e))?;
                if number(&buffer[..len], 4) == Some(transaction) {
                    return Ok::<_, TrackerError>(len);
                }
            }
        };
        let Ok(len) = tokio::time::timeout(wait, answer).await else {
            continue;
        };
        let answer = &buffer[..len?];
        return match number(answer, 0) {
            Some(received) if received == action => Ok(answer.to_vec()),
            Some(3) => {
                let reason = String::from_utf8_lossy(&answer[8..]).trim().to_string();
                Err(TrackerError::TrackerFailure(reason))
            }
            _ => Err(invalid("Unexpected answer of the UDP tracker")),
        };
    }
    Err(no_answer())
}

fn announce_packet(connection: &[u8], transaction: u32, request: &AnnounceRequest) -> Vec<u8> {
    let mut peer_id = request.peer_id.as_bytes().to_vec();
    peer_id.resize(20, 0);
    let event: u32 = match request.event {
        TrackerEvent::None => 0,
        TrackerEvent::Completed => 1,
        TrackerEvent::Started => 2,
        TrackerEvent::Stopped => 3,
    };
    let key = request.key.as_deref().and_then(|key| u32::from_str_radix(key, 16).ok());
    let wanted = request.numwant.and_then(|count| i32::try_from(count).ok()).unwrap_or(-1);

    let mut out = connection.to_vec();
    out.extend_from_slice(&ANNOUNCE.to_be_bytes());
    out.extend_from_slice(&transaction.to_be_bytes());
    out.extend_from_slice(&request.info_hash);
    out.extend_from_slice(&peer_id);
    out.extend_from_slice(&request.downloaded.to_be_bytes());
    out.extend_from_slice(&request.left.to_be_bytes());
    out.extend_from_slice(&request.uploaded.to_be_bytes());
    out.extend_from_slice(&event.to_be_bytes());
    // The address is the one the packet comes from
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&key.unwrap_or(0).to_be_bytes());
    out.extend_from_slice(&wanted.to_be_bytes());
    out.extend_from_slice(&request.port.to_be_bytes());
    out
}

struct Connection {
    socket: UdpSocket,
    id: Vec<u8>,
    v6: bool,
}

async fn connect(tracker_url: &str) -> Result<Connection, TrackerError> {
    let url = url::Url::parse(tracker_url)?;
    let host = url.host_str().ok_or_else(|| invalid("No host in the tracker URL"))?;
    let port = url.port().ok_or_else(|| invalid("No port in the tracker URL"))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let addresses: Vec<SocketAddr> =
        tokio::net::lookup_host((host, port)).await.map_err(|e| network(&e))?.collect();
    let address = addresses
        .iter()
        .find(|address| address.is_ipv4())
        .or_else(|| addresses.first())
        .ok_or_else(|| invalid("Unknown tracker host"))?;

    let local = if address.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let socket = UdpSocket::bind(local).await.map_err(|e| network(&e))?;
    // Only the packets of the tracker are received
    socket.connect(address).await.map_err(|e| network(&e))?;

    let connected = exchange(&socket, CONNECT, |transaction| {
        let mut out = PROTOCOL_ID.to_be_bytes().to_vec();
        out.extend_from_slice(&CONNECT.to_be_bytes());
        out.extend_from_slice(&transaction.to_be_bytes());
        out
    })
    .await?;
    let id = connected.get(8..16).ok_or_else(|| invalid("Answer too short"))?;
    Ok(Connection { v6: address.is_ipv6(), id: id.to_vec(), socket })
}

async fn limited<T>(
    request: impl Future<Output = Result<T, TrackerError>>,
) -> Result<T, TrackerError> {
    tokio::time::timeout(TIMEOUT, request).await.unwrap_or_else(|_| Err(no_answer()))
}

pub async fn announce(
    tracker_url: &str,
    request: &AnnounceRequest,
) -> Result<AnnounceResponse, TrackerError> {
    limited(async {
        let connection = connect(tracker_url).await?;
        let answer = exchange(&connection.socket, ANNOUNCE, |transaction| {
            announce_packet(&connection.id, transaction, request)
        })
        .await?;
        let (Some(interval), Some(leechers), Some(seeders)) =
            (number(&answer, 8), number(&answer, 12), number(&answer, 16))
        else {
            return Err(invalid("Answer too short"));
        };
        Ok(AnnounceResponse {
            interval: interval.into(),
            min_interval: None,
            tracker_id: None,
            complete: seeders.into(),
            incomplete: leechers.into(),
            warning: None,
            peers: compact_peers(&answer[20..], connection.v6),
        })
    })
    .await
}

pub async fn scrape(
    tracker_url: &str,
    info_hash: &[u8; 20],
) -> Result<ScrapeResponse, TrackerError> {
    limited(async {
        let connection = connect(tracker_url).await?;
        let answer = exchange(&connection.socket, SCRAPE, |transaction| {
            let mut out = connection.id.clone();
            out.extend_from_slice(&SCRAPE.to_be_bytes());
            out.extend_from_slice(&transaction.to_be_bytes());
            out.extend_from_slice(info_hash);
            out
        })
        .await?;
        let (Some(seeders), Some(downloaded), Some(leechers)) =
            (number(&answer, 8), number(&answer, 12), number(&answer, 16))
        else {
            return Err(invalid("Answer too short"));
        };
        Ok(ScrapeResponse {
            complete: seeders.into(),
            incomplete: leechers.into(),
            downloaded: downloaded.into(),
            name: None,
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> AnnounceRequest {
        AnnounceRequest {
            info_hash: [7; 20],
            peer_id: "-qB5000-abcdefghijkl".to_string(),
            port: 6881,
            uploaded: 3,
            downloaded: 1,
            left: 2,
            compact: true,
            no_peer_id: false,
            event: TrackerEvent::Started,
            ip: None,
            numwant: Some(50),
            key: Some("0000ABCD".to_string()),
            tracker_id: None,
        }
    }

    #[tokio::test]
    async fn announces_and_reads_the_peers() -> Result<(), Box<dyn std::error::Error>> {
        let tracker = UdpSocket::bind("127.0.0.1:0").await?;
        let url = format!("udp://{}/announce", tracker.local_addr()?);
        let server = tokio::spawn(async move {
            let mut buffer = [0; 200];
            let (_, client) = tracker.recv_from(&mut buffer).await?;
            let mut out = [0u8; 16];
            out[4..8].copy_from_slice(&buffer[12..16]);
            out[8..].copy_from_slice(b"connect!");
            // An answer to something else is ignored
            tracker.send_to(&[9; 16], client).await?;
            tracker.send_to(&out, client).await?;

            let (len, _) = tracker.recv_from(&mut buffer).await?;
            let mut out = vec![0, 0, 0, 1];
            out.extend_from_slice(&buffer[12..16]);
            out.extend_from_slice(&[0, 0, 7, 8, 0, 0, 0, 4, 0, 0, 0, 5]);
            out.extend_from_slice(&[1, 2, 3, 4, 0x1a, 0xe1, 10, 0, 0, 1, 0x1a, 0xe1]);
            tracker.send_to(&out, client).await?;
            Ok::<_, std::io::Error>(buffer[..len].to_vec())
        });

        let response = announce(&url, &request()).await?;
        assert_eq!((response.interval, response.complete, response.incomplete), (1800, 5, 4));
        assert_eq!(response.peers, vec!["1.2.3.4:6881".parse()?]);

        let sent = server.await??;
        assert_eq!(sent.len(), 98);
        assert_eq!(&sent[..8], b"connect!");
        assert_eq!(
            sent[56..80],
            [0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 3]
        );
        assert_eq!(sent[80..84], [0, 0, 0, 2]);
        assert_eq!(sent[88..], [0, 0, 0xab, 0xcd, 0, 0, 0, 50, 0x1a, 0xe1]);
        Ok(())
    }

    #[tokio::test]
    async fn scrapes() -> Result<(), Box<dyn std::error::Error>> {
        let tracker = UdpSocket::bind("127.0.0.1:0").await?;
        let url = format!("udp://{}/announce", tracker.local_addr()?);
        let server = tokio::spawn(async move {
            let mut buffer = [0; 200];
            for counts in [&b"connect!"[..], &[0, 0, 0, 5, 0, 0, 0, 9, 0, 0, 0, 4]] {
                let (_, client) = tracker.recv_from(&mut buffer).await?;
                // The action and the transaction, as received
                let out = [&buffer[8..16], counts].concat();
                tracker.send_to(&out, client).await?;
            }
            Ok::<_, std::io::Error>(buffer[16..36].to_vec())
        });
        let found = scrape(&url, &[7; 20]).await?;
        assert_eq!((found.complete, found.downloaded, found.incomplete), (5, 9, 4));
        assert_eq!(server.await??, [7; 20]);
        Ok(())
    }
}
