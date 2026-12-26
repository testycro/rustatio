//! The daemon itself: reads the instances of the app, applies the rules, and runs the log
//! watcher. One [`Engine`] lives from a start of the daemon to its stop.

use std::collections::{HashSet, VecDeque};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::backend::{Backend, Method};
use crate::config::ConfigManager;
use crate::logger::{global_rust_log_level, DaemonLog, Level};
use crate::rules::{get_path, parse_rules, EvalContext, RandomCache, Rule, RuleProblem};
use crate::watch_rules::{
    parse_watch_rules, WatchAction, WatchRule, DEFAULT_ANNOUNCE, DEFAULT_WATCH_RULES,
};
use crate::watcher::{format_duration, LogEvent, Params, Revert, Trigger, WatcherState};

/// Watcher settings of earlier versions, now options of each watcher rule.
const RETIRED_WATCHER_KEYS: [&str; 4] =
    ["WATCHER_MAX_STRIKE", "WATCHER_STRIKE_TIME", "WATCHER_PAUSE_TIME", "WATCHER_ANNOUNCE_TIMEOUT"];

/// Delay before the first cycle, and minimum duration of a cycle.
const INITIAL_INTERVAL: u64 = 10;
/// The instances are read again when they are older than 20 times what reading them took
/// (so reading never costs more than about 5 % of the time), within these bounds.
const AGE_FACTOR: u32 = 20;
const MIN_AGE: Duration = Duration::from_secs(1);
const MAX_AGE: Duration = Duration::from_secs(10);

/// How old the instances may get, from the time the last reading took.
fn age_limit(read: Duration) -> Duration {
    (read * AGE_FACTOR).clamp(MIN_AGE, MAX_AGE)
}

const STREAM_SILENCE: Duration = Duration::from_mins(1);
const RECONNECT_DELAY: Duration = Duration::from_secs(5);
/// How often the end of the strikes and of the actions is checked while logs arrive.
const EXPIRATION_CHECK_INTERVAL: Duration = Duration::from_secs(1);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Can `action` be applied to an instance in this state?
pub fn is_action_valid(action: &str, state: &str) -> bool {
    match action {
        "start" => state == "Stopped",
        "stop" => matches!(state, "Running" | "Stopping"),
        "pause" => state == "Running",
        "resume" => state == "Paused",
        _ => matches!(action, "update" | "addtags" | "removetags" | "delete"),
    }
}

/// A name that is free in `folder`: `name.torrent`, then `name (1).torrent`, `name (2).torrent`...
fn free_name(folder: &Path, file: &OsStr) -> PathBuf {
    let name = Path::new(file);
    let stem = name.file_stem().unwrap_or(file).to_string_lossy();
    let extension = name.extension().map(|ext| format!(".{}", ext.to_string_lossy()));
    let extension = extension.unwrap_or_default();
    let mut path = folder.join(file);
    let mut n = 0_u64;
    while path.exists() {
        n += 1;
        path = folder.join(format!("{stem} ({n}){extension}"));
    }
    path
}

fn state_of(instance: &Value) -> String {
    get_path(instance, "stats.state").and_then(Value::as_str).unwrap_or_default().to_string()
}

fn name_of(instance: &Value) -> String {
    name_str(instance).to_string()
}

/// The name of a torrent, without copying it.
fn name_str(instance: &Value) -> &str {
    get_path(instance, "torrent.name").and_then(Value::as_str).unwrap_or_default()
}

fn id_of(instance: &Value) -> Value {
    instance.get("id").cloned().unwrap_or(Value::Null)
}

fn announce_of(instance: &Value) -> String {
    get_path(instance, "torrent.announce")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_lowercase()
}

/// Tags of an instance (a list, or a `a, b` string).
fn tags_of(instance: &Value) -> Vec<String> {
    match instance.get("tags") {
        Some(Value::Array(items)) => {
            items.iter().filter_map(Value::as_str).map(str::to_string).collect()
        }
        Some(Value::String(text)) => {
            text.split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
        }
        _ => Vec::new(),
    }
}

fn info_hash_hex(instance: &Value) -> String {
    get_path(instance, "torrent.info_hash").and_then(Value::as_array).map_or_default(|bytes| {
        bytes.iter().filter_map(Value::as_u64).fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{:02x}", byte & 0xff);
            hex
        })
    })
}

pub(crate) fn split_list(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
}

fn default_config_of(data: Value) -> Value {
    // `default_config` is null in the desktop state file until one is saved
    let defaults = data.get("default_config").cloned().unwrap_or(data);
    if defaults.is_object() {
        defaults
    } else {
        json!({})
    }
}

/// The default settings in the text of the defaults file, none when it cannot be read.
pub(crate) fn defaults_in(text: &str) -> Value {
    serde_json::from_str(text).map_or_else(|_| json!({}), default_config_of)
}

/// The value written after `config.KEY =` in an `update` rule.
pub(crate) fn assignment_value(raw: &str, defaults: &Value) -> Value {
    let raw = raw.trim();
    if let Some(key) = raw.strip_prefix("default_config.") {
        return get_path(defaults, key).cloned().unwrap_or(Value::Null);
    }
    match raw.to_lowercase().as_str() {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        "null" => return Value::Null,
        _ => {}
    }
    let quoted = |q: char| raw.len() >= 2 && raw.starts_with(q) && raw.ends_with(q);
    if quoted('"') || quoted('\'') {
        return Value::String(raw[1..raw.len() - 1].to_string());
    }
    let number = if raw.contains('.') {
        raw.parse::<f64>().ok().and_then(serde_json::Number::from_f64)
    } else {
        raw.parse::<i64>().ok().map(serde_json::Number::from)
    };
    number.map_or_else(|| Value::String(raw.to_string()), Value::Number)
}

/// Percent-encoding of a query value (`/` stays).
fn quote(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// How long the last rules took to process, to notice when the app slows down.
///
/// A rule is compared with the average of the last [`Window::SIZE`] rules *of the same kind*:
/// those that applied an action (a call to the app, slow) and those that did not (quick). A rule
/// more than 50 % slower than its kind means the instances may have changed meanwhile: they are
/// read again before the next rule. Normally a cycle reads them once; at worst once per rule.
#[derive(Debug, Default)]
struct RuleTimes {
    idle: Window,
    acting: Window,
}

impl RuleTimes {
    /// Adds the duration of a rule. `true` when it is much slower than the previous rules that
    /// did the same (an action or not).
    fn record(&mut self, took: Duration, acted: bool) -> bool {
        if acted { &mut self.acting } else { &mut self.idle }.record(took)
    }
}

#[derive(Debug, Default)]
struct Window {
    recent: VecDeque<Duration>,
    total: Duration,
}

impl Window {
    const SIZE: usize = 100;
    /// No judgment before this many rules were timed.
    const MIN_SAMPLES: usize = 5;
    /// A rule is slow above this multiple of the average (+50 %).
    const SLOWDOWN: f64 = 1.5;
    /// Below this, a rule is never slow: reading the list would cost more than it protects.
    const FLOOR: Duration = Duration::from_millis(20);

    fn record(&mut self, took: Duration) -> bool {
        let slow = self.recent.len() >= Self::MIN_SAMPLES
            && took > Self::FLOOR
            && took.as_secs_f64() > self.average().as_secs_f64() * Self::SLOWDOWN;
        self.recent.push_back(took);
        self.total += took;
        if self.recent.len() > Self::SIZE {
            if let Some(old) = self.recent.pop_front() {
                self.total = self.total.saturating_sub(old);
            }
        }
        slow
    }

    fn average(&self) -> Duration {
        u32::try_from(self.recent.len())
            .ok()
            .filter(|n| *n > 0)
            .map_or(Duration::ZERO, |n| self.total / n)
    }
}

pub struct Engine {
    backend: Arc<dyn Backend>,
    config: Arc<ConfigManager>,
    log: Arc<DaemonLog>,
    instances: Mutex<Vec<Value>>,
    watcher: Mutex<WatcherState>,
    defaults: Mutex<Value>,
    rules: Mutex<Arc<Vec<Rule>>>,
    watch_rules: Mutex<Arc<Vec<WatchRule>>>,
    random: Mutex<RandomCache>,
    rule_times: Mutex<RuleTimes>,
    /// How long the last reading of the instances took.
    read_time: Mutex<Duration>,
    stop: CancellationToken,
    watcher_stop: Mutex<CancellationToken>,
    watcher_task: Mutex<Option<JoinHandle<()>>>,
    watcher_error: Mutex<Option<String>>,
    watcher_crashed: AtomicBool,
}

impl Engine {
    pub fn new(
        backend: Arc<dyn Backend>,
        config: Arc<ConfigManager>,
        log: Arc<DaemonLog>,
    ) -> Arc<Self> {
        let state_file = config.settings().check_logs_file;
        Arc::new(Self {
            backend,
            config,
            log,
            instances: Mutex::new(Vec::new()),
            watcher: Mutex::new(WatcherState::load(&state_file)),
            defaults: Mutex::new(json!({})),
            rules: Mutex::new(Arc::new(Vec::new())),
            watch_rules: Mutex::new(Arc::new(Vec::new())),
            random: Mutex::new(RandomCache::default()),
            rule_times: Mutex::new(RuleTimes::default()),
            read_time: Mutex::new(Duration::ZERO),
            stop: CancellationToken::new(),
            watcher_stop: Mutex::new(CancellationToken::new()),
            watcher_task: Mutex::new(None),
            watcher_error: Mutex::new(None),
            watcher_crashed: AtomicBool::new(false),
        })
    }

    /// Replaces the generator of the random thresholds (`a: 1 - 2`), for reproducible runs.
    pub fn set_random_source(&self, source: crate::rules::RandomSource) {
        *lock(&self.random) = RandomCache::with_source(source);
    }

    /// Starts from the random thresholds of another engine.
    pub fn restore_thresholds(&self, values: &[(String, f64)]) {
        lock(&self.random).restore(values);
    }

    /// The random thresholds currently kept (key, value).
    pub fn random_thresholds(&self) -> Vec<(String, f64)> {
        lock(&self.random).snapshot()
    }

    /// The default settings named by `rules` that changed since this engine read them.
    pub fn outdated_defaults(&self, rules: &str, current: &Value) -> Vec<String> {
        let known = lock(&self.defaults).clone();
        let mut keys: Vec<String> = rules
            .split("default_config.")
            .skip(1)
            .map(|rest| {
                rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect()
            })
            .filter(|key: &String| known.get(key) != current.get(key))
            .collect();
        keys.sort();
        keys.dedup();
        keys
    }

    /// The first instance, as the last cycle left it.
    #[cfg(test)]
    pub(crate) fn instance_for_tests(&self) -> Value {
        lock(&self.instances)[0].clone()
    }

    pub fn stop(&self) {
        self.stop.cancel();
    }

    fn params(&self) -> Params {
        let rust_log = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".into());
        let announce_timeout = lock(&self.watch_rules)
            .iter()
            .map(|rule| rule.announce)
            .fold(DEFAULT_ANNOUNCE, f64::max);
        Params { announce_timeout, info_capable: global_rust_log_level(&rust_log) <= Level::Info }
    }

    // -----------------------------------------------------------------------------------
    // Configuration
    // -----------------------------------------------------------------------------------

    /// Reads the default configuration of the app and the rules file.
    pub fn load_configs(&self) {
        let settings = self.config.settings();

        match std::fs::read_to_string(&settings.defaults_file) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(data) => {
                    *lock(&self.defaults) = default_config_of(data);
                    self.log.log(
                        &format!("Defaults loaded from {}", settings.defaults_file.display()),
                        "start",
                    );
                }
                Err(e) => {
                    *lock(&self.defaults) = json!({});
                    self.log.log(
                        &format!(
                            "Defaults file {} is not valid JSON (Error: {e})",
                            settings.defaults_file.display()
                        ),
                        "error",
                    );
                }
            },
            Err(_) => self.log.log(
                &format!("Defaults file {} not found", settings.defaults_file.display()),
                "error",
            ),
        }

        match std::fs::read_to_string(&settings.rules_file) {
            Ok(text) => {
                let (rules, problems) = parse_rules(&text);
                for problem in problems {
                    match problem {
                        RuleProblem::Invalid(line) => {
                            self.log.log(&format!("Invalid rule skipped: {line}"), "denied");
                        }
                        RuleProblem::Syntax { line, error } => {
                            self.log.log(&format!("Rule syntax error: {line} ({error})"), "error");
                        }
                    }
                }
                *lock(&self.rules) = Arc::new(rules);
                self.log
                    .log(&format!("Rules loaded from {}", settings.rules_file.display()), "start");
            }
            Err(_) => self
                .log
                .log(&format!("Rules file {} not found", settings.rules_file.display()), "error"),
        }

        self.load_watch_rules();
    }

    /// Reads the watcher rules file; without one, the watcher keeps its original behaviour.
    pub fn load_watch_rules(&self) {
        let path = self.config.settings().watcher_rules_file;
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| {
            self.log.log(
                &format!("Watcher rules file {} not found, default rules used", path.display()),
                "warning",
            );
            DEFAULT_WATCH_RULES.to_string()
        });
        let (rules, problems) = parse_watch_rules(&text);
        for problem in problems {
            let (line, error) = match problem {
                RuleProblem::Syntax { line, error } => (line, error),
                RuleProblem::Invalid(line) => (line, "invalid".to_string()),
            };
            self.log.log(&format!("Watcher rule skipped: {line} ({error})"), "error");
        }
        if rules.is_empty() {
            self.log.log("No watcher rule: the log watcher will not act", "warning");
        }
        for key in RETIRED_WATCHER_KEYS {
            if std::env::var_os(key).is_some() {
                self.log.log(
                    &format!("{key} is ignored: set it on each watcher rule instead"),
                    "warning",
                );
            }
        }
        self.log.log(
            &format!("{} watcher rule(s) loaded from {}", rules.len(), path.display()),
            "start",
        );
        *lock(&self.watch_rules) = Arc::new(rules);
    }

    fn save_watcher_state(&self) {
        let path = self.config.settings().check_logs_file;
        self.log.log(&format!("Saving logs state to {}", path.display()), "trace");
        let saved = lock(&self.watcher).save(&path);
        if let Err(e) = saved {
            self.log.log(&format!("Error: {e}"), "error");
        }
    }

    // -----------------------------------------------------------------------------------
    // Instances
    // -----------------------------------------------------------------------------------

    /// The torrent of an entry of the log watcher: by id, else by name.
    fn find(&self, key: &str) -> Option<Value> {
        let list = lock(&self.instances);
        list.iter()
            .find(|i| id_text(&id_of(i)) == key)
            .or_else(|| list.iter().find(|i| name_str(i) == key))
            .cloned()
    }

    /// The watcher used to know the torrents by their name: what it saved then goes to the id of
    /// the torrent. When several have that name, to the one that has the tags of the watcher.
    fn adopt_names(&self) {
        let mut renamed = false;
        {
            let list = lock(&self.instances);
            let mut watcher = lock(&self.watcher);
            let ids: HashSet<String> = list.iter().map(|i| id_text(&id_of(i))).collect();
            let names: Vec<String> =
                watcher.tags.keys().filter(|key| !ids.contains(*key)).cloned().collect();
            for name in names {
                let state = &watcher.tags[&name];
                let put: Vec<&String> = state
                    .active
                    .iter()
                    .flat_map(|active| &active.tags)
                    .chain(state.tagged.iter().flat_map(|tagged| &tagged.tags))
                    .collect();
                let tagged = |i: &&Value| tags_of(i).iter().any(|tag| put.contains(&tag));
                let same = || list.iter().filter(|i| name_str(i) == name);
                if let Some(instance) = same().find(tagged).or_else(|| same().next()) {
                    watcher.rename(&name, &id_text(&id_of(instance)));
                    renamed = true;
                }
            }
        }
        if renamed {
            self.save_watcher_state();
        }
    }

    /// Puts our modified copy of an instance back with the others.
    fn store(&self, instance: &Value) {
        let id = instance.get("id");
        if let Some(slot) = lock(&self.instances).iter_mut().find(|i| i.get("id") == id) {
            *slot = instance.clone();
        }
    }

    fn set_state(instance: &mut Value, state: &str) {
        if let Some(stats) =
            instance.as_object_mut().map(|o| o.entry("stats").or_insert_with(|| json!({})))
        {
            if let Some(stats) = stats.as_object_mut() {
                stats.insert("state".into(), json!(state));
            }
        }
    }

    /// Adds and removes tags (through the app and on our copy). `true` when something changed.
    async fn update_tags(&self, instance: &mut Value, add: &[String], remove: &[String]) -> bool {
        let existing = tags_of(instance);
        let add: Vec<String> = add.iter().filter(|t| !existing.contains(t)).cloned().collect();
        let remove: Vec<String> = remove.iter().filter(|t| existing.contains(t)).cloned().collect();
        if add.is_empty() && remove.is_empty() {
            return false;
        }
        let payload = json!({ "ids": [id_of(instance)], "add_tags": add, "remove_tags": remove });
        if self.backend.request(Method::Post, "grid/tag", Some(payload)).await.is_none() {
            return false;
        }
        let mut tags: Vec<String> = existing.into_iter().filter(|t| !remove.contains(t)).collect();
        tags.extend(add);
        instance["tags"] = json!(tags);
        self.store(instance);
        true
    }

    async fn grid_action(&self, instance: &mut Value, action: &str) -> bool {
        let payload = json!({ "ids": [id_of(instance)] });
        let endpoint = format!("grid/{action}");
        let Some(response) = self.backend.request(Method::Post, &endpoint, Some(payload)).await
        else {
            return false;
        };
        // The app answers "success" even when the only torrent asked for failed
        let failed = response.pointer("/data/failed").and_then(Value::as_array);
        if failed.is_some_and(|failed| !failed.is_empty()) {
            return false;
        }
        Self::set_state(instance, if action == "pause" { "Paused" } else { "Running" });
        self.store(instance);
        true
    }

    // -----------------------------------------------------------------------------------
    // Rules
    // -----------------------------------------------------------------------------------

    /// Reads the instances of the app. The number of instances, `None` when the app did not
    /// answer (the list we have is then kept).
    async fn fetch_instances(&self) -> Option<usize> {
        let started = Instant::now();
        let response = self.backend.request(Method::Get, "instances", None).await?;
        let list_time = started.elapsed();
        let list = response.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
        let count = list.len();
        *lock(&self.instances) = list;
        self.adopt_names();
        *lock(&self.read_time) = list_time;
        Some(count)
    }

    pub async fn process_rules(&self) {
        self.log.log("Starting process_rules cycle", "trace");
        let Some(count) = self.fetch_instances().await else {
            self.log.log("process_rules aborted: no response from instances endpoint", "trace");
            return;
        };
        if count == 0 {
            return;
        }
        let mut stale = false;
        let mut fetched = Instant::now();

        let rules = lock(&self.rules).clone();
        let defaults = lock(&self.defaults).clone();
        let settings = self.config.settings();
        let Some(sample) = fields_of(&lock(&self.instances)) else {
            return;
        };

        for rule in rules.iter() {
            // The instances may have been changed by hand meanwhile: they are read again after a
            // rule that was much slower than usual, and when they get too old
            if stale || fetched.elapsed() > age_limit(*lock(&self.read_time)) {
                self.fetch_instances().await;
                stale = false;
                fetched = Instant::now();
            }
            let started = Instant::now();
            let mut acted = false;
            if !self.validate_rule_keys(rule, &sample, &defaults) {
                continue;
            }
            let count = lock(&self.instances).len();
            for index in 0..count {
                if self.stop.is_cancelled() {
                    return;
                }
                // The instance is only read under the lock (nothing is awaited there): it is
                // copied when a rule matches, not once per rule and per instance
                let (mut instance, used) = {
                    let list = lock(&self.instances);
                    let Some(current) = list.get(index) else {
                        break;
                    };
                    if current.get("_deleted").and_then(Value::as_bool).unwrap_or(false) {
                        continue;
                    }
                    if !is_action_valid(&rule.action, &state_of(current)) {
                        continue;
                    }
                    if settings.tor_keep_last && self.is_last_of_tracker(&list, current, rule) {
                        continue;
                    }

                    let mut used = Vec::new();
                    let context = EvalContext { instance: current, defaults: &defaults };
                    if !rule.expr.eval(&context, &mut lock(&self.random), &mut used) {
                        continue;
                    }
                    (current.clone(), used)
                };
                acted = true;
                self.apply_action(&mut instance, rule, &used, &defaults, &settings).await;
            }
            if lock(&self.rule_times).record(started.elapsed(), acted) {
                stale = true;
            }
        }
    }

    /// `TOR_KEEP_LAST`: a `stop` or `delete` is skipped for the last instance of its tracker.
    fn is_last_of_tracker(&self, list: &[Value], current: &Value, rule: &Rule) -> bool {
        if !matches!(rule.action.as_str(), "stop" | "delete") {
            return false;
        }
        let announce = announce_of(current);
        let deleted = |i: &Value| i.get("_deleted").and_then(Value::as_bool).unwrap_or(false);
        let same = list.iter().filter(|i| !deleted(i) && announce_of(i) == announce).count();
        if same > 1 {
            return false;
        }
        self.log.log(
            &format!(
                "TOR_KEEP_LAST triggered: skipping action '{}' for instance {}.",
                rule.action,
                id_of(current)
            ),
            "trace",
        );
        true
    }

    fn validate_rule_keys(&self, rule: &Rule, sample: &Value, defaults: &Value) -> bool {
        for key in &rule.default_keys {
            if get_path(defaults, key).is_none() {
                self.log.log(
                    &format!("default_config key 'default_config.{key}' not found"),
                    "f_error",
                );
                return false;
            }
        }
        for key in &rule.instance_keys {
            if get_path(sample, key).is_none() {
                self.log.log(&format!("Instance key '{key}' not found"), "f_error");
                return false;
            }
        }
        true
    }

    fn purge_random(&self, used: &[String]) {
        lock(&self.random).clear(used);
    }

    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    async fn apply_action(
        &self,
        instance: &mut Value,
        rule: &Rule,
        used: &[String],
        defaults: &Value,
        settings: &crate::config::Settings,
    ) {
        let id = id_of(instance);
        let assign = rule.assign.as_str();
        let dry = settings.dry_run;
        self.log.log(&format!("Rule applied: {}", rule.raw), "task");
        self.log.log(&format!("Torrent name : {}", name_of(instance)), "f_data");

        match rule.action.as_str() {
            "addtags" | "removetags" => {
                let adding = rule.action == "addtags";
                let wanted = split_list(assign);
                let existing = tags_of(instance);
                let changes: Vec<String> =
                    wanted.into_iter().filter(|t| existing.contains(t) != adding).collect();
                if changes.is_empty() {
                    return;
                }
                let (add, remove) = if adding { (changes, vec![]) } else { (vec![], changes) };
                if dry {
                    let verb = if adding { "add tags to" } else { "remove tags from" };
                    self.log.log(
                        &format!("Would {verb} ID='{id}' TAGS='{add:?}{remove:?}'"),
                        "f_recycle",
                    );
                } else if self.update_tags(instance, &add, &remove).await {
                    let done = if adding { "added" } else { "removed" };
                    self.log.log(&format!("Tags {done} ({assign})"), "f_success");
                    self.purge_random(used);
                } else {
                    let verb = if adding { "add" } else { "remove" };
                    self.log.log(
                        &format!("Failed to {verb} tags ({assign}) for instance {id}"),
                        "f_error",
                    );
                }
            }
            "update" => {
                let Some((left, right)) = assign.split_once('=') else {
                    self.log.log(&format!("update: invalid assign '{assign}'"), "warning");
                    return;
                };
                let Some(key) = left.trim().strip_prefix("config.") else {
                    self.log.log(&format!("update: invalid assign '{assign}'"), "warning");
                    return;
                };
                let key = key.trim().to_string();
                let value = assignment_value(right.trim().trim_end_matches(';'), defaults);

                // Only the change: the instance was read some time ago, sending all its settings
                // back would undo what was changed in the app since
                let payload = json!({ key.as_str(): value.clone() });
                if dry {
                    self.log.log(
                        &format!("Would patch config ID='{id}' PAYLOAD='{payload}'"),
                        "f_recycle",
                    );
                } else if self
                    .backend
                    .request(
                        Method::Patch,
                        &format!("instances/{}/config", id_text(&id)),
                        Some(payload),
                    )
                    .await
                    .is_some()
                {
                    if !instance.get("config").is_some_and(Value::is_object) {
                        instance["config"] = json!({});
                    }
                    instance["config"][key.as_str()] = value;
                    self.store(instance);
                    self.log.log(&format!("Patch succeeded ({assign})"), "f_success");
                    self.purge_random(used);
                } else {
                    self.log.log("Patch failed", "f_error");
                }
            }
            "start" => {
                let payload = json!({
                    "torrent": instance.get("torrent").cloned().unwrap_or_else(|| json!({})),
                    "config": {},
                });
                if dry {
                    self.log.log(&format!("Would start ID='{id}'"), "f_recycle");
                } else if self
                    .backend
                    .request(Method::Post, &format!("faker/{}/start", id_text(&id)), Some(payload))
                    .await
                    .is_some()
                {
                    Self::set_state(instance, "Running");
                    self.store(instance);
                    self.log.log("Start succeeded", "f_success");
                    self.purge_random(used);
                }
            }
            action @ ("stop" | "pause" | "resume") => {
                if dry {
                    self.log.log(&format!("Would {action} ID='{id}'"), "f_recycle");
                    return;
                }
                let (endpoint, payload, state) = match action {
                    "stop" => (format!("faker/{}/stop", id_text(&id)), None, "Stopped"),
                    "pause" => ("grid/pause".to_string(), Some(json!({ "ids": [id] })), "Paused"),
                    _ => ("grid/resume".to_string(), Some(json!({ "ids": [id] })), "Running"),
                };
                if self.backend.request(Method::Post, &endpoint, payload).await.is_some() {
                    Self::set_state(instance, state);
                    self.store(instance);
                    let mut label = action.to_string();
                    label[..1].make_ascii_uppercase();
                    self.log.log(&format!("{label} succeeded"), "f_success");
                    self.purge_random(used);
                }
            }
            "delete" => self.delete(instance, assign, used, settings).await,
            _ => {}
        }
    }

    async fn delete(
        &self,
        instance: &mut Value,
        assign: &str,
        used: &[String],
        settings: &crate::config::Settings,
    ) {
        let id = id_of(instance);
        let dry = settings.dry_run;

        if assign.contains("instance") {
            if dry {
                self.log.log(&format!("Would delete ID='{id}'"), "f_recycle");
            } else if self
                .backend
                .request(Method::Delete, &format!("instances/{}?force=true", id_text(&id)), None)
                .await
                .is_some()
            {
                instance["_deleted"] = json!(true);
                self.store(instance);
                self.log.log("Delete succeeded", "f_success");
                self.purge_random(used);
            }
        }

        let archive = assign.contains("archive");
        let watchfile = assign.contains("watchfile");
        if !(archive || watchfile) {
            return;
        }
        let hash = info_hash_hex(instance);
        if hash.is_empty() {
            return;
        }
        let files = self.backend.request(Method::Get, "watch/files", None).await;
        let files = files
            .as_ref()
            .and_then(|r| r.get("data"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        for file in
            files.iter().filter(|f| f.get("info_hash").and_then(Value::as_str) == Some(&hash))
        {
            let filename = file.get("filename").and_then(Value::as_str).unwrap_or_default();
            let path = file.get("path").and_then(Value::as_str).unwrap_or_default();

            // An empty folder turns the archive off. Otherwise the file is only deleted once its
            // copy is made: it would be lost for good
            let kept = archive
                && !settings.archive_folder.is_empty()
                && !self.archive_file(filename, path, settings);
            if watchfile && kept {
                self.log.log(&format!("File '{filename}' not archived: not deleted"), "f_error");
            } else if watchfile {
                if dry {
                    self.log
                        .log(&format!("Would delete file '{filename}' at '{path}'"), "f_recycle");
                } else if self
                    .backend
                    .request(Method::Delete, &format!("watch/files?path={}", quote(filename)), None)
                    .await
                    .is_some()
                {
                    self.log.log("Delete succeeded", "f_success");
                } else {
                    self.log.log("Failed to delete file", "f_error");
                }
            }
        }
    }

    /// Copies a torrent file to the archive folder, under another name when its own is taken.
    /// Whether the copy is made (or would be, in a dry run).
    fn archive_file(&self, filename: &str, path: &str, settings: &crate::config::Settings) -> bool {
        let Some(base) = Path::new(filename).file_name() else {
            return false;
        };
        let folder = Path::new(&settings.archive_folder);
        let destination = free_name(folder, base);
        if settings.dry_run {
            self.log.log(
                &format!("Would archive file '{filename}' to '{}'", destination.display()),
                "f_recycle",
            );
            return true;
        }
        let copied = std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::copy(path, &destination).map(|_| ()));
        match copied {
            Ok(()) => {
                self.log.log(&format!("Torrent archived {}", destination.display()), "f_saving");
                true
            }
            Err(error) => {
                // No half-written copy (full disk): the name was free, the file is ours
                let _ = std::fs::remove_file(&destination);
                self.log.log(&format!("Failed to archive {path}: {error}"), "f_error");
                false
            }
        }
    }

    // -----------------------------------------------------------------------------------
    // Log watcher
    // -----------------------------------------------------------------------------------

    fn should_stop(&self) -> bool {
        self.stop.is_cancelled() || lock(&self.watcher_stop).is_cancelled()
    }

    pub fn is_watcher_running(&self) -> bool {
        lock(&self.watcher_task).as_ref().is_some_and(|task| !task.is_finished())
    }

    /// `None` while it runs or when it was stopped, the error when it died.
    pub fn watcher_error(&self) -> Option<String> {
        if self.watcher_crashed.load(Ordering::Relaxed) {
            return Some(lock(&self.watcher_error).clone().unwrap_or_else(|| "crashed".into()));
        }
        None
    }

    pub fn start_watcher(self: &Arc<Self>) {
        if self.is_watcher_running() {
            return;
        }
        let token = CancellationToken::new();
        *lock(&self.watcher_stop) = token.clone();
        self.watcher_crashed.store(false, Ordering::Relaxed);

        let engine = Arc::clone(self);
        let inner = tokio::spawn({
            let engine = Arc::clone(&engine);
            async move { engine.watch_logs(token).await }
        });
        let supervisor = tokio::spawn(async move {
            if let Err(error) = inner.await {
                if error.is_panic() {
                    *lock(&engine.watcher_error) = Some(error.to_string());
                    engine.watcher_crashed.store(true, Ordering::Relaxed);
                }
            }
        });
        *lock(&self.watcher_task) = Some(supervisor);
        self.log.log("Log Watcher started", "start");
    }

    pub async fn stop_watcher(&self) {
        if !self.is_watcher_running() {
            return;
        }
        lock(&self.watcher_stop).cancel();
        let task = lock(&self.watcher_task).take();
        if let Some(task) = task {
            let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
        }
        self.log.log("Log Watcher stopped", "finish");
    }

    async fn sleep_unless_stopped(&self, token: &CancellationToken, delay: Duration) -> bool {
        tokio::select! {
            () = self.stop.cancelled() => true,
            () = token.cancelled() => true,
            () = tokio::time::sleep(delay) => false,
        }
    }

    async fn watch_logs(self: Arc<Self>, token: CancellationToken) {
        self.log.log("Starting logs_watcher_thread", "trace");
        let mut next_check = Instant::now();
        while !self.should_stop() {
            match self.backend.logs().await {
                Ok(mut stream) => loop {
                    let item = tokio::select! {
                        () = self.stop.cancelled() => return,
                        () = token.cancelled() => return,
                        item = tokio::time::timeout(STREAM_SILENCE, stream.next()) => item,
                    };
                    match item {
                        // Nothing for a minute: check the expirations and reconnect
                        Err(_) => {
                            self.check_expirations().await;
                            break;
                        }
                        Ok(None) => break,
                        Ok(Some(Ok(line))) => {
                            // Goes through every torrent: not at each of the many lines
                            if Instant::now() >= next_check {
                                self.check_expirations().await;
                                next_check = Instant::now() + EXPIRATION_CHECK_INTERVAL;
                            }
                            if let Some(data) = line.strip_prefix("data:") {
                                self.handle_log_event(data.trim()).await;
                            }
                        }
                        Ok(Some(Err(error))) => {
                            self.log.log(&format!("logs stream error: {error}"), "trace");
                            break;
                        }
                    }
                },
                Err(error) => {
                    self.log.log(
                        &format!("logs_watcher_thread exception encountered: {error}"),
                        "trace",
                    );
                }
            }
            if self.sleep_unless_stopped(&token, RECONNECT_DELAY).await {
                return;
            }
        }
    }

    /// One line of the log stream of the app (`{"level", "message"}`).
    pub async fn handle_log_event(&self, json_text: &str) {
        let Ok(mut event) = serde_json::from_str::<LogEvent>(json_text) else {
            return;
        };
        if !event.message.contains('[') {
            return;
        }
        let params = self.params();
        let timestamp = now();
        let rules = lock(&self.watch_rules).clone();

        // Only the torrent of the line is copied (not every torrent at each line), and outside
        // the lock of the watcher
        let Some((name, _)) = crate::watcher::extract_bracket(&event.message) else {
            return;
        };
        let torrent = {
            let list = lock(&self.instances);
            let found = event.instance_id.as_ref().map_or_else(
                || list.iter().find(|i| name_str(i) == name),
                |id| list.iter().find(|i| id_text(&id_of(i)) == *id),
            );
            found.cloned()
        };
        if event.instance_id.is_none() {
            event.instance_id = torrent.as_ref().map(|i| id_text(&id_of(i)));
        }
        let lookup = |_: &str| torrent.clone();

        let outcome = lock(&self.watcher).on_event(&event, &lookup, &rules, &params, timestamp);
        if outcome.save {
            self.save_watcher_state();
        }
        let key = event.instance_id.unwrap_or_else(|| name.clone());
        // Tags first, then the pause or stop (which has its own)
        for trigger in outcome.tagging.iter().chain(&outcome.trigger) {
            if !self.watcher_act(&key, trigger).await {
                lock(&self.watcher).action_failed(&key, &name, trigger, timestamp);
                self.save_watcher_state();
            }
        }
    }

    pub async fn check_expirations(&self) {
        let timestamp = now();
        let params = self.params();
        let outcome = {
            let instances = lock(&self.instances);
            if instances.is_empty() {
                return;
            }
            let known: HashSet<String> = instances.iter().map(|i| id_text(&id_of(i))).collect();
            drop(instances);
            lock(&self.watcher).expire(&known, &params, timestamp)
        };
        if outcome.save {
            self.save_watcher_state();
        }
        for revert in outcome.revert {
            self.log.log("Watcher action ended. Try to undo it and remove tags", "watcher");
            self.watcher_revert(&revert).await;
        }
    }

    /// `faker/<id>/start`, with the torrent and no change of its configuration.
    async fn start_instance(&self, instance: &mut Value) -> bool {
        let id = id_of(instance);
        let payload = json!({
            "torrent": instance.get("torrent").cloned().unwrap_or_else(|| json!({})),
            "config": {},
        });
        let path = format!("faker/{}/start", id_text(&id));
        if self.backend.request(Method::Post, &path, Some(payload)).await.is_none() {
            return false;
        }
        Self::set_state(instance, "Running");
        self.store(instance);
        true
    }

    async fn stop_instance(&self, instance: &mut Value) -> bool {
        let path = format!("faker/{}/stop", id_text(&id_of(instance)));
        if self.backend.request(Method::Post, &path, None).await.is_none() {
            return false;
        }
        Self::set_state(instance, "Stopped");
        self.store(instance);
        true
    }

    /// Does what a watcher rule asks to the torrent `key` (see [`Self::find`]). `false` when it
    /// could not be done.
    async fn watcher_act(&self, key: &str, trigger: &Trigger) -> bool {
        // A torrent added since the last pass of the rules is not in the list yet
        let mut found = self.find(key);
        if found.is_none() {
            self.fetch_instances().await;
            found = self.find(key);
        }
        let Some(mut instance) = found else {
            self.log.log(&format!("Watcher: torrent '{key}' not found"), "error");
            return false;
        };
        let tag = name_of(&instance);
        let state = state_of(&instance);
        let action = trigger.action.as_str();
        if !is_action_valid(action, &state) {
            self.log
                .log(&format!("Watcher {action} skipped for '{tag}' (state: {state})"), "trace");
            return false;
        }
        let settings = self.config.settings();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let lasting = if trigger.duration > 0.0 {
            format!("for {}", format_duration(trigger.duration as u64))
        } else {
            "for good".to_string()
        };
        self.log.log(
            &format!(
                "Watcher rule R{} matched (x{}). Try to {action} {lasting} and add tags",
                trigger.rule, trigger.strikes
            ),
            "watcher",
        );
        self.log.log(&format!("Torrent name : {tag}"), "f_marked");
        self.log.log(&trigger.detail, "f_data");

        let tags = trigger.tags.join(", ");
        if settings.dry_run {
            self.log.log(&format!("Would {action} '{tag}' and addtags '{tags}'"), "f_recycle");
            return true;
        }
        let done = match trigger.action {
            WatchAction::Pause => self.grid_action(&mut instance, "pause").await,
            WatchAction::Stop => self.stop_instance(&mut instance).await,
            WatchAction::AddTags => true,
        };
        if !done {
            self.log.log(&format!("Watcher {action} failed"), "f_error");
            return false;
        }
        if trigger.action != WatchAction::AddTags {
            let mut label = action.to_string();
            label[..1].make_ascii_uppercase();
            self.log.log(&format!("{label} succeeded"), "f_success");
        }
        if self.update_tags(&mut instance, &trigger.tags, &[]).await {
            self.log.log(&format!("Tags applied ({tags})"), "f_success");
        }
        // A pause or a stop is done, with or without its tags
        let applied = tags_of(&instance);
        trigger.action != WatchAction::AddTags || trigger.tags.iter().all(|t| applied.contains(t))
    }

    /// Undoes what the watcher did to a torrent: resume, start, and remove its tags.
    async fn watcher_revert(&self, revert: &Revert) {
        let Some(mut instance) = self.find(&revert.torrent) else {
            return;
        };
        let name = name_of(&instance);
        self.log.log(&format!("Torrent name : {name}"), "f_marked");
        let undo = revert.action.revert();
        let tags = revert.tags.join(", ");
        if self.config.settings().dry_run {
            self.log.log(&format!("Would {undo} '{name}' and removetags '{tags}'"), "f_recycle");
            return;
        }

        let state = state_of(&instance);
        let undone = match revert.action {
            WatchAction::Pause if is_action_valid("resume", &state) => {
                Some(self.grid_action(&mut instance, "resume").await)
            }
            WatchAction::Stop if is_action_valid("start", &state) => {
                Some(self.start_instance(&mut instance).await)
            }
            _ => None,
        };
        match undone {
            Some(true) => {
                let mut label = undo.to_string();
                label[..1].make_ascii_uppercase();
                self.log.log(&format!("{label} succeeded"), "f_success");
            }
            Some(false) => self.log.log(&format!("{undo} failed"), "f_error"),
            None => {}
        }
        if self.update_tags(&mut instance, &[], &revert.tags).await {
            self.log.log(&format!("Tags removed ({tags})"), "f_success");
        }
    }

    /// Forgets the strikes of a torrent, removes the tags of the watcher and undoes its action
    /// (resume a paused torrent, start a torrent the watcher stopped).
    pub async fn clear_strike_and_resume(&self, tag: &str) -> bool {
        let cleared = lock(&self.watcher).clear(tag);
        if let Some(state) = &cleared {
            self.save_watcher_state();
            let name = if state.name.is_empty() { tag } else { &state.name };
            self.log.log(&format!("Strikes manually cleared for tag : {name}"), "warning");
        }
        let Some(mut instance) = self.find(tag) else {
            return false;
        };
        let id = id_of(&instance);
        let (active, tagged) = cleared.map_or_default(|state| (state.active, state.tagged));

        let mut watcher_tags = active.as_ref().map_or_default(|active| active.tags.clone());
        watcher_tags.extend(tagged.into_iter().flat_map(|tagged| tagged.tags));
        let tags: Vec<String> = tags_of(&instance)
            .into_iter()
            .filter(|t| t.starts_with("Err ") || watcher_tags.contains(t))
            .collect();
        if !tags.is_empty() && self.update_tags(&mut instance, &[], &tags).await {
            self.log.log(
                &format!("Tags deleted ({}) for instance ID : {id}", tags.join(", ")),
                "f_success",
            );
        }

        let state = state_of(&instance);
        if active.is_some_and(|active| active.action == WatchAction::Stop)
            && is_action_valid("start", &state)
        {
            if self.start_instance(&mut instance).await {
                self.log.log(&format!("Start sent for instance ID : {id}"), "f_success");
                return true;
            }
            return false;
        }
        if !is_action_valid("resume", &state) {
            self.log
                .log(&format!("Resume skipped for instance ID : {id} (state: {state})"), "trace");
            return true;
        }
        if self.grid_action(&mut instance, "resume").await {
            self.log.log(&format!("Resume sent for instance ID : {id}"), "f_success");
            return true;
        }
        false
    }

    pub fn watcher_snapshot(&self) -> Value {
        lock(&self.watcher).snapshot(&self.params(), now())
    }

    // -----------------------------------------------------------------------------------
    // Main loop
    // -----------------------------------------------------------------------------------

    async fn wait(&self, seconds: u64) -> bool {
        tokio::select! {
            () = self.stop.cancelled() => true,
            () = tokio::time::sleep(Duration::from_secs(seconds)) => false,
        }
    }

    pub async fn run(self: Arc<Self>) {
        self.log.log("Starting Rustatio++ daemon", "start");
        self.load_configs();

        let settings = self.config.settings();
        let mut interval = settings.refresh_interval;
        if interval == 0 {
            let defaults = lock(&self.defaults).clone();
            if defaults.as_object().is_some_and(|o| !o.is_empty()) {
                interval =
                    get_path(&defaults, "scrape_interval").and_then(Value::as_u64).unwrap_or(60);
            }
        }
        let wait_after = interval.saturating_sub(INITIAL_INTERVAL);
        self.log.log(&format!("REFRESH INTERVAL : {}s", wait_after + INITIAL_INTERVAL), "data");

        if settings.logs_watcher {
            self.start_watcher();
        }

        while !self.stop.is_cancelled() {
            if self.backend.health().await {
                break;
            }
            self.log.log(&format!("Rustatio++ not ready. Retry in {INITIAL_INTERVAL}s"), "warning");
            if self.wait(INITIAL_INTERVAL).await {
                return;
            }
        }

        loop {
            if self.wait(INITIAL_INTERVAL).await {
                break;
            }
            let settings = self.config.settings();
            if !settings.logfile.is_empty()
                && settings.logfile != "/dev/null"
                && !Path::new(&settings.logfile).exists()
            {
                self.log.set_file(&settings.logfile);
                self.log.log("Log recreated automatically", "start");
                self.load_configs();
            }

            self.process_rules().await;
            if settings.logs_watcher {
                self.check_expirations().await;
            }

            if self.wait(wait_after).await {
                break;
            }
        }
        self.log.log("Rustatio++ daemon stopped", "finish");
    }
}

/// The first instance, completed with the fields that only other ones have.
///
/// A comment, a creation date or a time left is not there for every torrent. A condition on a field
/// that no instance has is a mistake.
pub fn fields_of(instances: &[Value]) -> Option<Value> {
    let (first, others) = instances.split_first()?;
    let mut fields = first.clone();
    for other in others {
        add_fields(&mut fields, other);
    }
    Some(fields)
}

fn add_fields(fields: &mut Value, other: &Value) {
    let Value::Object(other_fields) = other else {
        return;
    };
    if fields.is_null() {
        *fields = other.clone();
        return;
    }
    if let Value::Object(map) = fields {
        for (key, value) in other_fields {
            match map.get_mut(key) {
                Some(field) => add_fields(field, value),
                None => {
                    map.insert(key.clone(), value.clone());
                }
            }
        }
    }
}

/// Ids are numbers or strings; in a URL, no quotes.
fn id_text(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_much_slower_than_the_average_is_noticed() {
        let ms = Duration::from_millis;
        let mut times = RuleTimes::default();
        // Not enough rules timed yet: no judgment
        assert!(!times.record(ms(500), false));
        for _ in 0..10 {
            times.record(ms(100), false);
        }
        assert!(!times.record(ms(100), false));
        assert!(!times.record(ms(140), false), "+40 % is normal");
        assert!(times.record(ms(400), false), "far above +50 %");
        // Tiny durations are never slow, whatever the ratio
        let mut quick = RuleTimes::default();
        for _ in 0..10 {
            quick.record(Duration::from_micros(10), false);
        }
        assert!(!quick.record(ms(15), false));
    }

    #[test]
    fn rules_with_and_without_action_have_their_own_average() {
        let ms = Duration::from_millis;
        let mut times = RuleTimes::default();
        for _ in 0..10 {
            times.record(ms(30), false);
            times.record(ms(300), true);
        }
        // 60 ms is slow for a rule that does not act (average 30 ms), nothing for one that does
        let mut other = RuleTimes { idle: Window::default(), acting: Window::default() };
        for _ in 0..10 {
            other.record(ms(30), false);
            other.record(ms(300), true);
        }
        assert!(other.record(ms(60), false));
        assert!(!times.record(ms(60), true));
        // 320 ms is normal for a rule that acts, far too much for one that does not
        assert!(!times.record(ms(320), true));
        assert!(times.record(ms(320), false));
        assert!(times.record(ms(700), true));
    }

    #[test]
    fn the_average_only_looks_at_the_last_hundred_rules() {
        let ms = Duration::from_millis;
        let mut times = Window::default();
        for _ in 0..Window::SIZE {
            times.record(ms(10));
        }
        // The app is slow for good: after 100 rules this is the new normal
        for _ in 0..Window::SIZE {
            times.record(ms(200));
        }
        assert_eq!(times.recent.len(), Window::SIZE);
        assert_eq!(times.average(), ms(200));
        assert!(!times.record(ms(250)));
    }

    #[test]
    fn the_age_limit_follows_the_time_of_a_reading() {
        let ms = Duration::from_millis;
        assert_eq!(age_limit(ms(5)), Duration::from_secs(1));
        assert_eq!(age_limit(ms(60)), ms(1200));
        assert_eq!(age_limit(ms(400)), Duration::from_secs(8));
        assert_eq!(age_limit(Duration::from_secs(3)), Duration::from_secs(10));
    }

    #[test]
    fn actions_depend_on_the_state() {
        assert!(is_action_valid("start", "Stopped"));
        assert!(!is_action_valid("start", "Running"));
        assert!(is_action_valid("stop", "Stopping"));
        assert!(is_action_valid("pause", "Running"));
        assert!(!is_action_valid("pause", "Paused"));
        assert!(is_action_valid("resume", "Paused"));
        assert!(is_action_valid("delete", "Anything"));
        assert!(!is_action_valid("explode", "Running"));
    }

    #[test]
    fn assignments_are_typed() {
        let defaults = json!({ "upload_rate": 12.5 });
        assert_eq!(assignment_value("default_config.upload_rate", &defaults), json!(12.5));
        assert_eq!(assignment_value("default_config.missing", &defaults), Value::Null);
        assert_eq!(assignment_value("TRUE", &defaults), json!(true));
        assert_eq!(assignment_value("null", &defaults), Value::Null);
        assert_eq!(assignment_value("'a b'", &defaults), json!("a b"));
        assert_eq!(assignment_value("42", &defaults), json!(42));
        assert_eq!(assignment_value("1.5", &defaults), json!(1.5));
        assert_eq!(assignment_value("raw", &defaults), json!("raw"));
    }

    #[test]
    fn tags_come_as_a_list_or_a_string() {
        assert_eq!(tags_of(&json!({ "tags": ["a", "b"] })), vec!["a", "b"]);
        assert_eq!(tags_of(&json!({ "tags": "a, b ,," })), vec!["a", "b"]);
        assert_eq!(tags_of(&json!({ "tags": null })), Vec::<String>::new());
    }

    #[test]
    fn the_info_hash_is_hex() {
        let instance = json!({ "torrent": { "info_hash": [0, 15, 255] } });
        assert_eq!(info_hash_hex(&instance), "000fff");
    }

    #[test]
    fn file_names_are_quoted() {
        assert_eq!(quote("a b/ç.torrent"), "a%20b/%C3%A7.torrent");
    }
}
