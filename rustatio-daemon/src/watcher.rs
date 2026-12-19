//! Log watcher: counts the repeated announce errors of each torrent.
//!
//! This module is the pure state machine: it never talks to the app, it only says what to do
//! (pause a torrent, resume it). Times are Unix seconds.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use chrono::{Local, TimeZone, Timelike};
use serde::Deserialize;
use serde_json::{json, Value};

/// A line of the log stream of the app.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LogEvent {
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, Copy)]
pub struct Params {
    pub max_strike: u64,
    pub strike_time: f64,
    pub pause_time: f64,
    pub announce_timeout: f64,
    /// The app logs its announces (`RUST_LOG` allows INFO): an error only counts during one.
    pub info_capable: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TagState {
    pub counts: BTreeMap<String, u64>,
    /// Time of the pause, 0 when the torrent is not paused by the watcher.
    pub action: f64,
    pub last_count_time: f64,
    /// Time of the last announce seen. Not saved.
    pub announcing_time: f64,
}

impl TagState {
    /// What is written to the state file.
    fn is_persistent(&self) -> bool {
        self.action > 0.0 || !self.counts.is_empty()
    }
}

/// What a log line asks for.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct EventOutcome {
    /// The torrent must be paused; the text is the error that triggered it.
    pub pause: Option<String>,
    /// The state file must be rewritten.
    pub save: bool,
}

#[derive(Debug, Default, PartialEq)]
pub struct ExpireOutcome {
    /// Torrents whose pause is over, with the time of that pause.
    pub resume: Vec<(String, f64)>,
    pub save: bool,
}

#[derive(Debug, Default)]
pub struct WatcherState {
    pub tags: HashMap<String, TagState>,
}

/// `[tag] rest of the message` → (`tag`, `rest`). Brackets can be nested.
pub fn extract_bracket(message: &str) -> Option<(String, String)> {
    let start = message.find('[')?;
    let mut depth = 0_u32;
    for (offset, ch) in message[start..].char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    let tag = message[start + 1..start + offset].trim().to_string();
                    let rest = message[start + offset + 1..].trim().to_string();
                    return Some((tag, rest));
                }
            }
            _ => {}
        }
    }
    // Never closed: everything is the tag
    Some((message[start..].to_string(), String::new()))
}

/// `1h05`, `3h`, `42min`.
pub fn format_duration(seconds: u64) -> String {
    let (hours, minutes) = (seconds / 3600, seconds % 3600 / 60);
    match (hours, minutes) {
        (0, mins) => format!("{mins}min"),
        (hrs, 0) => format!("{hrs}h"),
        (hrs, mins) => format!("{hrs}h{mins:02}"),
    }
}

/// Name of the tag put on a paused torrent: `Err <time since midnight>`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn err_tag(timestamp: f64) -> String {
    let moment = Local.timestamp_opt(timestamp as i64, 0).single().unwrap_or_else(Local::now);
    let elapsed = u64::from(moment.num_seconds_from_midnight());
    format!("Err {}", format_duration(elapsed))
}

/// Replaces the links of an error so that the same error with another URL counts as one.
fn normalize_error(rest: &str) -> String {
    let mut out = String::with_capacity(rest.len());
    let mut remaining = rest;
    while let Some(pos) = remaining.find("http") {
        let tail = &remaining[pos..];
        let is_link = tail.starts_with("http://") || tail.starts_with("https://");
        if is_link {
            out.push_str(&remaining[..pos]);
            out.push_str("<url>");
            let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
            remaining = &tail[end..];
        } else {
            out.push_str(&remaining[..pos + 4]);
            remaining = &remaining[pos + 4..];
        }
    }
    out.push_str(remaining);
    out
}

impl WatcherState {
    fn announce_active(state: &TagState, params: &Params, now: f64) -> bool {
        if !params.info_capable {
            return true;
        }
        state.announcing_time > 0.0 && now - state.announcing_time <= params.announce_timeout
    }

    /// Takes one log line into account. `instance_state` is the state of the torrent the line
    /// is about, when it is known (a paused or stopped torrent is left alone).
    pub fn on_event(
        &mut self,
        event: &LogEvent,
        instance_state: &dyn Fn(&str) -> Option<String>,
        params: &Params,
        now: f64,
    ) -> EventOutcome {
        let Some((tag, rest)) = extract_bracket(&event.message) else {
            return EventOutcome::default();
        };
        if tag.is_empty() {
            return EventOutcome::default();
        }
        if matches!(instance_state(&tag).as_deref(), Some("Paused" | "Stopped")) {
            return EventOutcome::default();
        }
        if self.tags.get(&tag).is_some_and(|state| state.action > 0.0) {
            return EventOutcome::default();
        }

        let state = self.tags.entry(tag.clone()).or_default();
        let level = event.level.to_lowercase();
        let lower = event.message.to_lowercase();
        let is_info = level.contains("info");

        if is_info && lower.contains("announcing") {
            state.announcing_time = now;
            return EventOutcome::default();
        }
        if is_info && (lower.contains("complete") || lower.contains("successfully")) {
            self.tags.remove(&tag);
            return EventOutcome::default();
        }
        if !level.contains("warn") || !Self::announce_active(state, params, now) {
            return EventOutcome::default();
        }

        let count = {
            let counter = state.counts.entry(normalize_error(&rest)).or_insert(0);
            *counter += 1;
            *counter
        };
        state.last_count_time = now;
        state.announcing_time = 0.0;

        let pause = state.action == 0.0 && count >= params.max_strike;
        if pause {
            state.action = now;
        }
        EventOutcome { pause: pause.then_some(rest), save: true }
    }

    /// Ends the strikes and the pauses that are old enough. `known` are the names of the
    /// torrents that exist.
    #[allow(clippy::float_cmp)]
    pub fn expire(&mut self, known: &HashSet<String>, params: &Params, now: f64) -> ExpireOutcome {
        let mut outcome = ExpireOutcome::default();
        let mut removed = Vec::new();

        for (tag, state) in &mut self.tags {
            let had_data = state.is_persistent();
            let announce_recent = state.announcing_time > 0.0
                && now - state.announcing_time <= params.announce_timeout;

            if !known.contains(tag) {
                // Torrent gone: keep it only while an announce is still fresh
                if !announce_recent {
                    removed.push(tag.clone());
                    outcome.save |= had_data;
                }
                continue;
            }

            if state.announcing_time > 0.0 && !announce_recent {
                state.announcing_time = 0.0;
            }

            if state.action == 0.0
                && state.last_count_time > 0.0
                && now - state.last_count_time > params.strike_time
            {
                state.counts.clear();
                state.last_count_time = 0.0;
                outcome.save = true;
            }

            if state.action > 0.0 && now - state.action > params.pause_time {
                outcome.resume.push((tag.clone(), state.action));
                removed.push(tag.clone());
                outcome.save |= had_data;
                continue;
            }

            let empty = state.action == 0.0
                && state.announcing_time == 0.0
                && state.counts.values().all(|count| *count == 0);
            if empty {
                removed.push(tag.clone());
                outcome.save |= had_data;
            }
        }

        for tag in removed {
            self.tags.remove(&tag);
        }
        outcome
    }

    /// Forgets a torrent's strikes. Returns whether there was something.
    pub fn clear(&mut self, tag: &str) -> bool {
        self.tags.remove(tag).is_some()
    }

    /// What the Daemon view shows.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn snapshot(&self, params: &Params, now: f64) -> Value {
        let left = |end: f64| (end - now).max(0.0) as u64;
        let mut tags = serde_json::Map::new();
        for (tag, state) in &self.tags {
            let (status, time_left) = if state.action > 0.0 {
                ("paused", left(state.action + params.pause_time))
            } else if state.announcing_time > 0.0 {
                ("announce", left(state.announcing_time + params.announce_timeout))
            } else if state.last_count_time > 0.0 {
                ("observing", left(state.last_count_time + params.strike_time))
            } else {
                ("observing", 0)
            };
            tags.insert(
                tag.clone(),
                json!({
                    "errors": state.counts,
                    "total_strikes": state.counts.values().sum::<u64>(),
                    "status": status,
                    "time_left": time_left,
                    "announce_ts": state.announcing_time,
                }),
            );
        }
        json!({ "state": tags })
    }

    /// The content of the state file.
    pub fn to_json(&self) -> Value {
        let tags: serde_json::Map<String, Value> = self
            .tags
            .iter()
            .filter(|(_, state)| state.is_persistent())
            .map(|(tag, state)| {
                (
                    tag.clone(),
                    json!({
                        "counts": state.counts,
                        "action": state.action,
                        "last_count_time": state.last_count_time,
                    }),
                )
            })
            .collect();
        Value::Object(tags)
    }

    pub fn from_json(value: &Value) -> Self {
        let mut tags = HashMap::new();
        for (tag, data) in value.as_object().into_iter().flatten() {
            let counts = data
                .get("counts")
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter().filter_map(|(k, v)| v.as_u64().map(|n| (k.clone(), n))).collect()
                })
                .unwrap_or_default();
            let number = |key: &str| data.get(key).and_then(Value::as_f64).unwrap_or(0.0);
            tags.insert(
                tag.clone(),
                TagState {
                    counts,
                    action: number("action"),
                    last_count_time: number("last_count_time"),
                    announcing_time: 0.0,
                },
            );
        }
        Self { tags }
    }

    /// Loads the state file; a missing or broken file gives an empty state.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .map(|value| Self::from_json(&value))
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.to_json().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARAMS: Params = Params {
        max_strike: 3,
        strike_time: 3600.0,
        pause_time: 3600.0,
        announce_timeout: 130.0,
        info_capable: true,
    };

    fn event(level: &str, message: &str) -> LogEvent {
        LogEvent { level: level.into(), message: message.into() }
    }

    #[allow(clippy::unnecessary_wraps)]
    fn running(_: &str) -> Option<String> {
        Some("Running".into())
    }

    fn feed(state: &mut WatcherState, level: &str, msg: &str, now: f64) -> EventOutcome {
        state.on_event(&event(level, msg), &running, &PARAMS, now)
    }

    #[test]
    fn the_tag_is_the_first_bracket() {
        assert_eq!(
            extract_bracket("x [Ubuntu 24] failed"),
            Some(("Ubuntu 24".into(), "failed".into()))
        );
        assert_eq!(extract_bracket("[a [b] c] d"), Some(("a [b] c".into(), "d".into())));
        assert_eq!(extract_bracket("[open"), Some(("[open".into(), String::new())));
        assert_eq!(extract_bracket("nothing"), None);
    }

    #[test]
    fn durations_are_short() {
        assert_eq!(format_duration(0), "0min");
        assert_eq!(format_duration(42 * 60), "42min");
        assert_eq!(format_duration(3 * 3600), "3h");
        assert_eq!(format_duration(14 * 3600 + 5 * 60), "14h05");
    }

    #[test]
    fn links_are_masked() {
        assert_eq!(
            normalize_error("Failed GET https://t.example/a?x=1 now"),
            "Failed GET <url> now"
        );
        assert_eq!(
            normalize_error("http is fine, http://a and https://b"),
            "http is fine, <url> and <url>"
        );
    }

    #[test]
    fn three_errors_in_announces_trigger_a_pause() {
        let mut state = WatcherState::default();
        for n in 0..3 {
            let now = f64::from(n).mul_add(10.0, 100.0);
            assert!(feed(&mut state, "INFO", "[T] announcing to https://a", now).pause.is_none());
            let out = feed(&mut state, "WARN", "[T] tracker error https://a", now + 1.0);
            assert!(out.save);
            assert_eq!(out.pause.is_some(), n == 2);
        }
        assert!(state.tags["T"].action > 0.0);
        // Paused: further lines are ignored
        assert_eq!(feed(&mut state, "WARN", "[T] again", 200.0), EventOutcome::default());
    }

    #[test]
    fn an_error_outside_an_announce_is_ignored() {
        let mut state = WatcherState::default();
        assert!(!feed(&mut state, "WARN", "[T] boom", 100.0).save);
        feed(&mut state, "INFO", "[T] announcing", 100.0);
        assert!(!feed(&mut state, "WARN", "[T] boom", 500.0).save);
        let mut quiet = PARAMS;
        quiet.info_capable = false;
        let out = state.on_event(&event("WARN", "[T] boom"), &running, &quiet, 900.0);
        assert!(out.save);
    }

    #[test]
    fn success_and_paused_torrents_reset_or_skip() {
        let mut state = WatcherState::default();
        feed(&mut state, "INFO", "[T] announcing", 1.0);
        feed(&mut state, "INFO", "[T] announce completed successfully", 2.0);
        assert!(!state.tags.contains_key("T"));

        let paused = |_: &str| Some("Paused".to_string());
        state.on_event(&event("INFO", "[P] announcing"), &paused, &PARAMS, 3.0);
        assert!(state.tags.is_empty());
    }

    #[test]
    fn strikes_and_pauses_expire() {
        let known: HashSet<String> = ["T".to_string()].into();
        let mut state = WatcherState::default();
        state.tags.insert(
            "T".into(),
            TagState {
                counts: [("e".to_string(), 2)].into(),
                last_count_time: 1000.0,
                ..TagState::default()
            },
        );
        assert_eq!(state.expire(&known, &PARAMS, 2000.0), ExpireOutcome::default());
        let out = state.expire(&known, &PARAMS, 5000.0);
        assert!(out.save && out.resume.is_empty());
        assert!(state.tags.is_empty());

        state.tags.insert(
            "T".into(),
            TagState {
                counts: [("e".to_string(), 3)].into(),
                action: 1000.0,
                ..TagState::default()
            },
        );
        let out = state.expire(&known, &PARAMS, 5000.0);
        assert_eq!(out.resume, vec![("T".to_string(), 1000.0)]);
        assert!(state.tags.is_empty());
    }

    #[test]
    fn a_vanished_torrent_is_forgotten() {
        let mut state = WatcherState::default();
        state.tags.insert("Gone".into(), TagState { action: 10.0, ..TagState::default() });
        let out = state.expire(&HashSet::new(), &PARAMS, 20.0);
        assert!(out.save && state.tags.is_empty());
    }

    #[test]
    fn the_state_file_round_trips_without_the_announce() {
        let mut state = WatcherState::default();
        state.tags.insert(
            "T".into(),
            TagState {
                counts: [("e".to_string(), 2)].into(),
                action: 5.0,
                last_count_time: 6.0,
                announcing_time: 7.0,
            },
        );
        state.tags.insert("Idle".into(), TagState { announcing_time: 9.0, ..TagState::default() });

        let json = state.to_json();
        assert!(json.get("Idle").is_none());
        assert!(json["T"].get("announcing_time").is_none());
        let back = WatcherState::from_json(&json);
        assert_eq!(back.tags["T"].counts["e"], 2);
        assert!((back.tags["T"].action - 5.0).abs() < f64::EPSILON);
    }

    #[test]
    fn the_snapshot_names_the_status() {
        let mut state = WatcherState::default();
        state.tags.insert("P".into(), TagState { action: 1000.0, ..TagState::default() });
        state.tags.insert("A".into(), TagState { announcing_time: 1000.0, ..TagState::default() });
        let value = state.snapshot(&PARAMS, 1100.0);
        assert_eq!(value["state"]["P"]["status"], "paused");
        assert_eq!(value["state"]["P"]["time_left"], 3500);
        assert_eq!(value["state"]["A"]["status"], "announce");
        assert_eq!(value["state"]["A"]["time_left"], 30);
    }
}
