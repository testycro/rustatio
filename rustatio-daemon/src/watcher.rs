//! Log watcher: counts the log lines that match a watcher rule, torrent by torrent, and acts
//! when a rule matched often enough (see [`crate::watch_rules`]).
//!
//! This module is the pure state machine: it never talks to the app, it only says what to do
//! (act on a torrent, undo it). Times are Unix seconds.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use chrono::{Local, TimeZone, Timelike};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::rules::{EvalContext, RandomCache};
use crate::watch_rules::{WatchAction, WatchRule, DEFAULT_DURATION, DEFAULT_WINDOW};

/// A line of the log stream of the app.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LogEvent {
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub message: String,
    /// The torrent the line is about. Without it, its name in brackets is all there is.
    #[serde(default)]
    pub instance_id: Option<String>,
}

/// What does not belong to one rule.
#[derive(Debug, Clone, Copy)]
pub struct Params {
    /// The longest `announce` of the rules: how long an announce is remembered.
    pub announce_timeout: f64,
    /// The app logs its announces (`RUST_LOG` allows INFO): `log.announcing` is only true
    /// during one. Otherwise it is always true.
    pub info_capable: bool,
}

/// What the watcher did to a torrent, to undo it later.
#[derive(Debug, Clone, PartialEq)]
pub struct Active {
    pub action: WatchAction,
    /// Tags put on the torrent (already resolved).
    pub tags: Vec<String>,
    /// Seconds; 0 = never undone.
    pub duration: f64,
    /// Number of the rule.
    pub rule: usize,
}

/// Tags put by an `addtags` rule. It never keeps the torrent aside: the other rules go on
/// counting, so a rule can tag a torrent and another one pause it.
#[derive(Debug, Clone, PartialEq)]
pub struct Tagged {
    pub rule: usize,
    /// Time the tags were put.
    pub time: f64,
    pub tags: Vec<String>,
    /// Seconds before the tags are removed (> 0: a rule that lasts for good keeps nothing).
    pub duration: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TagState {
    /// Name of the torrent, for the Daemon view.
    pub name: String,
    /// Matches, by `R<rule>: <error>`.
    pub counts: BTreeMap<String, u64>,
    /// Time of the action, 0 when the watcher did nothing to the torrent.
    pub action: f64,
    pub last_count_time: f64,
    /// Time of the last announce seen, whatever the rule. Not saved.
    pub announcing_time: f64,
    /// Start of the announce running for each rule (by number). Not saved.
    pub announces: BTreeMap<usize, f64>,
    /// Strike window of the rule that matched last (seconds), 0 = the built-in value.
    pub window: f64,
    /// What was done. `None` with `action > 0` comes from an earlier version: a pause with an
    /// `Err` tag.
    pub active: Option<Active>,
    /// Tags of the `addtags` rules, to remove when their time is over.
    pub tagged: Vec<Tagged>,
}

impl TagState {
    /// What is written to the state file.
    fn is_persistent(&self) -> bool {
        self.action > 0.0 || !self.counts.is_empty() || !self.tagged.is_empty()
    }

    /// Forgets the action that kept the torrent aside (and the strikes), keeps the tags.
    fn end_action(&mut self) {
        self.action = 0.0;
        self.active = None;
        self.counts.clear();
        self.last_count_time = 0.0;
        self.window = 0.0;
    }

    fn window(&self) -> f64 {
        if self.window > 0.0 {
            self.window
        } else {
            DEFAULT_WINDOW
        }
    }

    /// How long the action lasts; 0 = for good.
    fn duration(&self) -> f64 {
        self.active.as_ref().map_or(DEFAULT_DURATION, |active| active.duration)
    }
}

/// A rule reached its number of strikes: what to do.
#[derive(Debug, Clone, PartialEq)]
pub struct Trigger {
    pub rule: usize,
    pub action: WatchAction,
    pub tags: Vec<String>,
    pub duration: f64,
    pub strikes: u64,
    /// The text of the line that triggered it.
    pub detail: String,
    /// The strikes it comes from, in [`TagState::counts`], and the seconds they last.
    pub counter: String,
    pub window: f64,
}

/// What a log line asks for.
#[derive(Debug, Default, PartialEq)]
pub struct EventOutcome {
    /// A `pause` or `stop`: the torrent is then left alone until it ends.
    pub trigger: Option<Trigger>,
    /// The `addtags` rules that reached their strikes: they do not keep the torrent aside.
    pub tagging: Vec<Trigger>,
    /// The state file must be rewritten.
    pub save: bool,
}

/// An action whose time is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revert {
    /// Id of the torrent (its name when its id is not known).
    pub torrent: String,
    pub action: WatchAction,
    pub tags: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ExpireOutcome {
    pub revert: Vec<Revert>,
    pub save: bool,
}

#[derive(Debug, Default)]
pub struct WatcherState {
    /// By id of the torrent: two torrents can have the same name. By name when the id is not
    /// known (see [`Self::rename`]).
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

/// Time since midnight of `timestamp`, as [`format_duration`] writes it.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn time_label(timestamp: f64) -> String {
    let moment = Local.timestamp_opt(timestamp as i64, 0).single().unwrap_or_else(Local::now);
    format_duration(u64::from(moment.num_seconds_from_midnight()))
}

/// Name of the tag put on a paused torrent: `Err <time since midnight>`.
pub fn err_tag(timestamp: f64) -> String {
    format!("Err {}", time_label(timestamp))
}

/// Replaces `{time}` in the tags of a rule.
pub fn resolve_tags(templates: &[String], timestamp: f64) -> Vec<String> {
    let label = time_label(timestamp);
    templates.iter().map(|tag| tag.replace("{time}", &label)).collect()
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

/// What the rules read: the torrent (when known) and the line under `log`.
fn context(
    instance: Option<Value>,
    event: &LogEvent,
    tag: &str,
    rest: &str,
    announcing: bool,
) -> Value {
    let mut data = match instance {
        Some(Value::Object(map)) => Value::Object(map),
        _ => json!({}),
    };
    data["log"] = json!({
        "level": event.level.trim().to_ascii_uppercase(),
        "message": event.message,
        "error": rest,
        "torrent": tag,
        "announcing": announcing,
    });
    data
}

fn state_of(instance: Option<&Value>) -> Option<&str> {
    instance.and_then(|i| crate::rules::get_path(i, "stats.state")).and_then(Value::as_str)
}

impl WatcherState {
    /// `log.announcing` for a rule: an announce opened by its `announce_on` words is running.
    fn announcing(state: &TagState, params: &Params, rule: &WatchRule, now: f64) -> bool {
        if !params.info_capable {
            return true;
        }
        state.announces.get(&rule.number).is_some_and(|start| now - start <= rule.announce)
    }

    fn end_announce(state: &mut TagState, rule: usize) {
        state.announces.remove(&rule);
        state.announcing_time = state.announces.values().copied().fold(0.0, f64::max);
    }

    /// Takes one log line into account. `instance` gives the torrent the line is about, when
    /// it is known (a paused or stopped torrent is left alone).
    #[allow(clippy::too_many_arguments)]
    pub fn on_event(
        &mut self,
        event: &LogEvent,
        instance: &dyn Fn(&str) -> Option<Value>,
        rules: &[WatchRule],
        params: &Params,
        now: f64,
    ) -> EventOutcome {
        let Some((tag, rest)) = extract_bracket(&event.message) else {
            return EventOutcome::default();
        };
        if tag.is_empty() {
            return EventOutcome::default();
        }
        let torrent = instance(&tag);
        if matches!(state_of(torrent.as_ref()), Some("Paused" | "Stopped")) {
            return EventOutcome::default();
        }
        let key = event.instance_id.clone().unwrap_or_else(|| tag.clone());
        if self.tags.get(&key).is_some_and(|state| state.action > 0.0) {
            return EventOutcome::default();
        }

        let state = self.tags.entry(key.clone()).or_default();
        state.name.clone_from(&tag);
        let lower = event.message.to_lowercase();
        let is_info = event.level.to_lowercase().contains("info");

        let mut ctx_data = context(torrent, event, &tag, &rest, false);
        let defaults = json!({});
        let mut cache = RandomCache::default();
        let error = normalize_error(&rest);

        let mut outcome = EventOutcome::default();
        for rule in rules {
            // The keywords of the rule: an INFO line opens an announce or forgets the strikes
            if is_info && rule.starts_announce(&lower) {
                state.announces.insert(rule.number, now);
                state.announcing_time = now;
                continue;
            }
            if is_info && rule.resets(&lower) {
                let prefix = format!("R{}: ", rule.number);
                let before = state.counts.len();
                state.counts.retain(|key, _| !key.starts_with(&prefix));
                outcome.save |= state.counts.len() != before;
                Self::end_announce(state, rule.number);
                continue;
            }

            // Its tags are on: the rule waits for them to be removed
            if rule.action == WatchAction::AddTags
                && state.tagged.iter().any(|tagged| tagged.rule == rule.number)
            {
                continue;
            }

            ctx_data["log"]["announcing"] = json!(Self::announcing(state, params, rule, now));
            let ctx = EvalContext { instance: &ctx_data, defaults: &defaults };
            if !rule.expr.eval(&ctx, &mut cache, &mut Vec::new()) {
                continue;
            }
            let counter = format!("R{}: {error}", rule.number);
            let count = {
                let count = state.counts.entry(counter.clone()).or_insert(0);
                *count += 1;
                *count
            };
            state.last_count_time = now;
            state.window = rule.window;
            outcome.save = true;
            // An error ends the announce it belongs to
            Self::end_announce(state, rule.number);

            let strikes = rule.strikes.max(1);
            if rule.action == WatchAction::AddTags {
                if count >= strikes {
                    let tags = resolve_tags(&rule.tag_templates(), now);
                    // Strikes start again; nothing is kept aside
                    let prefix = format!("R{}: ", rule.number);
                    state.counts.retain(|key, _| !key.starts_with(&prefix));
                    if rule.duration > 0.0 {
                        state.tagged.push(Tagged {
                            rule: rule.number,
                            time: now,
                            tags: tags.clone(),
                            duration: rule.duration,
                        });
                    }
                    outcome.tagging.push(Trigger {
                        rule: rule.number,
                        action: rule.action,
                        tags,
                        duration: rule.duration,
                        strikes,
                        detail: rest.clone(),
                        counter: counter.clone(),
                        window: rule.window,
                    });
                }
            } else if outcome.trigger.is_none() && count >= strikes {
                let duration = rule.duration;
                let tags = resolve_tags(&rule.tag_templates(), now);
                state.action = now;
                state.active = Some(Active {
                    action: rule.action,
                    tags: tags.clone(),
                    duration,
                    rule: rule.number,
                });
                outcome.trigger = Some(Trigger {
                    rule: rule.number,
                    action: rule.action,
                    tags,
                    duration,
                    strikes,
                    detail: rest.clone(),
                    counter: counter.clone(),
                    window: rule.window,
                });
            }
        }
        let forgotten = state.action == 0.0
            && state.counts.is_empty()
            && state.announces.is_empty()
            && state.tagged.is_empty();
        // Nothing to undo: the torrent is watched again right away
        let for_good = outcome.trigger.as_ref().is_some_and(|trigger| trigger.duration <= 0.0);
        if for_good && !state.tagged.is_empty() {
            state.end_action();
        } else if forgotten || for_good {
            self.tags.remove(&key);
        }
        outcome
    }

    /// Ends the strikes and the actions that are old enough. `known` are the ids of the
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
                state.announces.clear();
            }

            if state.action == 0.0
                && state.last_count_time > 0.0
                && now - state.last_count_time > state.window()
            {
                state.counts.clear();
                state.last_count_time = 0.0;
                state.window = 0.0;
                outcome.save = true;
            }

            let before = state.tagged.len();
            state.tagged.retain(|tagged| {
                let over = now - tagged.time > tagged.duration;
                if over {
                    outcome.revert.push(Revert {
                        torrent: tag.clone(),
                        action: WatchAction::AddTags,
                        tags: tagged.tags.clone(),
                    });
                }
                !over
            });
            outcome.save |= state.tagged.len() != before;

            let duration = state.duration();
            if state.action > 0.0 && duration > 0.0 && now - state.action > duration {
                let revert = state.active.as_ref().map_or_else(
                    || Revert {
                        torrent: tag.clone(),
                        action: WatchAction::Pause,
                        tags: vec![err_tag(state.action)],
                    },
                    |active| Revert {
                        torrent: tag.clone(),
                        action: active.action,
                        tags: active.tags.clone(),
                    },
                );
                outcome.revert.push(revert);
                if state.tagged.is_empty() {
                    removed.push(tag.clone());
                } else {
                    state.end_action();
                }
                outcome.save |= had_data;
                continue;
            }

            let empty = state.action == 0.0
                && state.tagged.is_empty()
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

    /// What a rule asked could not be done: the torrent is watched as before, with its strikes, and
    /// the next error tries again.
    pub fn action_failed(&mut self, key: &str, name: &str, trigger: &Trigger, now: f64) {
        let state = self.tags.entry(key.to_string()).or_default();
        state.name = name.to_string();
        if trigger.action == WatchAction::AddTags {
            state.tagged.retain(|tagged| tagged.rule != trigger.rule);
        } else {
            state.action = 0.0;
            state.active = None;
        }
        state.counts.insert(trigger.counter.clone(), trigger.strikes);
        state.last_count_time = now;
        state.window = trigger.window;
    }

    /// Files under its id what was kept under the name of a torrent (state of an earlier version).
    pub fn rename(&mut self, name: &str, id: &str) {
        if let Some(mut state) = self.tags.remove(name) {
            state.name = name.to_string();
            self.tags.entry(id.to_string()).or_insert(state);
        }
    }

    /// Forgets a torrent's strikes. Returns what the watcher had done to it, if anything.
    pub fn clear(&mut self, tag: &str) -> Option<TagState> {
        self.tags.remove(tag)
    }

    /// What the Daemon view shows.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn snapshot(&self, params: &Params, now: f64) -> Value {
        let left = |end: f64| (end - now).max(0.0) as u64;
        let mut tags = serde_json::Map::new();
        for (tag, state) in &self.tags {
            let action = state.active.as_ref().map_or(WatchAction::Pause, |a| a.action);
            let (status, time_left) = if state.action > 0.0 {
                let status = match action {
                    WatchAction::Pause => "paused",
                    WatchAction::Stop => "stopped",
                    WatchAction::AddTags => "tagged",
                };
                (status, left(state.action + state.duration()))
            } else if let Some(end) =
                state.tagged.iter().map(|tagged| tagged.time + tagged.duration).reduce(f64::min)
            {
                ("tagged", left(end))
            } else if state.announcing_time > 0.0 {
                ("announce", left(state.announcing_time + params.announce_timeout))
            } else if state.last_count_time > 0.0 {
                ("observing", left(state.last_count_time + state.window()))
            } else {
                ("observing", 0)
            };
            tags.insert(
                tag.clone(),
                json!({
                    "name": if state.name.is_empty() { tag } else { &state.name },
                    "errors": state.counts,
                    "total_strikes": state.counts.values().sum::<u64>(),
                    "status": status,
                    "time_left": time_left,
                    "announce_ts": state.announcing_time,
                    "rule": state.active.as_ref().map(|a| a.rule)
                        .or_else(|| state.tagged.first().map(|t| t.rule)),
                    "action_tags": state.active.as_ref().map(|a| a.tags.clone())
                        .or_else(|| state.tagged.first().map(|t| t.tags.clone())),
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
                let mut data = json!({
                    "name": state.name,
                    "counts": state.counts,
                    "action": state.action,
                    "last_count_time": state.last_count_time,
                    "window": state.window,
                });
                if !state.tagged.is_empty() {
                    data["tagged"] = json!(state
                        .tagged
                        .iter()
                        .map(|t| json!({
                            "rule": t.rule, "time": t.time, "tags": t.tags, "duration": t.duration
                        }))
                        .collect::<Vec<_>>());
                }
                if let Some(active) = &state.active {
                    data["active"] = json!({
                        "action": active.action.as_str(),
                        "tags": active.tags,
                        "duration": active.duration,
                        "rule": active.rule,
                    });
                }
                (tag.clone(), data)
            })
            .collect();
        Value::Object(tags)
    }

    pub fn from_json(value: &Value) -> Self {
        let mut tags = HashMap::new();
        for (tag, data) in value.as_object().into_iter().flatten() {
            let counts = data.get("counts").and_then(Value::as_object).map_or_default(|map| {
                map.iter().filter_map(|(k, v)| v.as_u64().map(|n| (k.clone(), n))).collect()
            });
            let number = |key: &str| data.get(key).and_then(Value::as_f64).unwrap_or(0.0);
            let active = data.get("active").and_then(|active| {
                Some(Active {
                    action: WatchAction::parse(active.get("action")?.as_str()?)?,
                    tags: active.get("tags").and_then(Value::as_array).map_or_default(|items| {
                        items.iter().filter_map(Value::as_str).map(str::to_string).collect()
                    }),
                    duration: active.get("duration").and_then(Value::as_f64).unwrap_or(0.0),
                    rule: active
                        .get("rule")
                        .and_then(Value::as_u64)
                        .and_then(|n| usize::try_from(n).ok())
                        .unwrap_or(0),
                })
            });
            let tagged = data.get("tagged").and_then(Value::as_array).map_or_default(|items| {
                items
                    .iter()
                    .map(|item| Tagged {
                        rule: item
                            .get("rule")
                            .and_then(Value::as_u64)
                            .and_then(|n| usize::try_from(n).ok())
                            .unwrap_or(0),
                        time: item.get("time").and_then(Value::as_f64).unwrap_or(0.0),
                        tags: item.get("tags").and_then(Value::as_array).map_or_default(|tags| {
                            tags.iter().filter_map(Value::as_str).map(str::to_string).collect()
                        }),
                        duration: item.get("duration").and_then(Value::as_f64).unwrap_or(0.0),
                    })
                    .collect()
            });
            tags.insert(
                tag.clone(),
                TagState {
                    name: data.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                    counts,
                    action: number("action"),
                    last_count_time: number("last_count_time"),
                    announcing_time: 0.0,
                    announces: BTreeMap::new(),
                    window: number("window"),
                    active,
                    tagged,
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
            .map_or_default(|value| Self::from_json(&value))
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
    use crate::watch_rules::{parse_watch_rules, DEFAULT_WATCH_RULES};

    const PARAMS: Params = Params { announce_timeout: 130.0, info_capable: true };

    fn event(level: &str, message: &str) -> LogEvent {
        LogEvent { level: level.into(), message: message.into(), instance_id: None }
    }

    #[allow(clippy::unnecessary_wraps)]
    fn running(_: &str) -> Option<Value> {
        Some(json!({ "stats": { "state": "Running" }, "tags": ["SR"] }))
    }

    fn rules(text: &str) -> Vec<WatchRule> {
        let (rules, problems) = parse_watch_rules(text);
        assert!(problems.is_empty(), "{problems:?}");
        rules
    }

    fn feed(state: &mut WatcherState, level: &str, msg: &str, now: f64) -> EventOutcome {
        state.on_event(&event(level, msg), &running, &rules(DEFAULT_WATCH_RULES), &PARAMS, now)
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
    fn the_default_rule_pauses_after_three_errors_in_announces() {
        let mut state = WatcherState::default();
        for n in 0..3 {
            let now = f64::from(n).mul_add(10.0, 100.0);
            assert!(feed(&mut state, "INFO", "[T] announcing to https://a", now).trigger.is_none());
            let out = feed(&mut state, "WARN", "[T] tracker error https://a", now + 1.0);
            assert!(out.save);
            assert_eq!(out.trigger.is_some(), n == 2);
            if let Some(trigger) = out.trigger {
                assert_eq!(trigger.action, WatchAction::Pause);
                assert_eq!(trigger.tags, vec![err_tag(121.0)]);
                assert_eq!(trigger.strikes, 3);
            }
        }
        assert!(state.tags["T"].action > 0.0);
        // Acted on: further lines are ignored
        assert_eq!(feed(&mut state, "WARN", "[T] again", 200.0), EventOutcome::default());
    }

    /// `watcher_rules.txt` does what the watcher did before its rules: same levels, same
    /// counting by error, same 3 strikes in 1 h, 1 h pause with an `Err` tag, 130 s announces.
    #[test]
    fn the_default_file_matches_the_former_watcher() {
        let rules = rules(DEFAULT_WATCH_RULES);
        assert_eq!(rules.len(), 1);
        let rule = &rules[0];
        assert_eq!((rule.strikes, rule.window, rule.duration), (3, 3600.0, 3600.0));
        assert!((rule.announce - 130.0).abs() < f64::EPSILON);
        assert_eq!(rule.tag_templates(), vec!["Err {time}".to_string()]);

        let known: HashSet<String> = ["T".to_string()].into();
        let mut state = WatcherState::default();
        // Any level holding "warn" counts, other levels never do
        for (n, level) in [(0.0_f64, "warn"), (1.0, "ERROR"), (2.0, "Warning")] {
            let now = n.mul_add(10.0, 100.0);
            feed(&mut state, "INFO", "[T] announcing", now);
            feed(&mut state, level, "[T] tracker error https://a/1", now + 1.0);
        }
        assert_eq!(state.tags["T"].counts.values().sum::<u64>(), 2);
        // Errors are counted apart: another message does not add to this one
        feed(&mut state, "INFO", "[T] announcing", 130.0);
        assert!(feed(&mut state, "WARN", "[T] other error", 131.0).trigger.is_none());
        // The same error again (another link): third strike, pause
        feed(&mut state, "INFO", "[T] announcing", 140.0);
        let trigger = feed(&mut state, "WARN", "[T] tracker error https://b/2", 141.0)
            .trigger
            .expect("third strike");
        assert_eq!(trigger.action, WatchAction::Pause);
        assert_eq!(trigger.tags, vec![err_tag(141.0)]);
        // Resumed and untagged one hour later
        assert_eq!(state.expire(&known, &PARAMS, 141.0 + 3600.0).revert.len(), 0);
        let out = state.expire(&known, &PARAMS, 141.0 + 3601.0);
        assert_eq!(
            out.revert,
            vec![Revert {
                torrent: "T".into(),
                action: WatchAction::Pause,
                tags: vec![err_tag(141.0)]
            }]
        );
    }

    #[test]
    fn an_error_outside_an_announce_is_ignored_by_the_default_rule() {
        let mut state = WatcherState::default();
        assert!(!feed(&mut state, "WARN", "[T] boom", 100.0).save);
        feed(&mut state, "INFO", "[T] announcing", 100.0);
        assert!(!feed(&mut state, "WARN", "[T] boom", 500.0).save);
        let mut quiet = PARAMS;
        quiet.info_capable = false;
        let out = state.on_event(
            &event("WARN", "[T] boom"),
            &running,
            &rules(DEFAULT_WATCH_RULES),
            &quiet,
            900.0,
        );
        assert!(out.save);
    }

    #[test]
    fn a_word_in_any_line_can_trigger_its_own_action() {
        let rules = rules(
            "log.message ~ \"unregistered torrent\" | stop | Dead {time} | strikes=2 duration=0",
        );
        let mut state = WatcherState::default();
        let line = event("ERROR", "[T] tracker says: Unregistered Torrent");
        assert!(state.on_event(&line, &running, &rules, &PARAMS, 10.0).trigger.is_none());
        let out = state.on_event(&line, &running, &rules, &PARAMS, 20.0);
        let trigger = out.trigger.expect("second match");
        assert_eq!(trigger.action, WatchAction::Stop);
        assert_eq!(trigger.tags, vec![format!("Dead {}", time_label(20.0))]);
        assert_eq!(trigger.duration, 0.0);
        // Never undone: nothing kept
        assert!(!state.tags.contains_key("T"));
    }

    #[test]
    fn each_rule_has_its_own_announce_delay() {
        let rules = rules(
            "log.level = WARN AND log.announcing = true | pause | | strikes=1 announce=10\n\
             log.level = WARN AND log.announcing = true | addtags | Late | strikes=1 announce=5min",
        );
        let mut state = WatcherState::default();
        state.on_event(&event("INFO", "[T] announcing"), &running, &rules, &PARAMS, 100.0);
        // 60 s after the announce: only the second rule still sees it
        let out = state.on_event(&event("WARN", "[T] boom"), &running, &rules, &PARAMS, 160.0);
        let trigger = out.tagging.first().expect("second rule");
        assert_eq!((trigger.rule, trigger.action), (2, WatchAction::AddTags));
        assert!(out.trigger.is_none());
    }

    #[test]
    fn each_rule_has_its_own_keywords() {
        let rules = rules(
            "log.level ~ WARN AND log.announcing = true | pause | | strikes=2 \
             announce_on=\"sending announce\" reset_on=accepted\n\
             log.level ~ WARN | addtags | Seen | strikes=5 reset_on=\"\"",
        );
        let mut state = WatcherState::default();
        let warn = event("WARN", "[T] tracker error");
        // "announcing" is not a keyword of rule 1: its error is not counted
        state.on_event(&event("INFO", "[T] announcing"), &running, &rules, &PARAMS, 1.0);
        state.on_event(&warn, &running, &rules, &PARAMS, 2.0);
        assert_eq!(state.tags["T"].counts.get("R1: tracker error"), None);
        assert_eq!(state.tags["T"].counts["R2: tracker error"], 1);

        state.on_event(&event("INFO", "[T] sending announce"), &running, &rules, &PARAMS, 3.0);
        state.on_event(&warn, &running, &rules, &PARAMS, 4.0);
        assert_eq!(state.tags["T"].counts["R1: tracker error"], 1);
        // "accepted" forgets the strikes of rule 1 only
        state.on_event(&event("INFO", "[T] announce accepted"), &running, &rules, &PARAMS, 5.0);
        assert_eq!(state.tags["T"].counts.get("R1: tracker error"), None);
        assert_eq!(state.tags["T"].counts["R2: tracker error"], 2);
        // The former success words do nothing here
        state.on_event(
            &event("INFO", "[T] completed successfully"),
            &running,
            &rules,
            &PARAMS,
            6.0,
        );
        assert_eq!(state.tags["T"].counts["R2: tracker error"], 2);
    }

    #[test]
    fn addtags_does_not_keep_the_torrent_aside() {
        let known: HashSet<String> = ["T".to_string()].into();
        let rules = rules(
            "log.message ~ slow | addtags | Slow {time} | strikes=1 duration=10min\n\
             log.message ~ refused | pause | | strikes=2 duration=1h",
        );
        let mut state = WatcherState::default();
        let out = state.on_event(&event("WARN", "[T] slow"), &running, &rules, &PARAMS, 100.0);
        assert_eq!(out.tagging.len(), 1);
        assert!(out.trigger.is_none());
        assert_eq!(state.tags["T"].action, 0.0);
        // The tagged torrent is still watched: the pause rule counts and fires
        state.on_event(&event("WARN", "[T] refused"), &running, &rules, &PARAMS, 110.0);
        let out = state.on_event(&event("WARN", "[T] refused"), &running, &rules, &PARAMS, 120.0);
        assert_eq!(out.trigger.map(|t| t.action), Some(WatchAction::Pause));
        // The same rule does not tag twice while its tags are on
        let out = state.on_event(&event("WARN", "[T] slow"), &running, &rules, &PARAMS, 130.0);
        assert_eq!(out.tagging.len(), 0);

        // The tags end first, the pause stays; then the pause ends
        let out = state.expire(&known, &PARAMS, 800.0);
        assert_eq!(out.revert.len(), 1);
        assert_eq!(out.revert[0].action, WatchAction::AddTags);
        assert!(state.tags["T"].action > 0.0 && state.tags["T"].tagged.is_empty());
        let out = state.expire(&known, &PARAMS, 4000.0);
        assert_eq!(out.revert.len(), 1);
        assert_eq!(out.revert[0].action, WatchAction::Pause);
        assert!(state.tags.is_empty());
    }

    #[test]
    fn a_pause_that_ends_keeps_the_tags_of_addtags() {
        let known: HashSet<String> = ["T".to_string()].into();
        let rules = rules(
            "log.message ~ slow | addtags | Slow | strikes=1 duration=2h\n\
             log.message ~ refused | pause | | strikes=1 duration=10min",
        );
        let mut state = WatcherState::default();
        state.on_event(&event("WARN", "[T] slow"), &running, &rules, &PARAMS, 100.0);
        state.on_event(&event("WARN", "[T] refused"), &running, &rules, &PARAMS, 110.0);
        let out = state.expire(&known, &PARAMS, 1000.0);
        assert_eq!(out.revert.len(), 1);
        assert_eq!(out.revert[0].action, WatchAction::Pause);
        assert_eq!(state.tags["T"].tagged.len(), 1);
        assert_eq!(state.tags["T"].action, 0.0);
        // Saved and loaded again
        let back = WatcherState::from_json(&state.to_json());
        assert_eq!(back.tags["T"].tagged, state.tags["T"].tagged);
        let value = state.snapshot(&PARAMS, 1100.0);
        assert_eq!(value["state"]["T"]["status"], "tagged");
    }

    #[test]
    fn rules_can_read_the_torrent() {
        let rules = rules("log.level = WARN AND tags = SR | addtags | Slow | strikes=1");
        let mut state = WatcherState::default();
        let out = state.on_event(&event("WARN", "[T] slow"), &running, &rules, &PARAMS, 1.0);
        assert_eq!(out.tagging.first().map(|t| t.tags.clone()), Some(vec!["Slow".to_string()]));

        let untagged = |_: &str| Some(json!({ "stats": { "state": "Running" }, "tags": [] }));
        let out = state.on_event(&event("WARN", "[U] slow"), &untagged, &rules, &PARAMS, 1.0);
        assert!(!out.save);
    }

    #[test]
    fn each_rule_has_its_window_and_duration() {
        let rules = rules("log.level = ERROR | pause | | strikes=2 window=60 duration=10min");
        let known: HashSet<String> = ["T".to_string()].into();
        let mut state = WatcherState::default();
        let line = event("ERROR", "[T] boom");
        state.on_event(&line, &running, &rules, &PARAMS, 100.0);
        // Window of 60 s: the strike is forgotten
        let out = state.expire(&known, &PARAMS, 200.0);
        assert!(out.save);
        assert!(state.tags.is_empty());

        state.on_event(&line, &running, &rules, &PARAMS, 300.0);
        assert!(state.on_event(&line, &running, &rules, &PARAMS, 310.0).trigger.is_some());
        assert_eq!(state.expire(&known, &PARAMS, 800.0).revert.len(), 0);
        let out = state.expire(&known, &PARAMS, 1000.0);
        assert_eq!(out.revert.len(), 1);
        assert_eq!(out.revert[0].action, WatchAction::Pause);
        assert_eq!(out.revert[0].tags, vec![err_tag(310.0)]);
    }

    #[test]
    fn torrents_of_the_same_name_have_their_own_strikes() {
        let rules = rules("log.level = ERROR | pause | | strikes=2 duration=1h");
        let from = |id: &str| LogEvent {
            instance_id: Some(id.to_string()),
            ..event("ERROR", "[Ubuntu] boom")
        };
        let mut state = WatcherState::default();
        let mut feed = |id: &str, now: f64| {
            state.on_event(&from(id), &running, &rules, &PARAMS, now).trigger.is_some()
        };
        assert!(!feed("a", 1.0));
        assert!(!feed("b", 2.0));
        assert!(feed("b", 3.0));
        assert_eq!(state.tags["a"].action, 0.0);
        assert_eq!(state.tags["b"].action, 3.0);
        assert_eq!(state.snapshot(&PARAMS, 4.0)["state"]["b"]["name"], "Ubuntu");
        // The name survives a restart
        assert_eq!(WatcherState::from_json(&state.to_json()).tags["b"].name, "Ubuntu");
    }

    #[test]
    fn success_and_paused_torrents_reset_or_skip() {
        let mut state = WatcherState::default();
        feed(&mut state, "INFO", "[T] announcing", 1.0);
        feed(&mut state, "INFO", "[T] announce completed successfully", 2.0);
        assert!(!state.tags.contains_key("T"));

        let paused = |_: &str| Some(json!({ "stats": { "state": "Paused" } }));
        state.on_event(
            &event("INFO", "[P] announcing"),
            &paused,
            &rules(DEFAULT_WATCH_RULES),
            &PARAMS,
            3.0,
        );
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
        assert!(out.save && out.revert.is_empty());
        assert!(state.tags.is_empty());

        // A pause saved by an earlier version
        state.tags.insert(
            "T".into(),
            TagState {
                counts: [("e".to_string(), 3)].into(),
                action: 1000.0,
                ..TagState::default()
            },
        );
        let out = state.expire(&known, &PARAMS, 5000.0);
        assert_eq!(
            out.revert,
            vec![Revert {
                torrent: "T".into(),
                action: WatchAction::Pause,
                tags: vec![err_tag(1000.0)]
            }]
        );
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
                name: "T".into(),
                counts: [("e".to_string(), 2)].into(),
                action: 5.0,
                last_count_time: 6.0,
                announcing_time: 7.0,
                announces: [(1, 7.0)].into(),
                window: 60.0,
                active: Some(Active {
                    action: WatchAction::AddTags,
                    tags: vec!["X".into()],
                    duration: 30.0,
                    rule: 2,
                }),
                tagged: Vec::new(),
            },
        );
        state.tags.insert("Idle".into(), TagState { announcing_time: 9.0, ..TagState::default() });

        let json = state.to_json();
        assert!(json.get("Idle").is_none());
        assert!(json["T"].get("announcing_time").is_none());
        let back = WatcherState::from_json(&json);
        assert_eq!(back.tags["T"].counts["e"], 2);
        assert!((back.tags["T"].action - 5.0).abs() < f64::EPSILON);
        assert_eq!(back.tags["T"].active, state.tags["T"].active);
        assert!((back.tags["T"].window - 60.0).abs() < f64::EPSILON);
    }

    #[test]
    fn the_snapshot_names_the_status() {
        let mut state = WatcherState::default();
        state.tags.insert("P".into(), TagState { action: 1000.0, ..TagState::default() });
        state.tags.insert("A".into(), TagState { announcing_time: 1000.0, ..TagState::default() });
        state.tags.insert(
            "S".into(),
            TagState {
                action: 1000.0,
                active: Some(Active {
                    action: WatchAction::Stop,
                    tags: vec![],
                    duration: 200.0,
                    rule: 1,
                }),
                ..TagState::default()
            },
        );
        let value = state.snapshot(&PARAMS, 1100.0);
        assert_eq!(value["state"]["P"]["status"], "paused");
        assert_eq!(value["state"]["P"]["time_left"], 3500);
        assert_eq!(value["state"]["A"]["status"], "announce");
        assert_eq!(value["state"]["A"]["time_left"], 30);
        assert_eq!(value["state"]["S"]["status"], "stopped");
        assert_eq!(value["state"]["S"]["time_left"], 100);
        assert_eq!(value["state"]["S"]["rule"], 1);
    }
}
