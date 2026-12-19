//! Settings of the daemon: the same variables as the Docker image (`WATCHER_MAX_STRIKE`, ...),
//! read from the environment at startup and editable from the Daemon view until the next start.
//!
//! The ports, the address of the app and the token of the former standalone daemon are gone:
//! the daemon runs inside the app and talks to it directly.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde_json::{json, Value};

/// Files of the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonPaths {
    pub rules: PathBuf,
    pub defaults: PathBuf,
    pub log: PathBuf,
    pub check_logs: PathBuf,
    pub archive: PathBuf,
}

impl DaemonPaths {
    /// Docker layout: everything in the data directory, the app state file holds the defaults.
    pub fn in_data_dir(dir: &Path) -> Self {
        Self {
            rules: dir.join("rules.txt"),
            defaults: dir.join("state.json"),
            log: dir.join("rustatio_daemon.log"),
            check_logs: dir.join("check_logs.json"),
            archive: dir.join("archived"),
        }
    }
}

/// Keys that cannot be changed from the Daemon view.
pub const READONLY_KEYS: [&str; 5] =
    ["ARCHIVE_FOLDER", "RULES_FILE", "DEFAULTS_FILE", "LOGFILE", "CHECK_LOGS_FILE"];

/// Values accepted by `RUST_DAEMON_LOG`.
const LOG_LEVELS: [&str; 6] = ["", "TRACE", "DEBUG", "INFO", "WARN", "ERROR"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bool,
    Int,
    Text,
}

/// Typed copy of the settings, taken once per work cycle.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub refresh_interval: u64,
    pub archive_folder: String,
    pub rules_file: PathBuf,
    pub defaults_file: PathBuf,
    pub dry_run: bool,
    pub logfile: String,
    pub check_logs_file: PathBuf,
    pub logs_watcher: bool,
    pub rust_daemon_log: String,
    pub watcher_max_strike: u64,
    pub watcher_strike_time: f64,
    pub watcher_pause_time: f64,
    pub watcher_announce_timeout: f64,
    pub tor_keep_last: bool,
}

pub struct ConfigManager {
    initial: BTreeMap<String, Value>,
    state: RwLock<BTreeMap<String, Value>>,
}

const fn kind_of(value: &Value) -> Kind {
    match value {
        Value::Bool(_) => Kind::Bool,
        Value::Number(_) => Kind::Int,
        _ => Kind::Text,
    }
}

/// Text of a JSON value as the user typed it (a number sent as a JSON number or as a string).
fn as_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Converts what was received to the type of the setting (same rules as before).
fn parse_value(raw: &Value, sample: &Value) -> Result<Value, String> {
    let text = as_text(raw);
    let lower = text.trim().to_ascii_lowercase();
    match kind_of(sample) {
        Kind::Bool => Ok(Value::Bool(matches!(lower.as_str(), "true" | "1" | "yes"))),
        Kind::Int => match lower.as_str() {
            "true" | "yes" => Ok(json!(1)),
            "false" | "no" => Ok(json!(0)),
            other => other.parse::<i64>().map(|number| json!(number)).map_err(|e| e.to_string()),
        },
        Kind::Text => Ok(Value::String(text)),
    }
}

fn defaults(paths: &DaemonPaths) -> BTreeMap<String, Value> {
    let text = |path: &Path| Value::String(path.to_string_lossy().into_owned());
    BTreeMap::from([
        // 0: use the scrape interval of Rustatio (never below 10 s, to avoid hammering the app)
        ("REFRESH_INTERVAL".to_string(), json!(0)),
        ("ARCHIVE_FOLDER".to_string(), text(&paths.archive)),
        ("RULES_FILE".to_string(), text(&paths.rules)),
        ("DEFAULTS_FILE".to_string(), text(&paths.defaults)),
        ("DRY_RUN".to_string(), json!(false)),
        ("LOGFILE".to_string(), text(&paths.log)),
        ("CHECK_LOGS_FILE".to_string(), text(&paths.check_logs)),
        // Watch the logs of Rustatio for tracker errors and pause the torrent (INFO level needed)
        ("LOGS_WATCHER".to_string(), json!(1)),
        // Other log level for the daemon only
        ("RUST_DAEMON_LOG".to_string(), json!("")),
        // 0-50 torrents: 3. Add 2 for 100+ torrents to avoid false positives
        ("WATCHER_MAX_STRIKE".to_string(), json!(3)),
        ("WATCHER_STRIKE_TIME".to_string(), json!(3600)),
        // How long a torrent stays paused: 3600 s (1 h) suits most trackers
        ("WATCHER_PAUSE_TIME".to_string(), json!(3600)),
        // Used to filter timeouts in the logs of Rustatio (INFO level only)
        ("WATCHER_ANNOUNCE_TIMEOUT".to_string(), json!(130)),
        // Keep the last torrent of a tracker alive (never stopped nor deleted by a rule)
        ("TOR_KEEP_LAST".to_string(), json!(1)),
    ])
}

/// The log level is trimmed and upper-cased, and must be one of [`LOG_LEVELS`].
fn normalize(key: &str, value: &Value) -> Result<Value, String> {
    if key != "RUST_DAEMON_LOG" {
        return Ok(value.clone());
    }
    let level = as_text(value).trim().to_ascii_uppercase();
    if LOG_LEVELS.contains(&level.as_str()) {
        Ok(Value::String(level))
    } else {
        Err(format!("Valeur invalide pour RUST_DAEMON_LOG. Autorisé : {}", LOG_LEVELS.join(", ")))
    }
}

impl ConfigManager {
    /// `overrides` are the values given by the host (environment variables, values saved by the
    /// desktop app). A value that cannot be read is ignored.
    pub fn new(paths: &DaemonPaths, overrides: &BTreeMap<String, Value>) -> Self {
        let mut initial = defaults(paths);
        for (key, sample) in initial.clone() {
            let parsed = overrides
                .get(&key)
                .and_then(|raw| normalize(&key, raw).ok())
                .and_then(|raw| parse_value(&raw, &sample).ok());
            if let Some(value) = parsed {
                initial.insert(key, value);
            }
        }
        let state = RwLock::new(initial.clone());
        Self { initial, state }
    }

    /// Environment variables of the process, as overrides.
    pub fn env_overrides() -> BTreeMap<String, Value> {
        std::env::vars().map(|(key, value)| (key, Value::String(value))).collect()
    }

    fn read(&self) -> BTreeMap<String, Value> {
        self.state.read().map(|guard| guard.clone()).unwrap_or_default()
    }

    /// Values for the Daemon view: `{ "config": {...}, "readonly": [...] }`.
    pub fn to_json(&self) -> Value {
        json!({ "config": self.read(), "readonly": READONLY_KEYS })
    }

    /// Applies new values (until the next start). Everything is checked first: an invalid
    /// value leaves the settings untouched.
    pub fn update(&self, new_data: &serde_json::Map<String, Value>) -> Result<(), String> {
        let forbidden: Vec<&str> =
            new_data.keys().map(String::as_str).filter(|key| READONLY_KEYS.contains(key)).collect();
        if !forbidden.is_empty() {
            return Err(format!("Modification interdite pour : {}", forbidden.join(", ")));
        }

        let mut parsed = BTreeMap::new();
        for (key, value) in new_data {
            let Some(sample) = self.initial.get(key) else {
                continue;
            };
            let value = normalize(key, value)?;
            let value = parse_value(&value, sample)
                .map_err(|_| format!("Valeur invalide pour {key} : {value}"))?;
            parsed.insert(key.clone(), value);
        }

        if let Ok(mut guard) = self.state.write() {
            guard.extend(parsed);
        }
        Ok(())
    }

    /// Back to the values the daemon started with.
    pub fn reset(&self) {
        if let Ok(mut guard) = self.state.write() {
            for (key, value) in &self.initial {
                if !READONLY_KEYS.contains(&key.as_str()) {
                    guard.insert(key.clone(), value.clone());
                }
            }
        }
    }

    pub fn settings(&self) -> Settings {
        let state = self.read();
        let int = |key: &str| state.get(key).and_then(Value::as_i64).unwrap_or(0).max(0) as u64;
        let flag = |key: &str| state.get(key).and_then(Value::as_i64).unwrap_or(0) != 0;
        let text = |key: &str| {
            state.get(key).and_then(Value::as_str).map(str::to_string).unwrap_or_default()
        };

        Settings {
            refresh_interval: int("REFRESH_INTERVAL"),
            archive_folder: text("ARCHIVE_FOLDER"),
            rules_file: PathBuf::from(text("RULES_FILE")),
            defaults_file: PathBuf::from(text("DEFAULTS_FILE")),
            dry_run: state.get("DRY_RUN").and_then(Value::as_bool).unwrap_or(false),
            logfile: text("LOGFILE"),
            check_logs_file: PathBuf::from(text("CHECK_LOGS_FILE")),
            logs_watcher: flag("LOGS_WATCHER"),
            rust_daemon_log: text("RUST_DAEMON_LOG"),
            watcher_max_strike: int("WATCHER_MAX_STRIKE"),
            watcher_strike_time: int("WATCHER_STRIKE_TIME") as f64,
            watcher_pause_time: int("WATCHER_PAUSE_TIME") as f64,
            watcher_announce_timeout: int("WATCHER_ANNOUNCE_TIMEOUT") as f64,
            tor_keep_last: flag("TOR_KEEP_LAST"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager(overrides: &[(&str, Value)]) -> ConfigManager {
        let paths = DaemonPaths::in_data_dir(Path::new("/data"));
        let overrides = overrides.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect();
        ConfigManager::new(&paths, &overrides)
    }

    fn map(value: &Value) -> serde_json::Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn defaults_match_the_docker_image() {
        let settings = manager(&[]).settings();
        assert_eq!(settings.watcher_max_strike, 3);
        assert_eq!(settings.watcher_pause_time, 3600.0);
        assert_eq!(settings.watcher_announce_timeout, 130.0);
        assert!(settings.logs_watcher);
        assert!(settings.tor_keep_last);
        assert!(!settings.dry_run);
        assert_eq!(settings.rules_file, PathBuf::from("/data/rules.txt"));
    }

    #[test]
    fn environment_overrides_are_converted_to_the_setting_type() {
        let settings = manager(&[
            ("WATCHER_MAX_STRIKE", json!("5")),
            ("DRY_RUN", json!("yes")),
            ("LOGS_WATCHER", json!("false")),
            ("RULES_FILE", json!("/tmp/r.txt")),
        ])
        .settings();
        assert_eq!(settings.watcher_max_strike, 5);
        assert!(settings.dry_run);
        assert!(!settings.logs_watcher);
        assert_eq!(settings.rules_file, PathBuf::from("/tmp/r.txt"));
    }

    #[test]
    fn unreadable_overrides_are_ignored() {
        let settings =
            manager(&[("WATCHER_MAX_STRIKE", json!("many")), ("RUST_DAEMON_LOG", json!("LOUD"))])
                .settings();
        assert_eq!(settings.watcher_max_strike, 3);
        assert_eq!(settings.rust_daemon_log, "");
    }

    #[test]
    fn update_changes_values_and_reset_restores_them() {
        let config = manager(&[]);
        assert!(config.update(&map(&json!({ "WATCHER_MAX_STRIKE": 7, "DRY_RUN": true }))).is_ok());
        let settings = config.settings();
        assert_eq!(settings.watcher_max_strike, 7);
        assert!(settings.dry_run);

        config.reset();
        let settings = config.settings();
        assert_eq!(settings.watcher_max_strike, 3);
        assert!(!settings.dry_run);
    }

    #[test]
    fn read_only_keys_are_refused_and_nothing_is_applied() {
        let config = manager(&[]);
        let result = config.update(&map(&json!({ "WATCHER_MAX_STRIKE": 9, "LOGFILE": "/x" })));
        assert!(result.is_err_and(|message| message.contains("LOGFILE")));
        assert_eq!(config.settings().watcher_max_strike, 3);
    }

    #[test]
    fn an_invalid_value_leaves_the_settings_untouched() {
        let config = manager(&[]);
        let result =
            config.update(&map(&json!({ "WATCHER_MAX_STRIKE": 9, "WATCHER_PAUSE_TIME": "x" })));
        assert!(result.is_err());
        assert_eq!(config.settings().watcher_max_strike, 3);

        assert!(config.update(&map(&json!({ "RUST_DAEMON_LOG": "loud" }))).is_err());
        assert!(config.update(&map(&json!({ "RUST_DAEMON_LOG": "debug" }))).is_ok());
        assert_eq!(config.settings().rust_daemon_log, "DEBUG");
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let config = manager(&[]);
        assert!(config.update(&map(&json!({ "PORT": 1, "WHATEVER": "x" }))).is_ok());
        assert!(config.to_json()["config"].get("PORT").is_none());
    }

    #[test]
    fn json_lists_the_read_only_keys() {
        let value = manager(&[]).to_json();
        assert_eq!(value["readonly"].as_array().map(Vec::len), Some(5));
        assert_eq!(value["config"]["TOR_KEEP_LAST"], json!(1));
    }
}
