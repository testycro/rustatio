//! A DHT node (BEP 5, IPv4) that only relays: it answers the other clients and remembers the peers
//! they announce, but never announces nor searches a torrent itself.

use crate::protocol::{bencode, tracker::is_public_peer};
use crate::{log_info, log_warn};
use serde_bencode::value::Value;
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;

type Id = [u8; 20];
type Dict = HashMap<Vec<u8>, Value>;

/// Known nodes every client starts from
const BOOTSTRAP: [&str; 4] = [
    "router.bittorrent.com:6881",
    "dht.transmissionbt.com:6881",
    "router.utorrent.com:6881",
    "dht.libtorrent.org:25401",
];
/// Nodes per bucket, and per answer
const K: usize = 8;
const TICK: Duration = Duration::from_secs(5);
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
/// A node not heard of for this long is checked again
const NODE_STALE: Duration = Duration::from_mins(15);
const MAX_FAILURES: u8 = 2;
/// Queries waiting for an answer: the rest of the discovery waits
const MAX_PENDING: usize = 64;
/// Delay between two searches that keep the table filled
const REFRESH: Duration = Duration::from_mins(5);
const REFRESH_WHEN_EMPTY: Duration = Duration::from_secs(30);
const TOKEN_ROTATION: Duration = Duration::from_mins(5);
const PEER_LIFETIME: Duration = Duration::from_mins(30);
const MAX_TORRENTS: usize = 2000;
const MAX_PEERS_PER_TORRENT: usize = 100;
/// Peers in one answer: it must fit in one packet
const MAX_VALUES: usize = 50;
/// Different nodes that must agree on our address before the identifier follows it
const ADDRESS_VOTES: usize = 3;
/// Requests answered to one address per period: the answers are larger than the requests, a
/// forged sender address must not turn this node against someone.
const REQUESTS_PER_PERIOD: u32 = 40;
const REQUEST_PERIOD: Duration = Duration::from_secs(10);
const MAX_TRACKED_ADDRESSES: usize = 10_000;

#[derive(Clone)]
struct Contact {
    id: Id,
    addr: SocketAddrV4,
    seen: Instant,
    failures: u8,
}

struct Pending {
    addr: SocketAddrV4,
    sent: Instant,
}

struct Node {
    id: Id,
    /// Nodes that answered us, by number of leading bits shared with our identifier
    buckets: Vec<Vec<Contact>>,
    pending: HashMap<u16, Pending>,
    next_query: u16,
    torrents: HashMap<Id, HashMap<SocketAddrV4, Instant>>,
    secrets: [[u8; 16]; 2],
    secrets_since: Instant,
    requests: HashMap<Ipv4Addr, u32>,
    requests_since: Instant,
    /// Our address as seen by the nodes, and who said so
    address_votes: HashMap<Ipv4Addr, Vec<Ipv4Addr>>,
    address: Option<Ipv4Addr>,
    refreshed: Option<Instant>,
    /// Nodes of the local network are only accepted by the tests
    accept_local: bool,
}

/// A packet to send
type Packet = (Vec<u8>, SocketAddrV4);

fn distance(one: &Id, other: &Id) -> Id {
    std::array::from_fn(|i| one[i] ^ other[i])
}

fn shared_bits(one: &Id, other: &Id) -> usize {
    let distance = distance(one, other);
    let bytes = distance.iter().take_while(|byte| **byte == 0).count();
    distance.get(bytes).map_or(159, |byte| bytes * 8 + byte.leading_zeros() as usize)
}

fn crc32c(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ if crc & 1 == 1 { 0x82f6_3b78 } else { 0 }
        })
    })
}

/// An identifier bound to our address (BEP 42): other nodes ignore those that are not
fn secure_id(address: Ipv4Addr, mut id: Id) -> Id {
    let seed = id[19];
    let masked = (u32::from(address) & 0x030f_3fff) | (u32::from(seed & 7) << 29);
    let crc = crc32c(&masked.to_be_bytes()).to_be_bytes();
    id[0] = crc[0];
    id[1] = crc[1];
    id[2] = (crc[2] & 0xf8) | (id[2] & 7);
    id
}

const fn compact_addr(addr: SocketAddrV4) -> [u8; 6] {
    let ip = addr.ip().octets();
    let port = addr.port().to_be_bytes();
    [ip[0], ip[1], ip[2], ip[3], port[0], port[1]]
}

fn read_addr(bytes: &[u8]) -> Option<SocketAddrV4> {
    let bytes: [u8; 6] = bytes.try_into().ok()?;
    let ip = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
    Some(SocketAddrV4::new(ip, u16::from_be_bytes([bytes[4], bytes[5]])))
}

fn bytes<'a>(dict: &'a Dict, key: &[u8]) -> Option<&'a [u8]> {
    match dict.get(key) {
        Some(Value::Bytes(value)) => Some(value),
        _ => None,
    }
}

fn id_of(dict: &Dict, key: &[u8]) -> Option<Id> {
    bytes(dict, key)?.try_into().ok()
}

fn string(out: &mut Vec<u8>, value: &[u8]) {
    out.extend_from_slice(format!("{}:", value.len()).as_bytes());
    out.extend_from_slice(value);
}

impl Node {
    fn new(now: Instant, accept_local: bool) -> Self {
        Self {
            id: rand::random(),
            buckets: vec![Vec::new(); 160],
            pending: HashMap::new(),
            next_query: rand::random(),
            torrents: HashMap::new(),
            secrets: rand::random(),
            secrets_since: now,
            requests: HashMap::new(),
            requests_since: now,
            address_votes: HashMap::new(),
            address: None,
            refreshed: None,
            accept_local,
        }
    }

    fn size(&self) -> usize {
        self.buckets.iter().map(Vec::len).sum()
    }

    fn usable(&self, addr: SocketAddrV4) -> bool {
        addr.port() != 0 && (self.accept_local || is_public_peer(&addr.into()))
    }

    fn insert(&mut self, id: Id, addr: SocketAddrV4, now: Instant) {
        if id == self.id || !self.usable(addr) {
            return;
        }
        let bucket = &mut self.buckets[shared_bits(&self.id, &id)];
        if let Some(known) = bucket.iter_mut().find(|contact| contact.id == id) {
            // Another address cannot take the place of a node that works
            if known.addr == addr {
                known.seen = now;
                known.failures = 0;
            }
            return;
        }
        let contact = Contact { id, addr, seen: now, failures: 0 };
        if bucket.len() < K {
            bucket.push(contact);
        } else if let Some(bad) = bucket.iter_mut().find(|contact| contact.failures > 0) {
            *bad = contact;
        }
    }

    fn closest(&self, target: &Id) -> Vec<&Contact> {
        let mut contacts: Vec<&Contact> =
            self.buckets.iter().flatten().filter(|contact| contact.failures == 0).collect();
        contacts.sort_by_key(|contact| distance(&contact.id, target));
        contacts.truncate(K);
        contacts
    }

    fn compact_nodes(&self, target: &Id) -> Vec<u8> {
        self.closest(target)
            .iter()
            .flat_map(|contact| contact.id.into_iter().chain(compact_addr(contact.addr)))
            .collect()
    }

    /// Asks `to` for the nodes near `target`
    fn find_node(&mut self, to: SocketAddrV4, target: &Id, now: Instant) -> Option<Packet> {
        if self.pending.len() >= MAX_PENDING || self.pending.values().any(|query| query.addr == to)
        {
            return None;
        }
        self.next_query = self.next_query.wrapping_add(1);
        self.pending.insert(self.next_query, Pending { addr: to, sent: now });
        let mut out = b"d1:ad2:id".to_vec();
        string(&mut out, &self.id);
        out.extend_from_slice(b"6:target");
        string(&mut out, target);
        out.extend_from_slice(b"e1:q9:find_node1:t2:");
        out.extend_from_slice(&self.next_query.to_be_bytes());
        out.extend_from_slice(b"1:y1:qe");
        Some((out, to))
    }

    fn token(secret: &[u8; 16], ip: Ipv4Addr) -> Vec<u8> {
        let mut hasher = Sha1::new();
        hasher.update(secret);
        hasher.update(ip.octets());
        hasher.finalize()[..8].to_vec()
    }

    fn allow_request(&mut self, from: Ipv4Addr, now: Instant) -> bool {
        if now.duration_since(self.requests_since) >= REQUEST_PERIOD {
            self.requests.clear();
            self.requests_since = now;
        }
        if self.requests.len() >= MAX_TRACKED_ADDRESSES && !self.requests.contains_key(&from) {
            return false;
        }
        let count = self.requests.entry(from).or_insert(0);
        *count += 1;
        *count <= REQUESTS_PER_PERIOD
    }

    fn handle(&mut self, packet: &[u8], from: SocketAddrV4, now: Instant) -> Vec<Packet> {
        let Ok(Value::Dict(message)) = bencode::parse(packet) else {
            return Vec::new();
        };
        match bytes(&message, b"y") {
            Some(b"q") => self.handle_request(&message, from, now),
            Some(b"r") => self.handle_answer(&message, from, now),
            Some(b"e") => {
                if self.take_query(&message, from).is_some() {
                    self.useless_answer(from);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn handle_request(&mut self, message: &Dict, from: SocketAddrV4, now: Instant) -> Vec<Packet> {
        // The identifier of the request is sent back as it is, whatever its length
        let Some(tid) = bytes(message, b"t").filter(|tid| tid.len() <= 20) else {
            return Vec::new();
        };
        let Some(Value::Dict(args)) = message.get(b"a".as_ref()) else {
            return Vec::new();
        };
        let Some(sender) = id_of(args, b"id") else {
            return Vec::new();
        };
        if !self.allow_request(*from.ip(), now) {
            return Vec::new();
        }

        let answer = match bytes(message, b"q") {
            Some(b"ping") => Ok(self.answer(None, None, None)),
            Some(b"find_node") => id_of(args, b"target")
                .map(|target| self.answer(Some(self.compact_nodes(&target)), None, None))
                .ok_or("203:Invalid target"),
            Some(b"get_peers") => id_of(args, b"info_hash")
                .map(|hash| self.answer_get_peers(&hash, *from.ip(), now))
                .ok_or("203:Invalid info_hash"),
            Some(b"announce_peer") => self.store_peer(args, from, now),
            _ => Err("204:Method Unknown"),
        };

        let mut out = b"d".to_vec();
        match &answer {
            Ok(body) => {
                out.extend_from_slice(b"2:ip");
                string(&mut out, &compact_addr(from));
                out.extend_from_slice(b"1:r");
                out.extend_from_slice(body);
            }
            Err(error) => {
                let (code, text) = error.split_once(':').unwrap_or(("202", error));
                out.extend_from_slice(format!("1:eli{code}e{}:{text}e", text.len()).as_bytes());
            }
        }
        out.extend_from_slice(b"1:t");
        string(&mut out, tid);
        out.extend_from_slice(if answer.is_ok() { b"1:y1:re" } else { b"1:y1:ee" });
        let mut packets = vec![(out, from)];

        // A new node, unless it said that it answers nobody (BEP 43). It is added once it answers.
        let read_only = matches!(message.get(b"ro".as_ref()), Some(Value::Int(1)));
        let bucket = &self.buckets[shared_bits(&self.id, &sender)];
        let interesting = bucket.len() < K && !bucket.iter().any(|contact| contact.id == sender);
        if !read_only && interesting && self.usable(from) {
            let own = self.id;
            packets.extend(self.find_node(from, &own, now));
        }
        packets
    }

    /// The body of an answer, its keys sorted
    fn answer(
        &self,
        nodes: Option<Vec<u8>>,
        token: Option<Vec<u8>>,
        values: Option<Vec<[u8; 6]>>,
    ) -> Vec<u8> {
        let mut out = b"d2:id".to_vec();
        string(&mut out, &self.id);
        if let Some(nodes) = nodes {
            out.extend_from_slice(b"5:nodes");
            string(&mut out, &nodes);
        }
        if let Some(token) = token {
            out.extend_from_slice(b"5:token");
            string(&mut out, &token);
        }
        if let Some(values) = values {
            out.extend_from_slice(b"6:valuesl");
            for value in values {
                string(&mut out, &value);
            }
            out.push(b'e');
        }
        out.push(b'e');
        out
    }

    fn answer_get_peers(&self, hash: &Id, from: Ipv4Addr, now: Instant) -> Vec<u8> {
        let values: Vec<[u8; 6]> = self
            .torrents
            .get(hash)
            .into_iter()
            .flatten()
            .filter(|(_, since)| now.duration_since(**since) < PEER_LIFETIME)
            .map(|(peer, _)| compact_addr(*peer))
            .take(MAX_VALUES)
            .collect();
        self.answer(
            Some(self.compact_nodes(hash)),
            Some(Self::token(&self.secrets[0], from)),
            (!values.is_empty()).then_some(values),
        )
    }

    fn store_peer(
        &mut self,
        args: &Dict,
        from: SocketAddrV4,
        now: Instant,
    ) -> Result<Vec<u8>, &'static str> {
        let hash = id_of(args, b"info_hash").ok_or("203:Invalid info_hash")?;
        let token = bytes(args, b"token").ok_or("203:Missing token")?;
        if !self.secrets.iter().any(|secret| Self::token(secret, *from.ip()) == token) {
            return Err("203:Bad token");
        }
        let implied =
            matches!(args.get(b"implied_port".as_ref()), Some(Value::Int(port)) if *port != 0);
        let port = if implied {
            from.port()
        } else {
            bencode::get_int(args, "port")
                .ok()
                .and_then(|port| u16::try_from(port).ok())
                .ok_or("203:Invalid port")?
        };
        let peer = SocketAddrV4::new(*from.ip(), port);
        if self.usable(peer)
            && (self.torrents.len() < MAX_TORRENTS || self.torrents.contains_key(&hash))
        {
            let peers = self.torrents.entry(hash).or_default();
            if peers.len() < MAX_PEERS_PER_TORRENT || peers.contains_key(&peer) {
                peers.insert(peer, now);
            }
        }
        Ok(self.answer(None, None, None))
    }

    /// The query this message answers: only the node that was asked can answer
    fn take_query(&mut self, message: &Dict, from: SocketAddrV4) -> Option<Pending> {
        let tid = u16::from_be_bytes(bytes(message, b"t")?.try_into().ok()?);
        self.pending.get(&tid).filter(|query| query.addr == from)?;
        self.pending.remove(&tid)
    }

    /// A node that only answers like this ends up forgotten, as if it did not answer
    fn useless_answer(&mut self, from: SocketAddrV4) {
        for contact in self.buckets.iter_mut().flatten().filter(|contact| contact.addr == from) {
            contact.failures = contact.failures.saturating_add(1);
        }
    }

    fn handle_answer(&mut self, message: &Dict, from: SocketAddrV4, now: Instant) -> Vec<Packet> {
        if self.take_query(message, from).is_none() {
            return Vec::new();
        }
        let Some(Value::Dict(answer)) = message.get(b"r".as_ref()) else {
            self.useless_answer(from);
            return Vec::new();
        };
        let Some(id) = id_of(answer, b"id") else {
            self.useless_answer(from);
            return Vec::new();
        };
        // It may have started again with another identifier
        for bucket in &mut self.buckets {
            bucket.retain(|contact| contact.addr != from || contact.id == id);
        }
        self.insert(id, from, now);
        if let Some(seen_as) = bytes(message, b"ip").and_then(read_addr) {
            self.vote_address(*seen_as.ip(), *from.ip());
        }

        // Meet the nodes it knows, as long as there is room for them
        let own = self.id;
        let mut packets = Vec::new();
        for node in bytes(answer, b"nodes").unwrap_or_default().as_chunks::<26>().0 {
            let (Ok(id), Some(addr)) = (Id::try_from(&node[..20]), read_addr(&node[20..])) else {
                continue;
            };
            let bucket = &self.buckets[shared_bits(&own, &id)];
            if id != own
                && bucket.len() < K
                && !bucket.iter().any(|contact| contact.id == id)
                && self.usable(addr)
            {
                packets.extend(self.find_node(addr, &own, now));
            }
        }
        packets
    }

    fn vote_address(&mut self, address: Ipv4Addr, voter: Ipv4Addr) {
        if self.address == Some(address) || !is_public_peer(&SocketAddr::new(address.into(), 1)) {
            return;
        }
        if self.address_votes.len() > MAX_PENDING {
            self.address_votes.clear();
        }
        let voters = self.address_votes.entry(address).or_default();
        if !voters.contains(&voter) {
            voters.push(voter);
        }
        if voters.len() < ADDRESS_VOTES {
            return;
        }
        self.address = Some(address);
        self.address_votes.clear();
        self.id = secure_id(address, self.id);
        // The buckets depend on our identifier
        for contact in
            std::mem::replace(&mut self.buckets, vec![Vec::new(); 160]).into_iter().flatten()
        {
            self.insert(contact.id, contact.addr, contact.seen);
        }
    }

    /// Cleans up and keeps the table alive. `true` when the bootstrap nodes are needed.
    fn tick(&mut self, now: Instant) -> (Vec<Packet>, bool) {
        let mut silent = Vec::new();
        self.pending.retain(|_, query| {
            let waiting = now.duration_since(query.sent) < QUERY_TIMEOUT;
            if !waiting {
                silent.push(query.addr);
            }
            waiting
        });
        for bucket in &mut self.buckets {
            for contact in bucket.iter_mut().filter(|contact| silent.contains(&contact.addr)) {
                contact.failures = contact.failures.saturating_add(1);
            }
            bucket.retain(|contact| contact.failures < MAX_FAILURES);
        }

        if now.duration_since(self.secrets_since) >= TOKEN_ROTATION {
            self.secrets = [rand::random(), self.secrets[0]];
            self.secrets_since = now;
            self.torrents.retain(|_, peers| {
                peers.retain(|_, since| now.duration_since(*since) < PEER_LIFETIME);
                !peers.is_empty()
            });
        }

        let own = self.id;
        let mut packets = Vec::new();
        let stale: Vec<SocketAddrV4> = self
            .buckets
            .iter()
            .flatten()
            .filter(|contact| contact.failures > 0 || now.duration_since(contact.seen) > NODE_STALE)
            .map(|contact| contact.addr)
            .take(K)
            .collect();
        for addr in stale {
            packets.extend(self.find_node(addr, &own, now));
        }

        let few = self.size() < K;
        let delay = if few { REFRESH_WHEN_EMPTY } else { REFRESH };
        let due = self.refreshed.is_none_or(|last| now.duration_since(last) >= delay);
        if due {
            self.refreshed = Some(now);
            // Any part of the network, not only our neighbors
            let target: Id = rand::random();
            let near: Vec<SocketAddrV4> =
                self.closest(&target).iter().map(|contact| contact.addr).collect();
            for addr in near {
                packets.extend(self.find_node(addr, &target, now));
            }
        }
        (packets, due && few)
    }
}

async fn send(socket: &UdpSocket, packets: Vec<Packet>) {
    for (packet, to) in packets {
        // Best effort: UDP
        let _ = socket.send_to(&packet, to).await;
    }
}

async fn resolve(host: &str) -> Vec<SocketAddrV4> {
    let Ok(addresses) = tokio::net::lookup_host(host).await else {
        return Vec::new();
    };
    addresses
        .filter_map(|addr| match addr {
            SocketAddr::V4(addr) => Some(addr),
            SocketAddr::V6(_) => None,
        })
        .take(1)
        .collect()
}

async fn run(socket: UdpSocket, bootstrap: Vec<String>, accept_local: bool) {
    let mut node = Node::new(Instant::now(), accept_local);
    let started = Instant::now();
    let mut announced = false;
    let mut timer = tokio::time::interval(TICK);
    let mut buffer = [0u8; 2048];
    loop {
        tokio::select! {
            received = socket.recv_from(&mut buffer) => match received {
                Ok((len, from)) => {
                    if let (IpAddr::V4(ip), port) = (from.ip(), from.port()) {
                        let from = SocketAddrV4::new(ip, port);
                        let packets = node.handle(&buffer[..len], from, Instant::now());
                        send(&socket, packets).await;
                    }
                }
                // Such as "port unreachable" after a packet to a node that left
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            },
            _ = timer.tick() => {
                let (packets, lonely) = node.tick(Instant::now());
                send(&socket, packets).await;
                if lonely {
                    for host in &bootstrap {
                        for addr in resolve(host).await {
                            let own = node.id;
                            let query = node.find_node(addr, &own, Instant::now());
                            send(&socket, query.into_iter().collect()).await;
                        }
                    }
                }
                if !announced && node.size() >= K {
                    announced = true;
                    log_info!("DHT relay connected to {} nodes", node.size());
                } else if !announced && started.elapsed() > Duration::from_mins(1) {
                    announced = true;
                    if node.size() == 0 {
                        log_warn!("DHT relay: no node answers, is the UDP traffic blocked?");
                    } else {
                        log_info!("DHT relay connected to {} nodes only", node.size());
                    }
                }
            }
        }
    }
}

/// Starts the node on this port. It stops when the returned task is aborted.
pub async fn start(port: u16) -> std::io::Result<tokio::task::JoinHandle<()>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).await?;
    let bootstrap = BOOTSTRAP.iter().map(ToString::to_string).collect();
    Ok(tokio::spawn(run(socket, bootstrap, false)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from(last: u8) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::new(9, 9, 9, last), 6000)
    }

    fn dict(packet: &[u8]) -> Dict {
        match bencode::parse(packet) {
            Ok(Value::Dict(dict)) => dict,
            _ => Dict::new(),
        }
    }

    fn body(packets: &[Packet]) -> Dict {
        match dict(&packets[0].0).remove(b"r".as_ref()) {
            Some(Value::Dict(body)) => body,
            _ => Dict::new(),
        }
    }

    /// `ro` keeps the node from asking something back
    fn request(method: &str, args: &[u8], tid: &[u8]) -> Vec<u8> {
        let mut out = b"d1:ad2:id20:abcdefghij0123456789".to_vec();
        out.extend_from_slice(args);
        out.extend_from_slice(format!("e1:q{}:{method}2:roi1e1:t", method.len()).as_bytes());
        string(&mut out, tid);
        out.extend_from_slice(b"1:y1:qe");
        out
    }

    #[test]
    fn the_request_identifier_is_sent_back_whatever_its_length() {
        let now = Instant::now();
        let mut node = Node::new(now, false);
        for tid in [&b"a"[..], b"\x00\xff", b"abcd", b"12345678"] {
            let packets = node.handle(&request("ping", b"", tid), from(1), now);
            assert_eq!(packets.len(), 1);
            assert_eq!(bytes(&dict(&packets[0].0), b"t"), Some(tid));
            assert_eq!(id_of(&body(&packets), b"id"), Some(node.id));
        }
        let unknown = node.handle(&request("vote", b"", b"aa"), from(1), now);
        assert_eq!(bytes(&dict(&unknown[0].0), b"y"), Some(&b"e"[..]));
        assert_eq!(node.handle(b"garbage", from(1), now), Vec::new());
    }

    #[test]
    fn announced_peers_are_given_to_the_others_until_they_expire() {
        let now = Instant::now();
        let mut node = Node::new(now, false);
        let hash = b"9:info_hash20:hhhhhhhhhhhhhhhhhhhh";
        let first = body(&node.handle(&request("get_peers", hash, b"aa"), from(1), now));
        assert!(!first.contains_key(b"values".as_ref()));
        let token = bytes(&first, b"token").unwrap_or_default().to_vec();

        let mut args = hash.to_vec();
        args.extend_from_slice(b"4:porti7000e5:token");
        string(&mut args, &token);
        let stolen = node.handle(&request("announce_peer", &args, b"aa"), from(2), now);
        assert_eq!(bytes(&dict(&stolen[0].0), b"y"), Some(&b"e"[..]));
        let stored = node.handle(&request("announce_peer", &args, b"aa"), from(1), now);
        assert_eq!(bytes(&dict(&stored[0].0), b"y"), Some(&b"r"[..]));

        let found = body(&node.handle(&request("get_peers", hash, b"aa"), from(3), now));
        let peer = Value::Bytes(vec![9, 9, 9, 1, 0x1b, 0x58]);
        assert_eq!(found.get(b"values".as_ref()), Some(&Value::List(vec![peer])));
        let later = now + PEER_LIFETIME;
        let expired = body(&node.handle(&request("get_peers", hash, b"aa"), from(3), later));
        assert!(!expired.contains_key(b"values".as_ref()));
    }

    #[test]
    fn only_the_node_that_was_asked_can_answer() {
        let now = Instant::now();
        let mut node = Node::new(now, false);
        let own = node.id;
        let query = node.find_node(from(1), &own, now);
        assert!(query.is_some());
        let mut answer = b"d1:rd2:id20:abcdefghij0123456789e1:t2:".to_vec();
        answer.extend_from_slice(&node.next_query.to_be_bytes());
        answer.extend_from_slice(b"1:y1:re");
        node.handle(&answer, from(2), now);
        assert_eq!(node.size(), 0);
        node.handle(&answer, from(1), now);
        assert_eq!(node.size(), 1);

        // A node that stops answering is forgotten
        for step in 0..10 {
            node.tick(now + NODE_STALE + TICK * (step + 1));
        }
        assert_eq!(node.size(), 0);
    }

    #[test]
    fn a_node_that_changed_or_answers_errors_is_not_asked_forever() {
        let now = Instant::now();
        let mut node = Node::new(now, false);
        let own = node.id;
        let answer = |node: &mut Node, start: &[u8], end: &[u8], now| {
            let tid = node.next_query.to_be_bytes();
            node.handle(&[start, b"1:t2:", &tid, end].concat(), from(1), now);
        };
        assert!(node.find_node(from(1), &own, now).is_some());
        answer(&mut node, b"d1:rd2:id20:abcdefghij0123456789e", b"1:y1:re", now);
        assert_eq!(node.size(), 1);

        // Restarted with another identifier: one node, not two
        assert!(node.find_node(from(1), &own, now).is_some());
        answer(&mut node, b"d1:rd2:id20:ABCDEFGHIJ0123456789e", b"1:y1:re", now);
        assert_eq!(node.size(), 1);

        // It only answers errors from now on
        for step in 1..5 {
            let later = now + NODE_STALE + TICK * step;
            node.tick(later);
            answer(&mut node, b"d1:eli202e5:Errore", b"1:y1:ee", later);
        }
        node.tick(now + NODE_STALE + TICK * 5);
        assert_eq!(node.size(), 0);
    }

    #[test]
    fn requests_of_one_address_are_limited() {
        let now = Instant::now();
        let mut node = Node::new(now, false);
        let ip = *from(1).ip();
        assert!((0..REQUESTS_PER_PERIOD).all(|_| node.allow_request(ip, now)));
        assert!(!node.allow_request(ip, now));
        assert!(node.allow_request(*from(2).ip(), now));
        assert!(node.allow_request(ip, now + REQUEST_PERIOD));
    }

    #[test]
    fn identifier_follows_the_address() {
        // Examples of BEP 42
        for (ip, seed, start) in [
            ([124, 31, 75, 21], 1, [0x5f, 0xbf, 0xb8]),
            ([21, 75, 31, 124], 86, [0x5a, 0x3c, 0xe8]),
            ([65, 23, 51, 170], 22, [0xa5, 0xd4, 0x30]),
        ] {
            let mut id = [0; 20];
            id[19] = seed;
            assert_eq!(secure_id(Ipv4Addr::from(ip), id)[..3], start);
        }

        let mut node = Node::new(Instant::now(), false);
        let address = Ipv4Addr::new(124, 31, 75, 21);
        node.vote_address(address, *from(1).ip());
        node.vote_address(address, *from(1).ip());
        node.vote_address(address, *from(2).ip());
        assert_eq!(node.address, None);
        node.vote_address(address, *from(3).ip());
        assert_eq!(node.id, secure_id(address, node.id));
        assert_eq!(node.address, Some(address));
    }

    #[tokio::test]
    async fn nodes_find_each_other_through_a_first_one() -> std::io::Result<()> {
        let mut sockets = Vec::new();
        for _ in 0..12 {
            sockets.push(UdpSocket::bind("127.0.0.1:0").await?);
        }
        let first = sockets[0].local_addr()?;
        let tasks: Vec<_> = sockets
            .into_iter()
            .map(|socket| tokio::spawn(run(socket, vec![first.to_string()], true)))
            .collect();

        let client = UdpSocket::bind("127.0.0.1:0").await?;
        let mut buffer = [0; 2048];
        let mut known = 0;
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let find = request("find_node", b"6:target20:abcdefghij0123456789", b"aa");
            client.send_to(&find, first).await?;
            let answer = tokio::time::timeout(TICK, client.recv(&mut buffer)).await??;
            let body = body(&[(buffer[..answer].to_vec(), from(1))]);
            known = bytes(&body, b"nodes").unwrap_or_default().len() / 26;
            if known == K {
                break;
            }
        }
        for task in tasks {
            task.abort();
        }
        assert_eq!(known, K);
        Ok(())
    }
}
