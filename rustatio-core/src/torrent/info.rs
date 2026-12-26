use crate::protocol::bencode;
use crate::protocol::BencodeError;
use crate::{log_debug, log_error, log_trace};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::fmt::Write;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TorrentError {
    #[error("Bencode error: {0}")]
    BencodeError(#[from] BencodeError),
    #[error("Invalid torrent structure: {0}")]
    InvalidStructure(String),
    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, TorrentError>;

type BencodeDict = std::collections::HashMap<Vec<u8>, serde_bencode::value::Value>;

/// Size field of the info dictionary: a crafted torrent could give a negative value, which used
/// to wrap around to a huge `u64`.
fn get_size(dict: &BencodeDict, key: &str) -> Result<u64> {
    to_size(key, bencode::get_int(dict, key)?)
}

fn to_size(key: &str, value: i64) -> Result<u64> {
    u64::try_from(value)
        .map_err(|_| TorrentError::InvalidStructure(format!("Negative '{key}': {value}")))
}

/// Adds a file length to the total size, refusing a total that does not fit in a `u64`.
fn add_size(total: u64, length: u64) -> Result<u64> {
    total
        .checked_add(length)
        .ok_or_else(|| TorrentError::InvalidStructure("Total size is too large".into()))
}

// =============================================================================
// Input hardening
//
// A .torrent file comes from anywhere (upload, watch folder). Its text fields end up in logs
// (read back by the daemon log watcher), in the UI and in tracker requests, so they are
// cleaned once here: no control characters (no forged log lines), no bidi overrides (no
// spoofed names), bounded lengths, and only well-formed tracker URLs.
// =============================================================================

/// Longest torrent or file name kept (in characters).
pub const MAX_NAME_CHARS: usize = 1024;
/// Longest comment / "created by" kept (in characters).
pub const MAX_TEXT_CHARS: usize = 4096;
/// Longest tracker URL accepted (in bytes).
pub const MAX_TRACKER_URL_LEN: usize = 2048;
/// Most tracker URLs kept from `announce-list` (each one is announced to).
pub const MAX_TRACKERS: usize = 128;
/// Trackers announced to in addition to the first one
const MAX_EXTRA_TRACKERS: usize = 20;

/// Unicode bidirectional controls, used to make a name read differently than it is.
const fn is_bidi_control(ch: char) -> bool {
    matches!(ch, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Text field of a torrent made safe to log and display: tabs and line breaks become spaces,
/// other control and bidi characters are dropped, the result is trimmed and cut to `max_chars`.
pub fn clean_text(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter_map(|ch| match ch {
            '\t' | '\n' | '\r' => Some(' '),
            ch if ch.is_control() || is_bidi_control(ch) => None,
            ch => Some(ch),
        })
        .take(max_chars)
        .collect();
    cleaned.trim().to_string()
}

/// A tracker URL as it may be announced to: `http://`, `https://` or `udp://` with a host,
/// no whitespace or control characters, at most [`MAX_TRACKER_URL_LEN`] bytes.
pub fn sanitize_tracker_url(raw: &str) -> Option<String> {
    let url = raw.trim();
    if url.is_empty() || url.len() > MAX_TRACKER_URL_LEN {
        return None;
    }
    if url.chars().any(|ch| ch.is_whitespace() || ch.is_control() || is_bidi_control(ch)) {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    if !["http", "https", "udp"].iter().any(|allowed| scheme.eq_ignore_ascii_case(allowed)) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    if host.is_empty() || host.starts_with(':') {
        return None;
    }
    Some(url.to_string())
}

fn is_private(info: &BencodeDict) -> bool {
    bencode::get_int(info, "private").is_ok_and(|private| private == 1)
}

fn invalid_tracker(url: &str) -> String {
    format!("Invalid tracker URL (http://, https:// or udp://): {url}")
}

fn bytes_text(value: &serde_bencode::value::Value, max_chars: usize) -> Option<String> {
    match value {
        serde_bencode::value::Value::Bytes(bytes) => {
            Some(clean_text(&String::from_utf8_lossy(bytes), max_chars))
        }
        _ => None,
    }
}

/// Name of the torrent: cleaned, never empty.
fn parse_name(info_dict: &BencodeDict) -> Result<String> {
    let raw = bencode::get_string(info_dict, "name")?;
    let name = clean_text(&raw, MAX_NAME_CHARS);
    Ok(if name.is_empty() { "Unnamed torrent".to_string() } else { name })
}

/// `piece length` must be positive and `pieces` a whole number of SHA-1 hashes.
fn parse_pieces(info_dict: &BencodeDict) -> Result<(u64, usize)> {
    let piece_length = get_size(info_dict, "piece length")?;
    if piece_length == 0 {
        return Err(TorrentError::InvalidStructure("'piece length' must be positive".into()));
    }
    let pieces_len = bencode::get_bytes_len(info_dict, "pieces")?;
    if pieces_len % 20 != 0 {
        return Err(TorrentError::InvalidStructure(
            "'pieces' is not a whole number of 20-byte hashes".into(),
        ));
    }
    Ok((piece_length, pieces_len / 20))
}

fn parse_announce_list(dict: &BencodeDict) -> Option<Vec<Vec<String>>> {
    dict.get(b"announce-list".as_ref())
        .and_then(|v| match v {
            serde_bencode::value::Value::List(list) => Some(list),
            _ => None,
        })
        .map(|list| {
            list.iter()
                .filter_map(|tier| match tier {
                    serde_bencode::value::Value::List(tier) => Some(tier),
                    _ => None,
                })
                .map(|tier| {
                    tier.iter()
                        .filter_map(|url| match url {
                            serde_bencode::value::Value::Bytes(bytes) => {
                                sanitize_tracker_url(&String::from_utf8_lossy(bytes))
                            }
                            _ => None,
                        })
                        .collect::<Vec<String>>()
                })
                .filter(|tier| !tier.is_empty())
                .scan(0usize, |kept, mut tier| {
                    if *kept >= MAX_TRACKERS {
                        return None;
                    }
                    tier.truncate(MAX_TRACKERS - *kept);
                    *kept += tier.len();
                    Some(tier)
                })
                .collect::<Vec<_>>()
        })
        .filter(|tiers| !tiers.is_empty())
}

fn first_announce_url(announce_list: Option<&Vec<Vec<String>>>) -> bencode::Result<String> {
    announce_list
        .and_then(|tiers| {
            tiers.iter().flat_map(|tier| tier.iter()).find(|url| !url.trim().is_empty())
        })
        .cloned()
        .ok_or_else(|| BencodeError::InvalidStructure("Missing or invalid key: announce".into()))
}

fn parse_announce_url(
    dict: &BencodeDict,
    announce_list: Option<&Vec<Vec<String>>>,
) -> bencode::Result<String> {
    let primary =
        bencode::get_string(dict, "announce").ok().and_then(|url| sanitize_tracker_url(&url));
    primary.map_or_else(
        || {
            first_announce_url(announce_list).map_err(|_| {
                BencodeError::InvalidStructure(
                    "No valid tracker URL (http://, https:// or udp://) in 'announce' or 'announce-list'"
                        .into(),
                )
            })
        },
        Ok,
    )
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TorrentInfo {
    /// SHA1 hash of the info dictionary (20 bytes)
    pub info_hash: [u8; 20],

    /// Announce URL (tracker)
    pub announce: String,

    /// Optional announce list for multiple trackers
    #[serde(skip_serializing_if = "Option::is_none")]
    pub announce_list: Option<Vec<Vec<String>>>,

    /// Torrent name
    pub name: String,

    /// Total size in bytes
    pub total_size: u64,

    /// Piece length in bytes
    pub piece_length: u64,

    /// Number of pieces
    pub num_pieces: usize,

    /// Creation date (Unix timestamp)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creation_date: Option<i64>,

    /// Comment
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,

    /// Created by
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,

    /// Is this a single-file or multi-file torrent
    pub is_single_file: bool,

    /// Only its trackers may give its peers (BEP 27). `None` for a torrent saved before this was read
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,

    /// Number of files in the torrent
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub file_count: usize,

    /// File list (for multi-file torrents)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<TorrentFile>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TorrentSummary {
    /// SHA1 hash of the info dictionary (20 bytes)
    pub info_hash: [u8; 20],
    /// Announce URL (tracker)
    pub announce: String,
    /// Optional announce list for multiple trackers
    #[serde(skip_serializing_if = "Option::is_none")]
    pub announce_list: Option<Vec<Vec<String>>>,
    /// Torrent name
    pub name: String,
    /// Total size in bytes
    pub total_size: u64,
    /// Piece length in bytes
    pub piece_length: u64,
    /// Number of pieces
    pub num_pieces: usize,
    /// Creation date (Unix timestamp)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creation_date: Option<i64>,
    /// Comment
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Created by
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
    /// Is this a single-file or multi-file torrent
    pub is_single_file: bool,

    /// Only its trackers may give its peers (BEP 27). `None` for a torrent saved before this was read
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,
    /// Number of files (multi-file torrents)
    #[serde(default)]
    pub file_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentFile {
    pub path: Vec<String>,
    pub length: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero_usize(value: &usize) -> bool {
    *value == 0
}

impl TorrentInfo {
    /// Parse a torrent file from a path
    pub fn from_file<P: AsRef<Path>>(path: P) -> Result<Self> {
        log_debug!("Loading torrent from file: {:?}", path.as_ref());
        let data = std::fs::read(path)?;
        Self::from_bytes(&data)
    }

    /// Parse a torrent from file without allocating file lists
    pub fn from_file_summary<P: AsRef<Path>>(path: P) -> Result<Self> {
        log_debug!("Loading torrent summary from file: {:?}", path.as_ref());
        let data = std::fs::read(path)?;
        Self::from_bytes_summary(&data)
    }

    /// Parse a torrent from raw bytes
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        log_trace!("Parsing torrent data ({} bytes)", data.len());

        let value = bencode::parse(data)?;

        let serde_bencode::value::Value::Dict(dict) = &value else {
            log_error!("Invalid torrent: root is not a dictionary");
            return Err(TorrentError::InvalidStructure("Root is not a dictionary".into()));
        };

        // Extract announce-list (optional)
        let announce_list = parse_announce_list(dict);

        let announce = parse_announce_url(dict, announce_list.as_ref())?;

        // Extract info dictionary
        let info_dict = dict
            .get(b"info".as_ref())
            .and_then(|v| match v {
                serde_bencode::value::Value::Dict(d) => Some(d),
                _ => None,
            })
            .ok_or_else(|| TorrentError::InvalidStructure("Missing info dictionary".into()))?;

        // Calculate info_hash (SHA1 of bencoded info dict)
        let info_hash = calculate_info_hash(data)?;

        let name = parse_name(info_dict)?;
        let (piece_length, num_pieces) = parse_pieces(info_dict)?;

        // Determine if single-file or multi-file
        let (is_single_file, total_size, files, file_count) = if let Ok(length) =
            bencode::get_int(info_dict, "length")
        {
            // Single file torrent
            let length = to_size("length", length)?;
            (true, length, vec![TorrentFile { path: vec![name.clone()], length }], 1)
        } else if let Some(files_list) = info_dict.get(b"files".as_ref()).and_then(|v| match v {
            serde_bencode::value::Value::List(l) => Some(l),
            _ => None,
        }) {
            // Multi-file torrent
            let mut files = Vec::new();
            let mut total = 0u64;
            let mut count = 0usize;

            for file_val in files_list {
                let serde_bencode::value::Value::Dict(file_dict) = file_val else {
                    return Err(TorrentError::InvalidStructure("Invalid file entry".into()));
                };

                let length = get_size(file_dict, "length")?;

                let path = file_dict
                    .get(b"path".as_ref())
                    .and_then(|v| match v {
                        serde_bencode::value::Value::List(l) => Some(l),
                        _ => None,
                    })
                    .ok_or_else(|| TorrentError::InvalidStructure("Invalid file path".into()))?
                    .iter()
                    .filter_map(|p| bytes_text(p, MAX_NAME_CHARS))
                    .collect();

                files.push(TorrentFile { path, length });
                total = add_size(total, length)?;
                count += 1;
            }

            (false, total, files, count)
        } else {
            return Err(TorrentError::InvalidStructure(
                "Neither 'length' nor 'files' found in info dictionary".into(),
            ));
        };

        // Extract optional fields
        let creation_date = dict.get(b"creation date".as_ref()).and_then(|v| match v {
            serde_bencode::value::Value::Int(i) => Some(*i),
            _ => None,
        });
        let comment = dict
            .get(b"comment".as_ref())
            .and_then(|v| bytes_text(v, MAX_TEXT_CHARS))
            .filter(|text| !text.is_empty());
        let created_by = dict
            .get(b"created by".as_ref())
            .and_then(|v| bytes_text(v, MAX_TEXT_CHARS))
            .filter(|text| !text.is_empty());

        log_debug!(
            "Parsed torrent: name='{}', size={} bytes, pieces={}, tracker={}",
            name,
            total_size,
            num_pieces,
            announce
        );
        log_trace!(
            "Info hash: {}",
            info_hash.iter().fold(String::new(), |mut acc, b| {
                let _ = write!(acc, "{b:02x}");
                acc
            })
        );

        Ok(Self {
            info_hash,
            announce,
            announce_list,
            name,
            total_size,
            piece_length,
            num_pieces,
            creation_date,
            comment,
            created_by,
            is_single_file,
            private: Some(is_private(info_dict)),
            file_count,
            files,
        })
    }

    /// Parse torrent data without allocating file lists
    pub fn from_bytes_summary(data: &[u8]) -> Result<Self> {
        let summary = TorrentSummary::from_bytes(data)?;
        Ok(summary.to_info())
    }

    /// Get the primary tracker URL
    pub fn get_tracker_url(&self) -> &str {
        &self.announce
    }

    /// Get all tracker URLs (from announce and announce-list)
    pub fn get_all_tracker_urls(&self) -> Vec<String> {
        let mut urls = vec![self.announce.clone()];

        if let Some(ref list) = self.announce_list {
            for tier in list {
                urls.extend(tier.iter().cloned());
            }
        }

        urls.into_iter().collect::<std::collections::HashSet<_>>().into_iter().collect()
    }

    /// The trackers of the list after the one that is always used, each server once. Empty unless
    /// the torrent is known to be public.
    pub fn extra_trackers(&self) -> Vec<String> {
        if self.private != Some(false) {
            return Vec::new();
        }
        let server = |url: &str| {
            let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
            rest.split(['/', '?', '#']).next().unwrap_or_default().to_ascii_lowercase()
        };
        let mut servers = vec![server(&self.announce)];
        let mut urls = Vec::new();
        for url in self.announce_list.iter().flatten().flatten() {
            let server = server(url);
            if !servers.contains(&server) {
                servers.push(server);
                urls.push(url.clone());
            }
        }
        urls.truncate(MAX_EXTRA_TRACKERS);
        urls
    }

    /// The same torrent announcing to other trackers, one tier each. The first URL is the one
    /// announced to.
    pub fn with_trackers(&self, urls: &[String]) -> std::result::Result<Self, String> {
        let mut kept: Vec<String> = Vec::new();
        for raw in urls.iter().map(|url| url.trim()).filter(|url| !url.is_empty()) {
            let url = sanitize_tracker_url(raw).ok_or_else(|| invalid_tracker(raw))?;
            if !kept.contains(&url) {
                kept.push(url);
            }
        }
        if kept.len() > MAX_TRACKERS {
            return Err(format!("Too many trackers (at most {MAX_TRACKERS})"));
        }
        let announce = kept.first().cloned().ok_or("At least one tracker URL is required")?;
        let announce_list =
            (kept.len() > 1).then(|| kept.into_iter().map(|url| vec![url]).collect());
        Ok(Self { announce, announce_list, ..self.clone() })
    }

    /// The same torrent with `find` replaced in every tracker URL, `None` when no URL contains it
    pub fn with_tracker_replaced(
        &self,
        find: &str,
        replace: &str,
    ) -> std::result::Result<Option<Self>, String> {
        if find.is_empty() {
            return Err("The text to replace is empty".into());
        }
        let rewrite = |url: &String| {
            if !url.contains(find) {
                return Ok(url.clone());
            }
            let changed = url.replace(find, replace);
            sanitize_tracker_url(&changed).ok_or_else(|| invalid_tracker(&changed))
        };
        let announce = rewrite(&self.announce)?;
        let announce_list = self
            .announce_list
            .as_ref()
            .map(|tiers| {
                tiers
                    .iter()
                    .map(|tier| {
                        tier.iter().map(rewrite).collect::<std::result::Result<Vec<_>, _>>()
                    })
                    .collect::<std::result::Result<Vec<_>, String>>()
            })
            .transpose()?;
        let changed = announce != self.announce || announce_list != self.announce_list;
        Ok(changed.then(|| Self { announce, announce_list, ..self.clone() }))
    }

    /// The torrent file `data` with the trackers of this torrent. Everything else is copied byte
    /// for byte, so the info hash stays the same.
    pub fn write_trackers(&self, data: &[u8]) -> std::result::Result<Vec<u8>, String> {
        let encode = |value: &dyn Fn() -> bencode::Result<Vec<u8>>| {
            value().map_err(|e| format!("Failed to encode the trackers: {e}"))
        };
        let announce = encode(&|| bencode::encode(&self.announce))?;
        let list = encode(&|| bencode::encode(&self.announce_list.clone().unwrap_or_default()))?;

        let mut entries = bencode::dict_entries(data).ok_or("Invalid torrent file")?;
        entries.retain(|(key, _)| *key != b"announce" && *key != b"announce-list");
        entries.push((b"announce", &announce));
        if self.announce_list.is_some() {
            entries.push((b"announce-list", &list));
        }
        entries.sort_by_key(|(key, _)| *key);

        let mut out = Vec::with_capacity(data.len() + announce.len() + list.len());
        out.push(b'd');
        for (key, value) in entries {
            out.extend_from_slice(format!("{}:", key.len()).as_bytes());
            out.extend_from_slice(key);
            out.extend_from_slice(value);
        }
        out.push(b'e');

        let written = TorrentSummary::from_bytes(&out).map_err(|e| e.to_string())?;
        if written.info_hash != self.info_hash {
            return Err("This file is another torrent".into());
        }
        Ok(out)
    }

    /// Format `info_hash` as hex string (for debugging)
    pub fn info_hash_hex(&self) -> String {
        self.info_hash.iter().fold(String::new(), |mut acc, b| {
            let _ = write!(acc, "{b:02x}");
            acc
        })
    }

    /// Build a lightweight summary (excludes file list)
    pub fn summary(&self) -> TorrentSummary {
        let file_count = if self.file_count > 0 { self.file_count } else { self.files.len() };
        TorrentSummary {
            info_hash: self.info_hash,
            announce: self.announce.clone(),
            announce_list: self.announce_list.clone(),
            name: self.name.clone(),
            total_size: self.total_size,
            piece_length: self.piece_length,
            num_pieces: self.num_pieces,
            creation_date: self.creation_date,
            comment: self.comment.clone(),
            created_by: self.created_by.clone(),
            is_single_file: self.is_single_file,
            private: self.private,
            file_count,
        }
    }

    #[must_use]
    /// Drop file list data to reduce memory usage
    pub fn without_files(mut self) -> Self {
        self.files.clear();
        self.files.shrink_to_fit();
        self
    }
}

impl TorrentSummary {
    /// Parse a torrent summary from raw bytes (skips file list allocation)
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        log_trace!("Parsing torrent summary ({} bytes)", data.len());

        let value = bencode::parse(data)?;

        let dict = Self::root_dict(&value)?;
        let announce_list = parse_announce_list(dict);
        let announce = parse_announce_url(dict, announce_list.as_ref())?;
        let info_dict = Self::info_dict(dict)?;
        let info_hash = calculate_info_hash(data)?;
        let (name, piece_length, num_pieces) = Self::basic_info(info_dict)?;
        let (is_single_file, total_size, file_count) = Self::files_summary(info_dict)?;
        let (creation_date, comment, created_by) = Self::optional_fields(dict);

        Ok(Self {
            info_hash,
            announce,
            announce_list,
            name,
            total_size,
            piece_length,
            num_pieces,
            creation_date,
            comment,
            created_by,
            is_single_file,
            private: Some(is_private(info_dict)),
            file_count,
        })
    }

    fn root_dict(value: &serde_bencode::value::Value) -> Result<&BencodeDict> {
        let serde_bencode::value::Value::Dict(dict) = value else {
            log_error!("Invalid torrent: root is not a dictionary");
            return Err(TorrentError::InvalidStructure("Root is not a dictionary".into()));
        };
        Ok(dict)
    }

    fn info_dict(dict: &BencodeDict) -> Result<&BencodeDict> {
        dict.get(b"info".as_ref())
            .and_then(|v| match v {
                serde_bencode::value::Value::Dict(d) => Some(d),
                _ => None,
            })
            .ok_or_else(|| TorrentError::InvalidStructure("Missing info dictionary".into()))
    }

    fn basic_info(info_dict: &BencodeDict) -> Result<(String, u64, usize)> {
        let name = parse_name(info_dict)?;
        let (piece_length, num_pieces) = parse_pieces(info_dict)?;
        Ok((name, piece_length, num_pieces))
    }

    fn files_summary(info_dict: &BencodeDict) -> Result<(bool, u64, usize)> {
        if let Ok(length) = bencode::get_int(info_dict, "length") {
            return Ok((true, to_size("length", length)?, 1));
        }

        let Some(files_list) = info_dict.get(b"files".as_ref()).and_then(|v| match v {
            serde_bencode::value::Value::List(l) => Some(l),
            _ => None,
        }) else {
            return Err(TorrentError::InvalidStructure(
                "Neither 'length' nor 'files' found in info dictionary".into(),
            ));
        };

        let mut total = 0u64;
        let mut count = 0usize;

        for file_val in files_list {
            let serde_bencode::value::Value::Dict(file_dict) = file_val else {
                return Err(TorrentError::InvalidStructure("Invalid file entry".into()));
            };

            let length = get_size(file_dict, "length")?;
            total = add_size(total, length)?;
            count += 1;
        }

        Ok((false, total, count))
    }

    fn optional_fields(dict: &BencodeDict) -> (Option<i64>, Option<String>, Option<String>) {
        let creation_date = dict.get(b"creation date".as_ref()).and_then(|v| match v {
            serde_bencode::value::Value::Int(i) => Some(*i),
            _ => None,
        });
        let comment = dict
            .get(b"comment".as_ref())
            .and_then(|v| bytes_text(v, MAX_TEXT_CHARS))
            .filter(|text| !text.is_empty());
        let created_by = dict
            .get(b"created by".as_ref())
            .and_then(|v| bytes_text(v, MAX_TEXT_CHARS))
            .filter(|text| !text.is_empty());

        (creation_date, comment, created_by)
    }

    /// The same summary with the trackers of `torrent`
    #[must_use]
    pub fn with_trackers_of(&self, torrent: &TorrentInfo) -> Self {
        Self {
            announce: torrent.announce.clone(),
            announce_list: torrent.announce_list.clone(),
            ..self.clone()
        }
    }

    /// Convert summary to a minimal `TorrentInfo` (empty file list)
    pub fn to_info(&self) -> TorrentInfo {
        TorrentInfo {
            info_hash: self.info_hash,
            announce: self.announce.clone(),
            announce_list: self.announce_list.clone(),
            name: self.name.clone(),
            total_size: self.total_size,
            piece_length: self.piece_length,
            num_pieces: self.num_pieces,
            creation_date: self.creation_date,
            comment: self.comment.clone(),
            created_by: self.created_by.clone(),
            is_single_file: self.is_single_file,
            private: self.private,
            file_count: self.file_count,
            files: Vec::new(),
        }
    }
}

/// Calculate the SHA1 `info_hash` from torrent bytes
fn calculate_info_hash(torrent_data: &[u8]) -> Result<[u8; 20]> {
    // SHA1 of the info dictionary bytes exactly as written (no re-encoding).
    let info_bytes = bencode::dict_value_bytes(torrent_data, b"info")
        .ok_or_else(|| TorrentError::InvalidStructure("Could not find info dictionary".into()))?;

    let mut hasher = Sha1::new();
    hasher.update(info_bytes);
    let result = hasher.finalize();

    let mut hash = [0u8; 20];
    hash.copy_from_slice(&result);
    Ok(hash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_bencode::value::Value;
    use std::collections::HashMap;
    use std::path::PathBuf;

    fn info_hash(data: &[u8]) -> Result<[u8; 20]> {
        calculate_info_hash(data)
    }

    fn dict(entries: Vec<(Vec<u8>, Value)>) -> Value {
        let mut map = HashMap::new();
        for (key, value) in entries {
            map.insert(key, value);
        }
        Value::Dict(map)
    }

    fn bytes(value: &str) -> Value {
        Value::Bytes(value.as_bytes().to_vec())
    }

    fn int(value: i64) -> Value {
        Value::Int(value)
    }

    fn list(values: Vec<Value>) -> Value {
        Value::List(values)
    }

    fn pieces(count: usize) -> Value {
        let data = vec![0u8; count * 20];
        Value::Bytes(data)
    }

    fn sample_single_file() -> Value {
        dict(vec![
            (b"announce".to_vec(), bytes("http://tracker.test/announce")),
            (
                b"info".to_vec(),
                dict(vec![
                    (b"name".to_vec(), bytes("file.txt")),
                    (b"piece length".to_vec(), int(16384)),
                    (b"pieces".to_vec(), pieces(2)),
                    (b"length".to_vec(), int(123)),
                ]),
            ),
        ])
    }

    fn sample_with_announce_list(announce: Option<&str>, tiers: Vec<Vec<&str>>) -> Value {
        let mut entries = vec![
            (
                b"announce-list".to_vec(),
                list(
                    tiers
                        .into_iter()
                        .map(|tier| list(tier.into_iter().map(bytes).collect()))
                        .collect(),
                ),
            ),
            (
                b"info".to_vec(),
                dict(vec![
                    (b"name".to_vec(), bytes("file.txt")),
                    (b"piece length".to_vec(), int(16384)),
                    (b"pieces".to_vec(), pieces(1)),
                    (b"length".to_vec(), int(123)),
                ]),
            ),
        ];
        if let Some(url) = announce {
            entries.push((b"announce".to_vec(), bytes(url)));
        }
        dict(entries)
    }

    fn sample_multi_file() -> Value {
        let file_a = dict(vec![
            (b"length".to_vec(), int(100)),
            (b"path".to_vec(), list(vec![bytes("dir"), bytes("a.bin")])),
        ]);
        let file_b = dict(vec![
            (b"length".to_vec(), int(50)),
            (b"path".to_vec(), list(vec![bytes("dir"), bytes("b.bin")])),
        ]);

        dict(vec![
            (b"announce".to_vec(), bytes("http://tracker.test/announce")),
            (
                b"announce-list".to_vec(),
                list(vec![list(vec![bytes("http://tracker.test/announce")])]),
            ),
            (
                b"info".to_vec(),
                dict(vec![
                    (b"name".to_vec(), bytes("folder")),
                    (b"piece length".to_vec(), int(16384)),
                    (b"pieces".to_vec(), pieces(1)),
                    (b"files".to_vec(), list(vec![file_a, file_b])),
                ]),
            ),
        ])
    }

    fn encode(value: &Value) -> Result<Vec<u8>> {
        bencode::encode(value).map_err(TorrentError::from)
    }

    fn temp_path(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(name);
        path
    }

    #[test]
    fn test_info_hash_hex() {
        let info = TorrentInfo {
            info_hash: [
                0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc,
                0xde, 0xf0, 0x12, 0x34, 0x56, 0x78,
            ],
            announce: "http://tracker.example.com/announce".to_string(),
            announce_list: None,
            name: "test".to_string(),
            total_size: 1024,
            piece_length: 256,
            num_pieces: 4,
            creation_date: None,
            comment: None,
            created_by: None,
            is_single_file: true,
            private: None,
            file_count: 1,
            files: vec![],
        };

        assert_eq!(info.info_hash_hex(), "123456789abcdef0123456789abcdef012345678");
    }

    #[test]
    fn test_from_bytes_single_file() -> Result<()> {
        let data = encode(&sample_single_file())?;
        let torrent = TorrentInfo::from_bytes(&data)?;

        assert_eq!(torrent.announce, "http://tracker.test/announce");
        assert_eq!(torrent.name, "file.txt");
        assert_eq!(torrent.total_size, 123);
        assert_eq!(torrent.piece_length, 16384);
        assert_eq!(torrent.num_pieces, 2);
        assert!(torrent.is_single_file);
        assert_eq!(torrent.file_count, 1);
        assert_eq!(torrent.files.len(), 1);
        Ok(())
    }

    #[test]
    fn test_from_bytes_multi_file() -> Result<()> {
        let data = encode(&sample_multi_file())?;
        let torrent = TorrentInfo::from_bytes(&data)?;

        assert_eq!(torrent.total_size, 150);
        assert_eq!(torrent.file_count, 2);
        assert!(!torrent.is_single_file);
        assert_eq!(torrent.files.len(), 2);
        assert_eq!(torrent.files[0].path, vec!["dir".to_string(), "a.bin".to_string()]);
        Ok(())
    }

    #[test]
    fn test_from_bytes_missing_info() -> Result<()> {
        let data =
            encode(&dict(vec![(b"announce".to_vec(), bytes("http://tracker.test/announce"))]))?;
        let res = TorrentInfo::from_bytes(&data);

        assert!(matches!(res, Err(TorrentError::InvalidStructure(_))));
        Ok(())
    }

    #[test]
    fn test_from_bytes_missing_announce() -> Result<()> {
        let data = encode(&dict(vec![(
            b"info".to_vec(),
            dict(vec![
                (b"name".to_vec(), bytes("file.txt")),
                (b"piece length".to_vec(), int(1)),
                (b"pieces".to_vec(), pieces(1)),
                (b"length".to_vec(), int(1)),
            ]),
        )]))?;
        let res = TorrentInfo::from_bytes(&data);

        assert!(matches!(res, Err(TorrentError::BencodeError(_))));
        Ok(())
    }

    #[test]
    fn test_from_bytes_uses_first_announce_list_url() -> Result<()> {
        let tracker = "http://tracker.first/announce?passkey=fixture";

        for announce in [None, Some(""), Some(" \t\r\n")] {
            let data = encode(&sample_with_announce_list(
                announce,
                vec![vec![tracker], vec!["http://tracker.second/announce"]],
            ))?;
            let torrent = TorrentInfo::from_bytes(&data)?;
            let summary = TorrentSummary::from_bytes(&data)?;

            assert_eq!(torrent.announce, tracker);
            assert_eq!(summary.announce, tracker);
        }
        Ok(())
    }

    #[test]
    fn test_from_bytes_announce_list_skips_blank_urls_and_empty_tiers() -> Result<()> {
        for announce in [None, Some("")] {
            let data = encode(&sample_with_announce_list(
                announce,
                vec![vec![], vec!["", " \t"], vec!["http://tracker.test/announce"]],
            ))?;

            assert_eq!(TorrentInfo::from_bytes(&data)?.announce, "http://tracker.test/announce");
            assert_eq!(TorrentSummary::from_bytes(&data)?.announce, "http://tracker.test/announce");
        }
        Ok(())
    }

    #[test]
    fn test_from_bytes_preserves_nonblank_primary_announce() -> Result<()> {
        let tracker = "https://tracker.primary/announce?passkey=fixture";
        let data = encode(&sample_with_announce_list(
            Some(tracker),
            vec![vec!["http://tracker.fallback/announce"]],
        ))?;

        assert_eq!(TorrentInfo::from_bytes(&data)?.announce, tracker);
        assert_eq!(TorrentSummary::from_bytes(&data)?.announce, tracker);
        Ok(())
    }

    #[test]
    fn test_from_bytes_rejects_blank_announce_without_usable_fallback() -> Result<()> {
        for tiers in [vec![], vec![vec!["", " \t"]]] {
            let data = encode(&sample_with_announce_list(Some(""), tiers))?;

            assert!(matches!(TorrentInfo::from_bytes(&data), Err(TorrentError::BencodeError(_))));
            assert!(matches!(
                TorrentSummary::from_bytes(&data),
                Err(TorrentError::BencodeError(_))
            ));
        }
        Ok(())
    }

    #[test]
    fn test_from_bytes_missing_length_and_files() -> Result<()> {
        let data = encode(&dict(vec![
            (b"announce".to_vec(), bytes("http://tracker.test/announce")),
            (
                b"info".to_vec(),
                dict(vec![
                    (b"name".to_vec(), bytes("file")),
                    (b"piece length".to_vec(), int(1)),
                    (b"pieces".to_vec(), pieces(1)),
                ]),
            ),
        ]))?;
        let res = TorrentInfo::from_bytes(&data);

        assert!(matches!(res, Err(TorrentError::InvalidStructure(_))));
        Ok(())
    }

    fn torrent_with(announce: &str, name: &str, piece_length: i64, pieces_len: usize) -> Value {
        dict(vec![
            (b"announce".to_vec(), bytes(announce)),
            (b"comment".to_vec(), bytes("line1\nline2\r\u{202E}evil\u{0007}")),
            (
                b"info".to_vec(),
                dict(vec![
                    (b"name".to_vec(), bytes(name)),
                    (b"piece length".to_vec(), int(piece_length)),
                    (b"pieces".to_vec(), Value::Bytes(vec![0u8; pieces_len])),
                    (b"length".to_vec(), int(10)),
                ]),
            ),
        ])
    }

    #[test]
    fn test_text_fields_are_cleaned() -> Result<()> {
        let name = "Show\n2024-01-01 ERROR [other] forged line\u{202E}gpj.exe";
        let data = encode(&torrent_with("http://tracker.test/a", name, 16384, 20))?;
        for (got_name, comment) in [
            {
                let t = TorrentInfo::from_bytes(&data)?;
                (t.name, t.comment)
            },
            {
                let t = TorrentSummary::from_bytes(&data)?;
                (t.name, t.comment)
            },
        ] {
            assert!(!got_name.contains('\n'));
            assert!(!got_name.contains('\u{202E}'));
            assert_eq!(got_name, "Show 2024-01-01 ERROR [other] forged linegpj.exe");
            assert_eq!(comment.as_deref(), Some("line1 line2 evil"));
        }

        let long = "a".repeat(MAX_NAME_CHARS + 50);
        let data = encode(&torrent_with("http://tracker.test/a", &long, 16384, 20))?;
        assert_eq!(TorrentSummary::from_bytes(&data)?.name.chars().count(), MAX_NAME_CHARS);

        let data = encode(&torrent_with("http://tracker.test/a", "\n\t ", 16384, 20))?;
        assert_eq!(TorrentSummary::from_bytes(&data)?.name, "Unnamed torrent");
        Ok(())
    }

    #[test]
    fn test_tracker_urls_are_validated() -> Result<()> {
        assert!(sanitize_tracker_url("http://t.test/announce?passkey=1").is_some());
        assert!(sanitize_tracker_url(" https://t.test/a ").is_some());
        assert!(sanitize_tracker_url("udp://t.test:80").is_some());
        assert!(sanitize_tracker_url("file:///etc/passwd").is_none());
        assert!(sanitize_tracker_url("javascript:alert(1)").is_none());
        assert!(sanitize_tracker_url("gopher://t.test").is_none());
        assert!(sanitize_tracker_url("http://t.test/a\r\nX-Injected: 1").is_none());
        assert!(sanitize_tracker_url("http:///nohost").is_none());
        assert!(sanitize_tracker_url("http://u@:80/").is_none());
        let long = format!("http://t.test/{}", "a".repeat(MAX_TRACKER_URL_LEN));
        assert!(sanitize_tracker_url(&long).is_none());

        // Invalid primary announce falls back to a valid announce-list entry
        let data = encode(&sample_with_announce_list(
            Some("file:///etc/passwd"),
            vec![vec!["javascript:x", "http://ok.test/announce"]],
        ))?;
        let torrent = TorrentSummary::from_bytes(&data)?;
        assert_eq!(torrent.announce, "http://ok.test/announce");
        assert_eq!(torrent.announce_list, Some(vec![vec!["http://ok.test/announce".to_string()]]));

        // Nothing usable: refused
        let data = encode(&sample_with_announce_list(Some("ftp://x"), vec![vec!["nope"]]))?;
        assert!(TorrentSummary::from_bytes(&data).is_err());
        Ok(())
    }

    #[test]
    fn test_tracker_count_is_capped() -> Result<()> {
        let urls: Vec<String> =
            (0..MAX_TRACKERS + 40).map(|i| format!("http://t{i}.test/a")).collect();
        let tiers = vec![urls.iter().map(String::as_str).collect::<Vec<_>>(); 2];
        let data = encode(&sample_with_announce_list(None, tiers))?;
        let torrent = TorrentSummary::from_bytes(&data)?;
        let total: usize = torrent.announce_list.iter().flatten().map(Vec::len).sum();
        assert_eq!(total, MAX_TRACKERS);
        Ok(())
    }

    #[test]
    fn test_piece_fields_are_checked() -> Result<()> {
        let zero = encode(&torrent_with("http://t.test/a", "n", 0, 20))?;
        assert!(TorrentInfo::from_bytes(&zero).is_err());
        assert!(TorrentSummary::from_bytes(&zero).is_err());
        let partial = encode(&torrent_with("http://t.test/a", "n", 16384, 30))?;
        assert!(TorrentInfo::from_bytes(&partial).is_err());
        assert!(TorrentSummary::from_bytes(&partial).is_err());
        Ok(())
    }

    #[test]
    fn test_from_bytes_rejects_negative_sizes() -> Result<()> {
        let single = |piece_length: i64, length: i64| {
            encode(&dict(vec![
                (b"announce".to_vec(), bytes("http://tracker.test/announce")),
                (
                    b"info".to_vec(),
                    dict(vec![
                        (b"name".to_vec(), bytes("file")),
                        (b"piece length".to_vec(), int(piece_length)),
                        (b"pieces".to_vec(), pieces(1)),
                        (b"length".to_vec(), int(length)),
                    ]),
                ),
            ]))
        };

        for data in [single(16384, -1)?, single(-16384, 10)?] {
            assert!(matches!(
                TorrentInfo::from_bytes(&data),
                Err(TorrentError::InvalidStructure(_))
            ));
            assert!(matches!(
                TorrentSummary::from_bytes(&data),
                Err(TorrentError::InvalidStructure(_))
            ));
        }
        Ok(())
    }

    #[test]
    fn test_from_bytes_rejects_total_size_overflow() -> Result<()> {
        let file = |length: i64| {
            dict(vec![
                (b"length".to_vec(), int(length)),
                (b"path".to_vec(), list(vec![bytes("a")])),
            ])
        };
        let data = encode(&dict(vec![
            (b"announce".to_vec(), bytes("http://tracker.test/announce")),
            (
                b"info".to_vec(),
                dict(vec![
                    (b"name".to_vec(), bytes("folder")),
                    (b"piece length".to_vec(), int(16384)),
                    (b"pieces".to_vec(), pieces(1)),
                    (b"files".to_vec(), list(vec![file(i64::MAX), file(i64::MAX), file(i64::MAX)])),
                ]),
            ),
        ]))?;

        assert!(matches!(TorrentInfo::from_bytes(&data), Err(TorrentError::InvalidStructure(_))));
        assert!(matches!(
            TorrentSummary::from_bytes(&data),
            Err(TorrentError::InvalidStructure(_))
        ));
        Ok(())
    }

    #[test]
    fn test_from_bytes_invalid_file_entry() -> Result<()> {
        let data = encode(&dict(vec![
            (b"announce".to_vec(), bytes("http://tracker.test/announce")),
            (
                b"info".to_vec(),
                dict(vec![
                    (b"name".to_vec(), bytes("folder")),
                    (b"piece length".to_vec(), int(1)),
                    (b"pieces".to_vec(), pieces(1)),
                    (b"files".to_vec(), list(vec![bytes("bad")])),
                ]),
            ),
        ]))?;
        let res = TorrentInfo::from_bytes(&data);

        assert!(matches!(res, Err(TorrentError::InvalidStructure(_))));
        Ok(())
    }

    #[test]
    fn test_from_bytes_invalid_file_path() -> Result<()> {
        let bad_file = dict(vec![(b"length".to_vec(), int(1))]);
        let data = encode(&dict(vec![
            (b"announce".to_vec(), bytes("http://tracker.test/announce")),
            (
                b"info".to_vec(),
                dict(vec![
                    (b"name".to_vec(), bytes("folder")),
                    (b"piece length".to_vec(), int(1)),
                    (b"pieces".to_vec(), pieces(1)),
                    (b"files".to_vec(), list(vec![bad_file])),
                ]),
            ),
        ]))?;
        let res = TorrentInfo::from_bytes(&data);

        assert!(matches!(res, Err(TorrentError::InvalidStructure(_))));
        Ok(())
    }

    #[test]
    fn test_from_bytes_root_not_dict() -> Result<()> {
        let data = bencode::encode(&int(5))?;
        let res = TorrentInfo::from_bytes(&data);

        assert!(matches!(res, Err(TorrentError::InvalidStructure(_))));
        Ok(())
    }

    #[test]
    fn test_from_file_and_summary() -> Result<()> {
        let data = encode(&sample_single_file())?;
        let path = temp_path("rustatio_test.torrent");
        std::fs::write(&path, &data)?;

        let torrent = TorrentInfo::from_file(&path)?;
        let summary = TorrentInfo::from_file_summary(&path)?;

        assert_eq!(torrent.announce, summary.announce);
        std::fs::remove_file(&path)?;
        Ok(())
    }

    #[test]
    fn test_from_bytes_summary() -> Result<()> {
        let data = encode(&sample_multi_file())?;
        let summary = TorrentInfo::from_bytes_summary(&data)?;

        assert!(summary.files.is_empty());
        assert_eq!(summary.file_count, 2);
        Ok(())
    }

    #[test]
    fn test_get_tracker_url() -> Result<()> {
        let data = encode(&sample_single_file())?;
        let torrent = TorrentInfo::from_bytes(&data)?;

        assert_eq!(torrent.get_tracker_url(), "http://tracker.test/announce");
        Ok(())
    }

    #[test]
    fn test_get_all_tracker_urls() -> Result<()> {
        let data = encode(&sample_multi_file())?;
        let torrent = TorrentInfo::from_bytes(&data)?;
        let urls = torrent.get_all_tracker_urls();

        assert!(urls.contains(&"http://tracker.test/announce".to_string()));
        Ok(())
    }

    #[test]
    fn test_summary_uses_files_len() -> Result<()> {
        let data = encode(&sample_multi_file())?;
        let torrent = TorrentInfo::from_bytes(&data)?;
        let mut with_files = torrent;
        with_files.file_count = 0;
        let summary = with_files.summary();

        assert_eq!(summary.file_count, 2);
        Ok(())
    }

    #[test]
    fn test_without_files() -> Result<()> {
        let data = encode(&sample_multi_file())?;
        let torrent = TorrentInfo::from_bytes(&data)?;
        let trimmed = torrent.without_files();

        assert!(trimmed.files.is_empty());
        assert_eq!(trimmed.file_count, 2);
        Ok(())
    }

    #[test]
    fn test_summary_from_bytes_single_file() -> Result<()> {
        let data = encode(&sample_single_file())?;
        let summary = TorrentSummary::from_bytes(&data)?;

        assert_eq!(summary.total_size, 123);
        assert_eq!(summary.file_count, 1);
        assert!(summary.is_single_file);
        Ok(())
    }

    #[test]
    fn test_summary_from_bytes_multi_file() -> Result<()> {
        let data = encode(&sample_multi_file())?;
        let summary = TorrentSummary::from_bytes(&data)?;

        assert_eq!(summary.total_size, 150);
        assert_eq!(summary.file_count, 2);
        assert!(!summary.is_single_file);
        Ok(())
    }

    #[test]
    fn test_summary_to_info() -> Result<()> {
        let data = encode(&sample_single_file())?;
        let summary = TorrentSummary::from_bytes(&data)?;
        let info = summary.to_info();

        assert!(info.files.is_empty());
        assert_eq!(info.file_count, 1);
        Ok(())
    }

    #[test]
    fn test_info_hash_from_bytes() -> Result<()> {
        let data = encode(&sample_single_file())?;
        let parsed = info_hash(&data)?;

        let info_dict = dict(vec![
            (b"name".to_vec(), bytes("file.txt")),
            (b"piece length".to_vec(), int(16384)),
            (b"pieces".to_vec(), pieces(2)),
            (b"length".to_vec(), int(123)),
        ]);
        let info_bytes = bencode::encode(&info_dict)?;

        let mut hasher = Sha1::new();
        hasher.update(&info_bytes);
        let result = hasher.finalize();

        let mut expected = [0u8; 20];
        expected.copy_from_slice(&result);
        assert_eq!(parsed, expected);
        Ok(())
    }

    #[test]
    fn test_info_hash_uses_original_bytes() -> Result<()> {
        // "4:info" appears in a value before the real key; info keys are unsorted.
        let info = b"d6:lengthi3e4:name1:a12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaae";
        let unsorted =
            b"d4:name1:a6:lengthi3e12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaae";
        let mut data = b"d8:announce10:http://t/a7:comment4:info4:info".to_vec();
        data.extend_from_slice(unsorted);
        data.push(b'e');

        let mut hasher = Sha1::new();
        hasher.update(unsorted);
        let mut expected = [0u8; 20];
        expected.copy_from_slice(&hasher.finalize());

        assert_eq!(info_hash(&data)?, expected);
        assert_eq!(TorrentInfo::from_bytes(&data)?.info_hash, expected);
        assert_ne!(info_hash(&data)?, {
            let mut sorted = Sha1::new();
            sorted.update(info);
            let mut out = [0u8; 20];
            out.copy_from_slice(&sorted.finalize());
            out
        });
        Ok(())
    }

    #[test]
    fn test_info_hash_missing_info_marker() -> Result<()> {
        let data = bencode::encode(&dict(vec![(b"foo".to_vec(), bytes("bar"))]))?;
        let res = info_hash(&data);

        assert!(matches!(res, Err(TorrentError::InvalidStructure(_))));
        Ok(())
    }

    #[test]
    fn trackers_can_be_edited_and_replaced() {
        let torrent =
            TorrentInfo { announce: "https://a.test/old/announce".into(), ..Default::default() };
        let urls = vec![" udp://b.test:80 ".to_string(), String::new(), torrent.announce.clone()];
        let edited = torrent.with_trackers(&urls).unwrap_or_default();
        assert_eq!(edited.announce, "udp://b.test:80");
        assert_eq!(edited.announce_list.as_ref().map(Vec::len), Some(2));
        assert!(torrent.with_trackers(&[]).is_err());
        assert!(torrent.with_trackers(&["ftp://x".to_string()]).is_err());

        let replaced = edited.with_tracker_replaced("old", "new").ok().flatten();
        let tiers = replaced.and_then(|t| t.announce_list).unwrap_or_default();
        assert_eq!(tiers[1], vec!["https://a.test/new/announce".to_string()]);
        assert!(matches!(edited.with_tracker_replaced("missing", "x"), Ok(None)));
        assert!(edited.with_tracker_replaced("udp://", "").is_err());
    }

    #[test]
    fn write_trackers_only_changes_the_trackers() {
        let data = b"d8:announce8:http://a7:comment2:hi4:infod6:lengthi5e4:name1:x\
12:piece lengthi5e6:pieces20:aaaaaaaaaaaaaaaaaaaa7:privatei1ee7:unknowni1ee";
        let torrent = TorrentInfo::from_bytes(data).unwrap_or_default();
        let urls = ["http://b/1".to_string(), "http://c/2".to_string()];
        let edited = torrent.with_trackers(&urls).unwrap_or_default();

        let out = edited.write_trackers(data).unwrap_or_default();
        let read = TorrentInfo::from_bytes(&out).unwrap_or_default();
        assert_eq!(read.info_hash, torrent.info_hash);
        assert_eq!((read.announce, read.announce_list), (edited.announce, edited.announce_list));

        // Back to the first trackers: the very same file
        assert_eq!(torrent.write_trackers(&out).ok().as_deref(), Some(&data[..]));
        let other = TorrentInfo { info_hash: [1; 20], ..torrent };
        assert!(other.write_trackers(data).is_err());
        assert!(other.write_trackers(b"nope").is_err());
    }

    #[test]
    fn extra_trackers_are_those_of_public_torrents() {
        let mut torrent = TorrentInfo {
            announce: "http://a.test/announce".into(),
            announce_list: Some(vec![
                vec!["http://a.test/announce".into(), "udp://b.test:80/announce".into()],
                vec!["http://B.test:80/announce".into(), "https://c.test/announce".into()],
            ]),
            ..Default::default()
        };
        assert_eq!(torrent.extra_trackers(), Vec::<String>::new(), "unknown");
        torrent.private = Some(true);
        assert_eq!(torrent.extra_trackers(), Vec::<String>::new());
        torrent.private = Some(false);
        assert_eq!(
            torrent.extra_trackers(),
            ["udp://b.test:80/announce", "https://c.test/announce"]
        );

        let data = |private: &str| {
            format!(
                "d8:announce8:http://a4:infod6:lengthi5e4:name1:x12:piece lengthi5e\
6:pieces20:aaaaaaaaaaaaaaaaaaaa{private}ee"
            )
        };
        let read = |private: &str| {
            let data = data(private);
            let info = TorrentInfo::from_bytes(data.as_bytes()).ok().and_then(|t| t.private);
            let summary = TorrentSummary::from_bytes(data.as_bytes()).ok().and_then(|t| t.private);
            assert_eq!(info, summary);
            info
        };
        assert_eq!(read("7:privatei1e"), Some(true));
        assert_eq!(read(""), Some(false));
    }
}
