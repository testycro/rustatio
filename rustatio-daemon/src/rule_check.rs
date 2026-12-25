//! Looks for conflicts and inconsistencies in the rules of the daemon, without running them.
//!
//! The rules are read by the parser of the engine and their conditions are evaluated by its
//! code. A condition only tells apart a few situations (`stats.seeders <= 2` cares about "up to
//! 2" and "above 2"): the check builds every combination of the situations that the rules can
//! tell apart, and applies the rules to each one, cycle after cycle, as the engine does. A
//! torrent whose situation does not change must end up left alone: when rules keep acting on it
//! for ever, they undo each other or repeat themselves.
//!
//! Tags put by the rules are first studied in the combinations the rules can lead to by
//! themselves, from a torrent without any of them; [`Finding::path`] tells how. Then in all the
//! others, since the user can add or remove a tag at any time (`by_hand`). When there
//! are too many combinations, a large sample is followed instead ([`Report::complete`] is then
//! `false`, and what needs a full study is not reported).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use rustatio_core::FakerConfig;
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::engine::{assignment_value, is_action_valid, split_list};
use crate::rules::{
    get_path, parse_rules, EvalContext, Expr, RandomCache, Rule, RuleProblem, Term,
};
use crate::watch_rules::{parse_watch_rules, WatchAction};

/// Above this number of combinations, a sample is studied.
const MAX_NODES: usize = 1_500_000;
/// Combinations tried to know whether the condition of one rule can be true.
const MAX_RULE_NODES: usize = 400_000;
/// Torrents followed by a sample, and changes of situation of each one.
const SAMPLE_WALKS: usize = 20_000;
const SAMPLE_CHANGES: usize = 8;
/// Random thresholds (`1.8 - 2.4`) are tried at their low end, middle and high end.
const DRAWS: [f64; 3] = [0.0, 0.5, 1.0];
/// Conflicts of one kind shown at most, and those that get a proposed change.
const MAX_SAME_KIND: usize = 12;
const MAX_FIXED: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// One problem. `code` says which; the texts are written by the interface.
#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub code: &'static str,
    pub severity: Severity,
    /// Numbers of the rules concerned (see [`Report::rules`]).
    pub rules: Vec<usize>,
    /// Values quoted by the text.
    pub values: Map<String, Value>,
    /// A torrent on which it happens: `[path, value]`.
    pub example: Vec<(String, Value)>,
    /// The rules that act on this torrent, in order.
    pub steps: Vec<usize>,
    /// How a torrent without any tag of the rules gets there.
    pub path: Vec<Moment>,
    /// Changes of one rule that end the conflict, checked: the user chooses which rule gives way.
    pub fixes: Vec<Fix>,
}

/// One cycle on the way to a conflict.
#[derive(Debug, Clone, Serialize)]
pub struct Moment {
    /// What the rules that acted saw.
    pub example: Vec<(String, Value)>,
    pub steps: Vec<usize>,
    /// Tags of the torrent afterwards.
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Fix {
    pub rule: usize,
    pub text: String,
}

impl Finding {
    fn new(code: &'static str, severity: Severity, rules: Vec<usize>) -> Self {
        Self {
            code,
            severity,
            rules,
            values: Map::new(),
            example: Vec::new(),
            steps: Vec::new(),
            path: Vec::new(),
            fixes: Vec::new(),
        }
    }

    fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.values.insert(key.to_string(), value.into());
        self
    }
}

#[derive(Debug, Serialize)]
pub struct RuleLine {
    /// 1 for the first rule of the file, comments not counted.
    pub number: usize,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub rules: Vec<RuleLine>,
    pub findings: Vec<Finding>,
    /// Combinations studied.
    pub situations: usize,
    /// Every combination was studied.
    pub complete: bool,
}

pub struct Input<'a> {
    pub rules: &'a str,
    pub watch_rules: &'a str,
    /// `default_config` of the app.
    pub defaults: &'a Value,
    /// The first torrent of the app: the engine looks for the fields of the rules on it.
    pub sample: Option<&'a Value>,
}

// ---------------------------------------------------------------------------
// What a torrent looks like, for the rules
// ---------------------------------------------------------------------------

const STATES: [&str; 5] = ["Running", "Stopped", "Paused", "Starting", "Stopping"];
const RUNNING: usize = 0;
const STOPPED: usize = 1;
const PAUSED: usize = 2;
const STARTING: usize = 3;
const STOPPING: usize = 4;

const REASONS: [Option<&str>; 4] =
    [None, Some("no_leechers"), Some("no_seeders"), Some("stop_condition_met")];
const NO_LEECHERS: usize = 1;
const NO_SEEDERS: usize = 2;
const LIMIT: usize = 3;

const STATE_PATH: &str = "stats.state";
const IDLING_PATH: &str = "stats.is_idling";
const REASON_PATH: &str = "stats.idling_reason";
const MET_PATH: &str = "stats.stop_condition_met";

/// State of the torrent in the app. `limit`: one of its stop conditions is reached, so the app
/// holds it as soon as it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Status {
    state: usize,
    reason: usize,
    met: bool,
    limit: bool,
}

impl Status {
    /// The combinations the app can show between two cycles.
    fn all(with_limit: bool) -> Vec<Self> {
        let mut list = Vec::new();
        for limit in [false, true] {
            if limit && !with_limit {
                continue;
            }
            for state in 0..STATES.len() {
                let options: &[(usize, bool)] = match (state, limit) {
                    (RUNNING, false) if with_limit => {
                        &[(0, false), (NO_LEECHERS, false), (NO_SEEDERS, false)]
                    }
                    (RUNNING, true) => &[(LIMIT, true)],
                    (STOPPED, _) if with_limit => &[(0, false), (0, true)],
                    (PAUSED, true) => &[(0, true)],
                    _ => &[(0, false)],
                };
                list.extend(options.iter().map(|&(reason, met)| Self {
                    state,
                    reason,
                    met,
                    limit,
                }));
            }
        }
        list
    }

    /// What the app makes of it before the next cycle.
    const fn settle(mut self) -> Self {
        match self.state {
            STARTING => self.state = RUNNING,
            STOPPING => self.state = STOPPED,
            _ => {}
        }
        if self.state != RUNNING {
            self.reason = 0;
            if self.state == PAUSED {
                self.met = self.limit;
            }
        } else if self.limit {
            self.reason = LIMIT;
            self.met = true;
        } else {
            self.met = false;
            if self.reason == LIMIT {
                self.reason = 0;
            }
        }
        self
    }
}

/// A field read by the rules, and one value for each situation they tell apart.
struct Var {
    path: String,
    values: Vec<Value>,
    /// Changed by an `update` rule.
    set_by_rules: bool,
}

struct TagVar {
    name: String,
    /// Put by a rule: a torrent does not have it to begin with.
    added: bool,
}

/// `path` with `value`, as a JSON document.
fn document(path: &str, value: &Value) -> Value {
    path.rsplit('.').fold(value.clone(), |inner, part| json!({ part: inner }))
}

fn draw_cache(draw: f64) -> RandomCache {
    RandomCache::with_source(Box::new(move |low, high| draw.mul_add(high - low, low)))
}

/// The answer of the engine to `term` when its field has this value.
fn term_answer(term: &Term, path: &str, value: &Value, defaults: &Value, draw: usize) -> bool {
    let instance = document(path, value);
    let context = EvalContext { instance: &instance, defaults };
    Expr::Term(term.clone()).eval(&context, &mut draw_cache(DRAWS[draw]), &mut Vec::new())
}

fn terms_of<'e>(expr: &'e Expr, out: &mut Vec<&'e Term>) {
    match expr {
        Expr::Or(items) | Expr::And(items) => items.iter().for_each(|item| terms_of(item, out)),
        Expr::Not(inner) => terms_of(inner, out),
        Expr::Term(term) => out.push(term),
    }
}

fn path_of(term: &Term) -> &str {
    match term {
        Term::Default { path, .. }
        | Term::Literal { path, .. }
        | Term::Range { path, .. }
        | Term::Contains { path, .. }
        | Term::Number { path, .. }
        | Term::Text { path, .. } => path,
        Term::Tag { .. } => "tags",
        Term::InfoHash { .. } => "torrent.info_hash",
    }
}

const TEXT_FIELDS: [&str; 5] =
    ["torrent.name", "torrent.announce", "torrent.comment", "torrent.created_by", "id"];

/// The fields of the app that are lists of words: nothing else can be found in them.
fn words_of(path: &str) -> Option<Vec<Value>> {
    let words: &[&str] = match path {
        "config.post_stop_action" | "stats.post_stop_action" => {
            &["idle", "stop_seeding", "delete_instance"]
        }
        "config.tracker_error_action" => &["retry", "stop"],
        _ => return None,
    };
    // Kept only when the app knows them, in case they are renamed one day
    let key = path.rsplit('.').next().unwrap_or_default();
    let config = FakerConfig::default();
    let known: Vec<Value> = words
        .iter()
        .map(|word| json!(word))
        .filter(|word| config.with_changes(&json!({ key: word })).is_ok())
        .collect();
    (!known.is_empty()).then_some(known)
}

/// Can this setting be empty (`null`)?
fn is_optional(path: &str) -> bool {
    path.strip_prefix("config.").is_some_and(|key| {
        FakerConfig::default().with_changes(&json!({ key: Value::Null })).is_ok()
            && default_setting(key).is_some()
    }) || path.starts_with("stats.eta_")
        || path == "stats.effective_stop_at_ratio"
}

fn default_setting(key: &str) -> Option<Value> {
    serde_json::to_value(FakerConfig::default()).ok()?.get(key).cloned()
}

/// Is the field a whole number (2 is directly followed by 3)?
fn is_whole(path: &str) -> bool {
    matches!(
        path,
        "stats.seeders"
            | "stats.leechers"
            | "stats.announce_count"
            | "stats.uploaded"
            | "stats.downloaded"
            | "stats.left"
            | "torrent.total_size"
            | "torrent.num_pieces"
            | "torrent.file_count"
            | "torrent.piece_length"
    ) || path.strip_prefix("config.").and_then(default_setting).is_some_and(|value| value.is_u64())
}

fn as_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        _ => None,
    }
}

fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// Values worth trying for a field: one on each side of every value the rules mention.
fn candidates(
    path: &str,
    terms: &[&Term],
    assigned: &[Value],
    defaults: &Value,
    sample: Option<&Value>,
) -> Vec<Value> {
    if let Some(words) = words_of(path) {
        return words;
    }

    let known = sample
        .and_then(|instance| get_path(instance, path))
        .filter(|value| !value.is_null())
        .cloned()
        .or_else(|| path.strip_prefix("config.").and_then(default_setting));
    let mut values = Vec::new();
    if matches!(known, Some(Value::Bool(_))) {
        return vec![json!(false), json!(true)];
    }

    let mut cuts: Vec<f64> = assigned.iter().filter_map(as_number).collect();
    let mut texts: Vec<String> =
        assigned.iter().filter_map(Value::as_str).map(str::to_string).collect();
    let mut needles: Vec<String> = Vec::new();
    let mut booleans = false;
    for term in terms {
        match term {
            Term::Number { value, .. } => cuts.push(*value),
            Term::Range { low, high, .. } => {
                cuts.extend(DRAWS.iter().map(|draw| draw.mul_add(high - low, *low)));
            }
            Term::Default { key, .. } => match get_path(defaults, key) {
                Some(Value::String(text)) => texts.push(text.clone()),
                Some(Value::Bool(_)) => booleans = true,
                other => cuts.extend(other.and_then(as_number)),
            },
            Term::Text { text, bare_number, .. } => match bare_number {
                Some(value) if !matches!(known, Some(Value::String(_))) => cuts.push(*value),
                _ => texts.push(text.clone()),
            },
            Term::Contains { needle, .. } => needles.push(needle.clone()),
            Term::Literal { value, .. } => booleans |= value.is_boolean(),
            Term::Tag { .. } | Term::InfoHash { .. } => {}
        }
    }

    let is_text = TEXT_FIELDS.contains(&path) || matches!(known, Some(Value::String(_)));
    let is_number = matches!(known, Some(Value::Number(_)));
    if booleans && !is_text && !is_number {
        values.extend([json!(false), json!(true)]);
    }
    if !cuts.is_empty() && !is_text {
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        let whole = is_whole(path);
        let mut points = vec![0.0];
        for (index, cut) in cuts.iter().enumerate() {
            let next = cuts.get(index + 1);
            if whole {
                points.extend([cut.floor(), cut.floor() + 1.0, cut.ceil() - 1.0]);
            } else {
                points.push(*cut);
                points.push(next.map_or(cut + 1.0, |next| f64::midpoint(*cut, *next)));
            }
        }
        points.push(cuts[0] / 2.0);
        // None of these fields goes below 0, and percentages stop at 100
        let percent = path.ends_with("_percent")
            || path.ends_with("_progress")
            || path == "stats.torrent_completion";
        points.retain(|value| {
            *value >= 0.0 && (!whole || value.fract() == 0.0) && (!percent || *value <= 100.0)
        });
        points.sort_by(f64::total_cmp);
        points.dedup();
        values.extend(points.into_iter().map(number));
    }
    if !is_number || !texts.is_empty() && cuts.is_empty() {
        if is_number {
            values.push(number(1.0));
        } else if !texts.is_empty() || !needles.is_empty() || is_text {
            values.push(json!("other"));
            values.extend(texts.into_iter().map(Value::String));
        }
    }
    needles.sort_unstable();
    needles.dedup();
    if needles.len() <= 6 {
        for set in 1..(1_usize << needles.len()) {
            let words: Vec<&str> = needles
                .iter()
                .enumerate()
                .filter(|(bit, _)| set >> bit & 1 == 1)
                .map(|(_, needle)| needle.as_str())
                .collect();
            values.push(json!(words.join(" ")));
        }
    } else {
        values.extend(needles.iter().map(|needle| json!(needle)));
        values.push(json!(needles.join(" ")));
    }
    if is_optional(path) || values.is_empty() {
        values.push(Value::Null);
    }
    // Values put by the rules exist whatever their kind
    values.extend(assigned.iter().cloned());
    let mut unique: Vec<Value> = Vec::new();
    for value in values {
        if !unique.contains(&value) {
            unique.push(value);
        }
    }
    unique
}

// ---------------------------------------------------------------------------
// Rules made quick to evaluate
// ---------------------------------------------------------------------------

/// Where a condition reads its field.
#[derive(Debug, Clone, Copy)]
enum Slot {
    Var(usize),
    Tag(usize),
    State,
    Idling,
    Reason,
    Met,
}

/// A condition, with its answer for each value of its field and each draw.
#[derive(Debug)]
enum Fast {
    Or(Vec<Self>),
    And(Vec<Self>),
    Not(Box<Self>),
    Look { slot: Slot, answers: [Vec<bool>; 3] },
}

#[derive(Debug)]
enum Effect {
    AddTags(Vec<usize>),
    RemoveTags(Vec<usize>),
    /// The field and its new value when a rule reads it, nothing to follow otherwise.
    Set {
        var: Option<(usize, usize)>,
        lifts_limit: bool,
    },
    Go(usize),
    Delete {
        instance: bool,
    },
}

struct FastRule {
    number: usize,
    action: String,
    condition: Fast,
    effect: Effect,
}

/// The torrent while the rules of a cycle are applied to it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Torrent {
    vars: Vec<usize>,
    tags: Vec<bool>,
    status: Status,
    idling: bool,
}

struct Model {
    vars: Vec<Var>,
    tags: Vec<TagVar>,
    statuses: Vec<Status>,
    rules: Vec<FastRule>,
}

/// Rules that acted (index in [`Model::rules`]) and whether they changed the torrent.
type Acts = Vec<(usize, bool)>;

/// Outcome of a cycle.
struct Cycle {
    acted: Acts,
    deleted: bool,
}

impl Fast {
    fn eval(&self, torrent: &Torrent, draw: usize) -> bool {
        match self {
            Self::Or(items) => items.iter().any(|item| item.eval(torrent, draw)),
            Self::And(items) => items.iter().all(|item| item.eval(torrent, draw)),
            Self::Not(inner) => !inner.eval(torrent, draw),
            Self::Look { slot, answers } => {
                let index = match *slot {
                    Slot::Var(var) => torrent.vars[var],
                    Slot::Tag(tag) => usize::from(torrent.tags[tag]),
                    Slot::State => torrent.status.state,
                    Slot::Idling => usize::from(torrent.idling),
                    Slot::Reason => torrent.status.reason,
                    Slot::Met => usize::from(torrent.status.met),
                };
                answers[draw][index]
            }
        }
    }

    fn slots(&self, out: &mut Vec<Slot>) {
        match self {
            Self::Or(items) | Self::And(items) => items.iter().for_each(|item| item.slots(out)),
            Self::Not(inner) => inner.slots(out),
            Self::Look { slot, .. } => out.push(*slot),
        }
    }
}

impl Model {
    /// Applies the rules once, like `Engine::process_rules`.
    fn cycle(&self, torrent: &mut Torrent, draw: usize) -> Cycle {
        let mut acted = Vec::new();
        for (index, rule) in self.rules.iter().enumerate() {
            if !is_action_valid(&rule.action, STATES[torrent.status.state])
                || !rule.condition.eval(torrent, draw)
            {
                continue;
            }
            let mut changed = false;
            match &rule.effect {
                Effect::AddTags(tags) | Effect::RemoveTags(tags) => {
                    let wanted = matches!(rule.effect, Effect::AddTags(_));
                    for &tag in tags {
                        changed |= torrent.tags[tag] != wanted;
                        torrent.tags[tag] = wanted;
                    }
                }
                Effect::Set { var, lifts_limit } => {
                    if let Some((var, value)) = *var {
                        changed = torrent.vars[var] != value;
                        torrent.vars[var] = value;
                    }
                    if *lifts_limit {
                        torrent.status.limit = false;
                    }
                }
                Effect::Go(state) => {
                    changed = true;
                    torrent.status.state = *state;
                }
                Effect::Delete { instance } => {
                    if *instance {
                        acted.push((index, true));
                        return Cycle { acted, deleted: true };
                    }
                }
            }
            acted.push((index, changed));
        }

        // Starting forgets the previous session. During the cycle the engine only knows the
        // new state, the rest is read again at the next one
        let started = acted.iter().any(|&(index, _)| {
            self.rules[index].action == "start" && torrent.status.state == RUNNING
        });
        if started {
            torrent.status.met = false;
            torrent.status.reason = 0;
        }
        torrent.status = torrent.status.settle();
        torrent.idling = torrent.status.reason != 0;
        Cycle { acted, deleted: false }
    }

    fn numbers(&self, rules: impl IntoIterator<Item = usize>) -> Vec<usize> {
        rules.into_iter().map(|index| self.rules[index].number).collect()
    }

    /// Can the app show this torrent?
    fn is_possible(&self, torrent: &Torrent) -> bool {
        let is_zero = |path: &str| {
            self.vars
                .iter()
                .position(|var| var.path == path)
                .is_none_or(|var| as_number(&self.vars[var].values[torrent.vars[var]]) == Some(0.0))
        };
        match torrent.status.reason {
            NO_LEECHERS => is_zero("stats.leechers"),
            NO_SEEDERS => is_zero("stats.seeders"),
            _ => true,
        }
    }

    fn tag_names(&self, torrent: &Torrent) -> Vec<String> {
        self.tags
            .iter()
            .zip(&torrent.tags)
            .filter(|(_, present)| **present)
            .map(|(tag, _)| tag.name.clone())
            .collect()
    }

    /// The torrent in words: its tags, and the fields read by `rules`.
    fn describe(&self, torrent: &Torrent, rules: &[usize]) -> Vec<(String, Value)> {
        let mut slots = Vec::new();
        for &rule in rules {
            self.rules[rule].condition.slots(&mut slots);
        }
        let mut fields = BTreeMap::new();
        for slot in slots {
            let status = torrent.status;
            let (path, value) = match slot {
                Slot::Var(var) => {
                    (self.vars[var].path.clone(), self.vars[var].values[torrent.vars[var]].clone())
                }
                Slot::Tag(_) => continue,
                Slot::State => (STATE_PATH.to_string(), json!(STATES[status.state])),
                Slot::Idling => (IDLING_PATH.to_string(), json!(torrent.idling)),
                Slot::Reason => (REASON_PATH.to_string(), json!(REASONS[status.reason])),
                Slot::Met => (MET_PATH.to_string(), json!(status.met)),
            };
            fields.insert(path, value);
        }
        fields.insert("tags".to_string(), json!(self.tag_names(torrent)));
        fields.into_iter().collect()
    }
}

// ---------------------------------------------------------------------------
// From the text of the rules to the model
// ---------------------------------------------------------------------------

struct Builder<'a> {
    input: &'a Input<'a>,
    vars: Vec<Var>,
    tags: Vec<TagVar>,
    hashes: BTreeMap<String, usize>,
}

/// The setting changed by an `update` rule and its value, `None` when the engine refuses it.
fn assignment(rule: &Rule, defaults: &Value) -> Option<(String, Value)> {
    let (left, right) = rule.assign.split_once('=')?;
    let key = left.trim().strip_prefix("config.")?.trim().to_string();
    Some((key, assignment_value(right.trim().trim_end_matches(';'), defaults)))
}

const LIMIT_SETTINGS: [&str; 4] =
    ["stop_at_ratio", "stop_at_uploaded", "stop_at_downloaded", "stop_at_seed_time"];

impl Builder<'_> {
    fn slot(&self, term: &Term) -> Slot {
        match term {
            Term::Tag { name, .. } => {
                Slot::Tag(self.tags.iter().position(|tag| tag.name == *name).unwrap_or(0))
            }
            Term::InfoHash { hex, .. } => Slot::Var(self.hashes.get(hex).copied().unwrap_or(0)),
            _ => match path_of(term) {
                STATE_PATH => Slot::State,
                IDLING_PATH => Slot::Idling,
                REASON_PATH => Slot::Reason,
                MET_PATH => Slot::Met,
                path => Slot::Var(self.vars.iter().position(|var| var.path == path).unwrap_or(0)),
            },
        }
    }

    fn compile(&self, expr: &Expr) -> Fast {
        match expr {
            Expr::Or(items) => Fast::Or(items.iter().map(|item| self.compile(item)).collect()),
            Expr::And(items) => Fast::And(items.iter().map(|item| self.compile(item)).collect()),
            Expr::Not(inner) => Fast::Not(Box::new(self.compile(inner))),
            Expr::Term(term) => {
                let slot = self.slot(term);
                let values = match (term, slot) {
                    (Term::Tag { negate, .. } | Term::InfoHash { negate, .. }, _) => {
                        let answers = vec![*negate, !*negate];
                        return Fast::Look {
                            slot,
                            answers: [answers.clone(), answers.clone(), answers],
                        };
                    }
                    (_, Slot::State) => STATES.iter().map(|state| json!(state)).collect(),
                    (_, Slot::Idling | Slot::Met) => vec![json!(false), json!(true)],
                    (_, Slot::Reason) => REASONS.iter().map(|reason| json!(reason)).collect(),
                    (_, Slot::Var(var)) => self.vars[var].values.clone(),
                    (_, Slot::Tag(_)) => Vec::new(),
                };
                let answers = [0, 1, 2].map(|draw| {
                    values
                        .iter()
                        .map(|value| {
                            term_answer(term, path_of(term), value, self.input.defaults, draw)
                        })
                        .collect()
                });
                Fast::Look { slot, answers }
            }
        }
    }

    fn effect(&self, rule: &Rule) -> Effect {
        let tags = || {
            split_list(&rule.assign)
                .iter()
                .filter_map(|name| self.tags.iter().position(|tag| tag.name == *name))
                .collect()
        };
        match rule.action.as_str() {
            "addtags" => Effect::AddTags(tags()),
            "removetags" => Effect::RemoveTags(tags()),
            "start" | "resume" => Effect::Go(RUNNING),
            "stop" => Effect::Go(STOPPED),
            "pause" => Effect::Go(PAUSED),
            "delete" => Effect::Delete { instance: rule.assign.contains("instance") },
            _ => {
                let Some((key, value)) = assignment(rule, self.input.defaults) else {
                    return Effect::Set { var: None, lifts_limit: false };
                };
                let path = format!("config.{key}");
                let var = self.vars.iter().position(|var| var.path == path).and_then(|var| {
                    let answers = |value: &Value| self.signature(&path, value);
                    let wanted = answers(&value);
                    self.vars[var]
                        .values
                        .iter()
                        .position(|known| known == &value)
                        .or_else(|| {
                            self.vars[var].values.iter().position(|known| answers(known) == wanted)
                        })
                        .map(|index| (var, index))
                });
                let lifts_limit = value.is_null() && LIMIT_SETTINGS.contains(&key.as_str());
                Effect::Set { var, lifts_limit }
            }
        }
    }

    fn signature(&self, path: &str, value: &Value) -> Vec<bool> {
        let (rules, _) = parse_rules(self.input.rules);
        let mut answers = Vec::new();
        for rule in &rules {
            let mut terms = Vec::new();
            terms_of(&rule.expr, &mut terms);
            for term in terms.into_iter().filter(|term| path_of(term) == path) {
                answers.extend(
                    (0..DRAWS.len())
                        .map(|draw| term_answer(term, path, value, self.input.defaults, draw)),
                );
            }
        }
        answers
    }
}

fn build(input: &Input<'_>, rules: &[(usize, &Rule)]) -> Model {
    let mut builder =
        Builder { input, vars: Vec::new(), tags: Vec::new(), hashes: BTreeMap::new() };

    let mut by_path: BTreeMap<&str, Vec<&Term>> = BTreeMap::new();
    let mut tags: BTreeMap<String, bool> = BTreeMap::new();
    let mut hashes = BTreeSet::new();
    for (_, rule) in rules {
        let mut terms = Vec::new();
        terms_of(&rule.expr, &mut terms);
        for term in terms {
            match term {
                Term::Tag { name, .. } => {
                    tags.entry(name.clone()).or_insert(false);
                }
                Term::InfoHash { hex, .. } => {
                    hashes.insert(hex.clone());
                }
                _ => by_path.entry(path_of(term)).or_default().push(term),
            }
        }
    }
    // Only the tags read by a rule matter: the others change nothing
    for (_, rule) in rules.iter().filter(|(_, rule)| rule.action == "addtags") {
        for name in split_list(&rule.assign) {
            if let Some(added) = tags.get_mut(&name) {
                *added = true;
            }
        }
    }
    builder.tags = tags.into_iter().map(|(name, added)| TagVar { name, added }).collect();

    let status_paths = [STATE_PATH, IDLING_PATH, REASON_PATH, MET_PATH];
    let with_limit = status_paths[1..].iter().any(|path| by_path.contains_key(path));
    for (path, terms) in &by_path {
        if status_paths.contains(path) {
            continue;
        }
        let assigned: Vec<Value> = rules
            .iter()
            .filter(|(_, rule)| rule.action == "update")
            .filter_map(|(_, rule)| assignment(rule, input.defaults))
            .filter(|(key, _)| path.strip_prefix("config.") == Some(key))
            .map(|(_, value)| value)
            .collect();
        // One value for each different set of answers
        let mut seen = HashSet::new();
        let values = candidates(path, terms, &assigned, input.defaults, input.sample)
            .into_iter()
            .filter(|value| {
                let answers: Vec<bool> = terms
                    .iter()
                    .flat_map(|term| {
                        (0..DRAWS.len())
                            .map(|draw| term_answer(term, path, value, input.defaults, draw))
                    })
                    .collect();
                seen.insert(answers)
            })
            .collect();
        builder.vars.push(Var {
            path: (*path).to_string(),
            values,
            set_by_rules: !assigned.is_empty(),
        });
    }
    for hex in hashes {
        builder.hashes.insert(hex.clone(), builder.vars.len());
        builder.vars.push(Var {
            path: format!("torrent.info_hash = {hex}"),
            values: vec![json!(false), json!(true)],
            set_by_rules: false,
        });
    }

    let fast = rules
        .iter()
        .map(|(number, rule)| FastRule {
            number: *number,
            action: rule.action.clone(),
            condition: builder.compile(&rule.expr),
            effect: builder.effect(rule),
        })
        .collect();
    Model { vars: builder.vars, tags: builder.tags, statuses: Status::all(with_limit), rules: fast }
}

// ---------------------------------------------------------------------------
// Study of the combinations
// ---------------------------------------------------------------------------

/// Rules that act for ever on a torrent, and the torrent.
struct Loop {
    torrent: Torrent,
    steps: Vec<usize>,
}

#[derive(Default)]
struct Study {
    situations: usize,
    complete: bool,
    /// Rules that undo each other: they all change the torrent, again and again.
    fights: BTreeMap<BTreeSet<usize>, Loop>,
    /// Rules that act at each cycle without changing anything.
    repeats: BTreeMap<usize, Loop>,
    /// Rules that acted at least once.
    acted: BTreeSet<usize>,
    /// Two rules of a same cycle: the second one replaces the setting written by the first one.
    overwrites: BTreeMap<(usize, usize), Loop>,
    /// For what the rules own in a combination, the combination and the draw that led to it.
    came_from: HashMap<usize, (usize, usize)>,
}

impl Study {
    /// `cycles`: what happens to `torrent` from a situation that comes back at the end.
    fn record_loop(&mut self, torrent: &Torrent, cycles: &[Acts]) {
        let steps: Vec<usize> = cycles.iter().flatten().map(|&(rule, _)| rule).collect();
        if steps.is_empty() {
            return;
        }
        let changing: BTreeSet<usize> = cycles
            .iter()
            .flatten()
            .filter(|(_, changed)| *changed)
            .map(|&(rule, _)| rule)
            .collect();
        let tags = |torrent: &Torrent| torrent.tags.iter().filter(|tag| **tag).count();
        // The simplest torrent makes the best example
        let simpler = |known: &Loop| {
            (steps.len(), tags(torrent), torrent.status.state)
                < (known.steps.len(), tags(&known.torrent), known.torrent.status.state)
        };
        if changing.is_empty() {
            for &(rule, _) in cycles.iter().flatten() {
                if self.repeats.get(&rule).is_none_or(simpler) {
                    self.repeats
                        .insert(rule, Loop { torrent: torrent.clone(), steps: steps.clone() });
                }
            }
        } else if self.fights.get(&changing).is_none_or(simpler) {
            self.fights.insert(changing, Loop { torrent: torrent.clone(), steps });
        }
    }

    fn record_cycle(&mut self, model: &Model, before: &Torrent, cycle: &Cycle) {
        self.acted.extend(cycle.acted.iter().map(|&(rule, _)| rule));
        let mut written: Vec<(usize, usize, usize)> = Vec::new();
        for &(rule, _) in &cycle.acted {
            let Effect::Set { var: Some((var, value)), .. } = model.rules[rule].effect else {
                continue;
            };
            if let Some(&(_, _, first)) =
                written.iter().rev().find(|(known, _, _)| *known == var).filter(|w| w.1 != value)
            {
                self.overwrites.entry((first, rule)).or_insert_with(|| Loop {
                    torrent: before.clone(),
                    steps: cycle.acted.iter().map(|&(rule, _)| rule).collect(),
                });
            }
            written.push((var, value, rule));
        }
    }
}

/// Numbering of every combination: a number with one digit per field.
struct Space {
    /// Fields the rules never change, then those they set.
    free: Vec<usize>,
    set: Vec<usize>,
    free_count: usize,
    set_count: usize,
    tag_count: usize,
    statuses: HashMap<Status, usize>,
    status_count: usize,
}

impl Space {
    /// `None` when there are too many combinations.
    fn new(model: &Model) -> Option<Self> {
        let index = |wanted: bool| -> Vec<usize> {
            (0..model.vars.len()).filter(|&var| model.vars[var].set_by_rules == wanted).collect()
        };
        let (free, set) = (index(false), index(true));
        let count = |vars: &[usize]| {
            vars.iter()
                .try_fold(1_usize, |total, &var| total.checked_mul(model.vars[var].values.len()))
        };
        let (free_count, set_count) = (count(&free)?, count(&set)?);
        let tag_count = 1_usize.checked_shl(u32::try_from(model.tags.len()).ok()?)?;
        let status_count = model.statuses.len();
        free_count
            .checked_mul(set_count)?
            .checked_mul(tag_count)?
            .checked_mul(status_count)
            .filter(|total| *total <= MAX_NODES)?;
        let statuses =
            model.statuses.iter().enumerate().map(|(index, status)| (*status, index)).collect();
        Some(Self { free, set, free_count, set_count, tag_count, statuses, status_count })
    }

    const fn total(&self) -> usize {
        self.free_count * self.set_count * self.tag_count * self.status_count
    }

    const fn node(&self, free: usize, own: usize, status: usize) -> usize {
        (free * self.set_count * self.tag_count + own) * self.status_count + status
    }

    /// What the rules own in a combination: the settings they write and the tags.
    const fn own_of(&self, node: usize) -> usize {
        node / self.status_count % (self.set_count * self.tag_count)
    }

    fn torrent(&self, model: &Model, node: usize) -> Torrent {
        let status = model.statuses[node % self.status_count];
        let rest = node / self.status_count;
        let tags = rest % self.tag_count;
        let mut set = rest / self.tag_count % self.set_count;
        let mut free = rest / self.tag_count / self.set_count;
        let mut vars = vec![0; model.vars.len()];
        for &var in &self.free {
            vars[var] = free % model.vars[var].values.len();
            free /= model.vars[var].values.len();
        }
        for &var in &self.set {
            vars[var] = set % model.vars[var].values.len();
            set /= model.vars[var].values.len();
        }
        Torrent {
            vars,
            tags: (0..model.tags.len()).map(|tag| tags >> tag & 1 == 1).collect(),
            status,
            idling: status.reason != 0,
        }
    }

    fn number(&self, model: &Model, torrent: &Torrent) -> usize {
        let digits = |vars: &[usize]| {
            vars.iter()
                .rev()
                .fold(0, |total, &var| total * model.vars[var].values.len() + torrent.vars[var])
        };
        let tags = torrent
            .tags
            .iter()
            .enumerate()
            .fold(0, |total, (tag, present)| total | usize::from(*present) << tag);
        let status = self.statuses.get(&torrent.status).copied().unwrap_or(0);
        self.node(digits(&self.free), digits(&self.set) * self.tag_count + tags, status)
    }

    /// Any setting and any tag, the user can change them at will.
    fn any_owns(&self) -> Vec<usize> {
        (0..self.set_count * self.tag_count).collect()
    }

    /// Before the rules did anything: no tag of theirs, any setting.
    fn first_owns(&self, model: &Model) -> Vec<usize> {
        let added: usize =
            model.tags.iter().enumerate().map(|(tag, var)| usize::from(var.added) << tag).sum();
        (0..self.set_count * self.tag_count)
            .filter(|own| (own % self.tag_count) & added == 0)
            .collect()
    }
}

const UNKNOWN: u32 = u32::MAX;
const GONE: u32 = u32::MAX - 1;

/// `starts`: what the rules own (settings and tags) in the torrents to begin with.
fn study_all(model: &Model, space: &Space, starts: Vec<usize>) -> Study {
    let mut study = Study { situations: space.total(), complete: true, ..Study::default() };
    let own_count = space.set_count * space.tag_count;
    let mut next = vec![vec![UNKNOWN; space.total()]; DRAWS.len()];
    let mut reached = vec![false; own_count];
    let mut queue: VecDeque<usize> = starts.into();
    for &own in &queue {
        reached[own] = true;
    }

    // Everything the rules can lead to, whatever happens to the torrent between two cycles
    while let Some(own) = queue.pop_front() {
        for free in 0..space.free_count {
            for status in 0..space.status_count {
                let node = space.node(free, own, status);
                let before = space.torrent(model, node);
                if !model.is_possible(&before) {
                    continue;
                }
                for (draw, next) in next.iter_mut().enumerate() {
                    let mut torrent = before.clone();
                    let cycle = model.cycle(&mut torrent, draw);
                    study.record_cycle(model, &before, &cycle);
                    if cycle.deleted {
                        next[node] = GONE;
                        continue;
                    }
                    let after = space.number(model, &torrent);
                    next[node] = after as u32;
                    let own = space.own_of(after);
                    if !reached[own] {
                        reached[own] = true;
                        study.came_from.insert(own, (node, draw));
                        queue.push_back(own);
                    }
                }
            }
        }
    }

    // Each combination leads to one other: follow them until they come back
    for (draw, next) in next.iter().enumerate() {
        let mut seen = vec![0_u32; next.len()];
        for start in 0..next.len() {
            let mut node = start;
            let pass = start as u32 + 1;
            while next[node] < GONE && seen[node] == 0 {
                seen[node] = pass;
                node = next[node] as usize;
            }
            if next[node] >= GONE || seen[node] != pass {
                continue;
            }
            let mut cycles = Vec::new();
            let mut current = node;
            loop {
                let mut torrent = space.torrent(model, current);
                cycles.push(model.cycle(&mut torrent, draw).acted);
                current = next[current] as usize;
                if current == node {
                    break;
                }
            }
            study.record_loop(&space.torrent(model, node), &cycles);
        }
    }
    study
}

/// Always the same numbers: the same rules give the same report.
struct Dice(u64);

impl Dice {
    const fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
}

/// The cycles that lead a torrent without any tag of the rules to `torrent`.
fn path_to(model: &Model, space: &Space, study: &Study, torrent: &Torrent) -> Vec<Moment> {
    let mut path = Vec::new();
    let mut own = space.own_of(space.number(model, torrent));
    while let Some(&(node, draw)) = study.came_from.get(&own) {
        let before = space.torrent(model, node);
        let mut after = before.clone();
        let rules: Vec<usize> =
            model.cycle(&mut after, draw).acted.into_iter().map(|(rule, _)| rule).collect();
        let mut example = model.describe(&before, &rules);
        example.retain(|(path, _)| path != "tags");
        path.push(Moment { example, steps: model.numbers(rules), tags: model.tag_names(&after) });
        own = space.own_of(node);
    }
    path.reverse();
    path
}

/// `by_hand`: the user also adds and removes the tags of the rules.
fn study_sample(model: &Model, by_hand: bool) -> Study {
    let mut study = Study::default();
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    for walk in 0..SAMPLE_WALKS {
        let draw = walk % DRAWS.len();
        let mut torrent = Torrent {
            vars: model.vars.iter().map(|var| dice.below(var.values.len())).collect(),
            tags: model
                .tags
                .iter()
                .map(|tag| (by_hand || !tag.added) && dice.below(2) == 1)
                .collect(),
            status: model.statuses[dice.below(model.statuses.len())],
            idling: false,
        };
        'changes: for _ in 0..SAMPLE_CHANGES {
            for (index, var) in model.vars.iter().enumerate() {
                if !var.set_by_rules && dice.below(2) == 0 {
                    torrent.vars[index] = dice.below(var.values.len());
                }
            }
            if dice.below(3) == 0 {
                torrent.status = model.statuses[dice.below(model.statuses.len())];
            }
            if !model.is_possible(&torrent) {
                torrent.status = model.statuses[0];
            }
            torrent.idling = torrent.status.reason != 0;

            let mut path: Vec<(Torrent, Acts)> = Vec::new();
            loop {
                if let Some(back) = path.iter().position(|(known, _)| *known == torrent) {
                    let cycles: Vec<_> =
                        path[back..].iter().map(|(_, acted)| acted.clone()).collect();
                    study.record_loop(&torrent, &cycles);
                    break;
                }
                study.situations += 1;
                let before = torrent.clone();
                let cycle = model.cycle(&mut torrent, draw);
                study.record_cycle(model, &before, &cycle);
                if cycle.deleted {
                    break 'changes;
                }
                path.push((before, cycle.acted));
            }
        }
    }
    study
}

/// Only the smallest groups: a larger one is the same conflict seen on a busier torrent.
fn smallest(fights: BTreeMap<BTreeSet<usize>, Loop>) -> Vec<(BTreeSet<usize>, Loop)> {
    let mut list: Vec<_> = fights.into_iter().collect();
    list.sort_by_key(|(rules, _)| rules.len());
    let mut kept: Vec<(BTreeSet<usize>, Loop)> = Vec::new();
    for (rules, example) in list {
        if !kept.iter().any(|(known, _)| known.is_subset(&rules)) {
            kept.push((rules, example));
        }
    }
    kept
}

// ---------------------------------------------------------------------------
// Rules on their own
// ---------------------------------------------------------------------------

/// Can the condition be true? And on a torrent whose state allows the action? Is it always
/// true? `None` when there are too many combinations to be sure.
fn possibilities(model: &Model, rule: usize) -> Option<(bool, bool, bool)> {
    let condition = &model.rules[rule].condition;
    let mut slots = Vec::new();
    condition.slots(&mut slots);
    let vars: BTreeSet<usize> = slots
        .iter()
        .filter_map(|slot| if let Slot::Var(v) = slot { Some(*v) } else { None })
        .collect();
    let tags: BTreeSet<usize> = slots
        .iter()
        .filter_map(|slot| if let Slot::Tag(t) = slot { Some(*t) } else { None })
        .collect();
    let mut total = model.statuses.len().checked_mul(1_usize.checked_shl(tags.len() as u32)?)?;
    for &var in &vars {
        total = total.checked_mul(model.vars[var].values.len())?;
    }
    if total > MAX_RULE_NODES {
        return None;
    }

    let (mut possible, mut valid, mut always) = (false, false, true);
    for number in 0..total {
        let mut rest = number;
        let mut digit = |base: usize| {
            let digit = rest % base;
            rest /= base;
            digit
        };
        let status = model.statuses[digit(model.statuses.len())];
        let mut torrent = Torrent {
            vars: vec![0; model.vars.len()],
            tags: vec![false; model.tags.len()],
            status,
            idling: status.reason != 0,
        };
        for &tag in &tags {
            torrent.tags[tag] = digit(2) == 1;
        }
        for &var in &vars {
            torrent.vars[var] = digit(model.vars[var].values.len());
        }
        let can_act = is_action_valid(&model.rules[rule].action, STATES[status.state]);
        for draw in 0..DRAWS.len() {
            if condition.eval(&torrent, draw) {
                possible = true;
                valid |= can_act;
            } else {
                always = false;
            }
        }
    }
    Some((possible, valid, always))
}

const ACTIONS: [&str; 8] =
    ["start", "stop", "pause", "resume", "delete", "update", "addtags", "removetags"];

const STATS_FIELDS: &str = "uploaded downloaded ratio left torrent_completion seeders leechers \
    state is_idling idling_reason tracker_error tracker_retry_attempt tracker_retry_at_ms \
    session_uploaded session_downloaded session_ratio session_time elapsed_time current_upload_rate \
    current_download_rate average_upload_rate average_download_rate upload_progress \
    download_progress ratio_progress seed_time_progress effective_stop_at_ratio eta_ratio \
    eta_uploaded eta_seed_time eta_download_completion upload_rate_history \
    download_rate_history ratio_history history_timestamps stop_condition_met post_stop_action \
    announce_count";

/// Does the engine find this field? It looks on the torrents (see `fields_of`); without
/// one, the fields of the app are known.
fn is_known_field(path: &str, sample: Option<&Value>) -> bool {
    if let Some(sample) = sample {
        return get_path(sample, path).is_some();
    }
    path.strip_prefix("config.").map_or_else(
        || {
            path.strip_prefix("stats.").is_none_or(|field| {
                let field = field.split('.').next().unwrap_or_default();
                STATS_FIELDS.split_whitespace().any(|known| known == field)
            })
        },
        |key| default_setting(key).is_some(),
    )
}

/// Problems seen on the text of one rule. `true` when the engine never applies it.
fn check_rule(number: usize, rule: &Rule, input: &Input<'_>, findings: &mut Vec<Finding>) -> bool {
    let mut report = |code, severity, key: &str, value: &str| {
        findings.push(Finding::new(code, severity, vec![number]).with(key, value));
    };
    if !ACTIONS.contains(&rule.action.as_str()) {
        report("unknown_action", Severity::Error, "action", &rule.action);
        return true;
    }
    let mut ignored = false;
    for key in &rule.default_keys {
        if get_path(input.defaults, key).is_none() {
            report("missing_default", Severity::Error, "key", key);
            ignored = true;
        }
    }
    for key in &rule.instance_keys {
        if !is_known_field(key, input.sample) {
            report("unknown_field", Severity::Error, "field", key);
            ignored = true;
        }
    }
    if ignored {
        return true;
    }

    match rule.action.as_str() {
        "addtags" | "removetags" if split_list(&rule.assign).is_empty() => {
            report("no_tags", Severity::Error, "action", &rule.action);
            true
        }
        "delete" => {
            let has = |target: &str| rule.assign.contains(target);
            if !has("instance") && !has("watchfile") && !has("archive") {
                report("no_target", Severity::Error, "assign", &rule.assign);
                return true;
            }
            if !has("instance") {
                report("delete_without_instance", Severity::Warning, "assign", &rule.assign);
            }
            false
        }
        "update" => check_update(rule, input, &mut report),
        _ => false,
    }
}

fn check_update(
    rule: &Rule,
    input: &Input<'_>,
    report: &mut impl FnMut(&'static str, Severity, &str, &str),
) -> bool {
    let Some((key, value)) = assignment(rule, input.defaults) else {
        report("bad_assignment", Severity::Error, "assign", &rule.assign);
        return true;
    };
    if default_setting(&key).is_none() {
        // The app ignores it without an error: the rule believes it works
        report("unknown_setting", Severity::Error, "setting", &key);
        return true;
    }
    let source = rule.assign.split_once('=').map_or("", |(_, right)| right.trim());
    let source = source.trim_end_matches(';').trim();
    if let Some(default) = source.strip_prefix("default_config.") {
        if get_path(input.defaults, default).is_none() {
            report("missing_default", Severity::Error, "key", default);
            return true;
        }
    }
    let changes = json!({ key.as_str(): value });
    if FakerConfig::default().with_changes(&changes).is_err() {
        report("bad_value", Severity::Error, "assign", &rule.assign);
        return true;
    }
    let number = as_number(&value);
    let percent = key.ends_with("_percent");
    if number.is_some_and(|value| value < 0.0 || percent && value > 100.0) {
        report("odd_value", Severity::Warning, "assign", &rule.assign);
    }
    false
}

/// The rules applied to a torrent until its deletion.
struct Deletion {
    start: Torrent,
    steps: Vec<usize>,
    cycles: usize,
}

impl Deletion {
    /// Deletions a user is the least likely to expect come first: a running torrent, soon, that
    /// no tag had marked.
    fn cost(&self) -> (bool, usize, usize, usize) {
        let tags = self.start.tags.iter().filter(|tag| **tag).count();
        (self.start.status.state != RUNNING, self.cycles, tags, self.steps.len())
    }
}

fn follow_to_deletion(model: &Model, start: &Torrent, draw: usize) -> Option<Deletion> {
    let mut torrent = start.clone();
    let mut steps = Vec::new();
    for cycles in 1..=4 {
        let cycle = model.cycle(&mut torrent, draw);
        steps.extend(cycle.acted.iter().map(|&(rule, _)| rule));
        if cycle.deleted {
            return Some(Deletion { start: start.clone(), steps, cycles });
        }
        if cycle.acted.is_empty() {
            return None;
        }
    }
    None
}

/// For each rule that deletes, the shortest way from a torrent the rules never touched.
fn ways_to_deletion(model: &Model, space: &Space) -> BTreeMap<usize, Deletion> {
    let mut best: BTreeMap<usize, Deletion> = BTreeMap::new();
    let deletes = |rule: &FastRule| matches!(rule.effect, Effect::Delete { instance: true });
    if !model.rules.iter().any(deletes) {
        return best;
    }
    for own in space.first_owns(model) {
        for number in 0..space.free_count * space.status_count {
            let node = space.node(number / space.status_count, own, number % space.status_count);
            let start = space.torrent(model, node);
            if !model.is_possible(&start) {
                continue;
            }
            for found in (0..DRAWS.len()).filter_map(|draw| follow_to_deletion(model, &start, draw))
            {
                let Some(&rule) = found.steps.last() else {
                    continue;
                };
                if best.get(&rule).is_none_or(|known| found.cost() < known.cost()) {
                    best.insert(rule, found);
                }
            }
        }
    }
    best
}

// ---------------------------------------------------------------------------
// Watcher rules against daemon rules
// ---------------------------------------------------------------------------

/// A torrent paused or stopped by the log watcher must stay so until the watcher undoes it.
fn check_watcher(model: &Model, space: Option<&Space>, text: &str, findings: &mut Vec<Finding>) {
    let (rules, problems) = parse_watch_rules(text);
    for problem in problems {
        let (line, error) = match problem {
            RuleProblem::Syntax { line, error } => (line, error),
            RuleProblem::Invalid(line) => (line, String::new()),
        };
        findings.push(
            Finding::new("watcher_syntax", Severity::Error, Vec::new())
                .with("line", line)
                .with("error", error),
        );
    }
    let Some(space) = space else {
        return;
    };
    for watch in rules {
        let state = match watch.action {
            WatchAction::Pause => PAUSED,
            WatchAction::Stop => STOPPED,
            WatchAction::AddTags => continue,
        };
        let mut undone: BTreeMap<usize, Torrent> = BTreeMap::new();
        for own in space.first_owns(model) {
            for free in 0..space.free_count {
                for draw in 0..DRAWS.len() {
                    let mut torrent = space.torrent(model, space.node(free, own, 0));
                    torrent.status = Status { state, reason: 0, met: false, limit: false };
                    torrent.idling = false;
                    for (tag, var) in model.tags.iter().enumerate() {
                        torrent.tags[tag] |= watch.tags.contains(&var.name);
                    }
                    let start = torrent.clone();
                    let cycle = model.cycle(&mut torrent, draw);
                    let restart = cycle.acted.iter().find(|&&(rule, _)| {
                        matches!(model.rules[rule].action.as_str(), "start" | "resume")
                    });
                    if let Some(&(rule, _)) = restart {
                        undone.entry(rule).or_insert(start);
                    }
                }
            }
        }
        for (rule, torrent) in undone {
            let mut finding =
                Finding::new("watcher_undone", Severity::Warning, model.numbers([rule]))
                    .with("watcher", watch.number)
                    .with("line", watch.raw.clone())
                    .with("action", watch.action.as_str());
            finding.example = model.describe(&torrent, &[rule]);
            findings.push(finding);
        }
    }
}

// ---------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------

/// What the rules of a conflict write: tags, settings, or the state of the torrent.
fn targets(rules: &BTreeSet<usize>, model: &Model, parsed: &[(usize, &Rule)]) -> Vec<String> {
    let mut list = BTreeSet::new();
    for &index in rules {
        let rule = parsed[index].1;
        match &model.rules[index].effect {
            Effect::AddTags(tags) | Effect::RemoveTags(tags) => {
                list.extend(tags.iter().map(|&tag| format!("tag {}", model.tags[tag].name)));
            }
            Effect::Set { .. } => {
                list.extend(rule.assign.split_once('=').map(|(left, _)| left.trim().to_string()));
            }
            Effect::Go(_) => {
                list.insert(STATE_PATH.to_string());
            }
            Effect::Delete { .. } => {}
        }
    }
    list.into_iter().collect()
}

fn check_alone(model: &Model, findings: &mut Vec<Finding>) -> BTreeSet<usize> {
    let mut useless = BTreeSet::new();
    for index in 0..model.rules.len() {
        let Some((possible, valid, always)) = possibilities(model, index) else {
            continue;
        };
        let rule = &model.rules[index];
        let numbers = vec![rule.number];
        if !possible {
            findings.push(Finding::new("never_true", Severity::Error, numbers));
            useless.insert(index);
        } else if !valid {
            findings.push(
                Finding::new("wrong_state", Severity::Error, numbers)
                    .with("action", rule.action.clone()),
            );
            useless.insert(index);
        } else if always && matches!(rule.action.as_str(), "delete" | "stop" | "pause") {
            findings.push(
                Finding::new("always_true", Severity::Error, numbers)
                    .with("action", rule.action.clone()),
            );
        }
    }
    useless
}

/// What the rules were studied on.
struct Studies {
    /// The rules alone.
    alone: Study,
    /// The user adds and removes tags too.
    by_hand: Study,
}

fn study(model: &Model, space: Option<&Space>) -> Studies {
    space.map_or_else(
        || Studies { alone: study_sample(model, false), by_hand: study_sample(model, true) },
        |space| Studies {
            alone: study_all(model, space, space.first_owns(model)),
            by_hand: study_all(model, space, space.any_owns()),
        },
    )
}

/// The conflicts, `true` for those that need a tag added or removed by hand.
fn all_fights(studies: &mut Studies) -> Vec<(BTreeSet<usize>, Loop, bool)> {
    let alone = smallest(std::mem::take(&mut studies.alone.fights));
    let by_hand = smallest(std::mem::take(&mut studies.by_hand.fights));
    let mut list: Vec<_> =
        alone.into_iter().map(|(rules, example)| (rules, example, false)).collect();
    let known = list.len();
    for (rules, example) in by_hand {
        if !list[..known].iter().any(|(known, _, _)| known.is_subset(&rules)) {
            list.push((rules, example, true));
        }
    }
    list
}

/// The rules under study, in every form.
struct Rules<'a> {
    model: &'a Model,
    space: Option<&'a Space>,
    parsed: &'a [(usize, &'a Rule)],
    input: &'a Input<'a>,
}

/// `condition` with one more requirement.
fn with_requirement(rule: &Rule, requirement: &str) -> String {
    let mut parts = rule.raw.splitn(2, '|');
    let condition = parts.next().unwrap_or_default().trim();
    let rest = parts.next().unwrap_or_default().trim();
    if matches!(rule.expr, Expr::Or(_)) {
        format!("({condition}) AND {requirement} | {rest}")
    } else {
        format!("{condition} AND {requirement} | {rest}")
    }
}

/// For each rule of the conflict, the tag to exclude so that it gives way to the others. Every
/// change is tried: it is only proposed when the conflict is gone and no other one appears.
fn fixes_of(
    rules: &BTreeSet<usize>,
    known: &[BTreeSet<usize>],
    torrent: &Torrent,
    all: &Rules<'_>,
) -> Vec<Fix> {
    let Rules { model, parsed, input, .. } = *all;
    let mut fixes = Vec::new();
    for &index in rules {
        let (number, rule) = parsed[index];
        for tag in model.tag_names(torrent) {
            let tag = if tag.chars().all(|c| c.is_ascii_alphanumeric() || "_@./:-".contains(c)) {
                tag
            } else {
                format!("\"{tag}\"")
            };
            let text = with_requirement(rule, &format!("tags != {tag}"));
            let (changed, _) = parse_rules(&text);
            let [changed] = changed.as_slice() else {
                continue;
            };
            let mut tried = parsed.to_vec();
            tried[index] = (number, changed);
            let model = build(input, &tried);
            let useful =
                possibilities(&model, index).is_some_and(|(possible, valid, _)| possible && valid);
            let Some(space) = Space::new(&model).filter(|_| useful) else {
                continue;
            };
            // With any tag to begin with: what the rules do alone is part of it
            let study = study_all(&model, &space, space.any_owns());
            let acts = study.acted.contains(&index);
            let solved = study.fights.keys().all(|left| {
                !rules.is_subset(left) && known.iter().any(|known| known.is_subset(left))
            });
            if acts && solved {
                fixes.push(Fix { rule: number, text });
                break;
            }
        }
    }
    fixes
}

fn check_together(
    all: &Rules<'_>,
    mut studies: Studies,
    useless: &BTreeSet<usize>,
    findings: &mut Vec<Finding>,
) {
    let Rules { model, space, parsed, .. } = *all;
    let mut fighting = BTreeSet::new();
    let fights = all_fights(&mut studies);
    let known: Vec<BTreeSet<usize>> = fights.iter().map(|(rules, _, _)| rules.clone()).collect();
    let study = studies.alone;
    for (position, (rules, example, by_hand)) in fights.into_iter().take(MAX_SAME_KIND).enumerate()
    {
        let indexes: Vec<usize> = rules.iter().copied().collect();
        let restarts = rules.iter().any(|&rule| matches!(model.rules[rule].effect, Effect::Go(_)));
        let severity = match (by_hand, restarts) {
            (true, _) => Severity::Info,
            (false, true) => Severity::Error,
            (false, false) => Severity::Warning,
        };
        let mut finding = Finding::new("conflict", severity, model.numbers(indexes.clone()))
            .with("targets", targets(&rules, model, parsed))
            .with("by_hand", by_hand);
        finding.example = model.describe(&example.torrent, &indexes);
        finding.steps = model.numbers(example.steps);
        if let Some(space) = space {
            if !by_hand {
                finding.path = path_to(model, space, &study, &example.torrent);
            }
            if position < MAX_FIXED {
                finding.fixes = fixes_of(&rules, &known, &example.torrent, all);
            }
        }
        findings.push(finding);
        fighting.extend(rules);
    }

    for (rule, example) in study.repeats {
        // A deletion without the instance has its own message
        if matches!(model.rules[rule].effect, Effect::Delete { .. }) {
            continue;
        }
        let tags = matches!(model.rules[rule].effect, Effect::AddTags(_) | Effect::RemoveTags(_));
        // Tags already there are not sent again: only the journal fills up
        let (code, severity) =
            if tags { ("repeat_tags", Severity::Info) } else { ("repeat", Severity::Warning) };
        let mut finding = Finding::new(code, severity, model.numbers([rule]));
        finding.example = model.describe(&example.torrent, &[rule]);
        findings.push(finding);
    }

    for ((first, second), example) in study.overwrites.into_iter().take(MAX_SAME_KIND) {
        if fighting.contains(&first) && fighting.contains(&second) {
            continue;
        }
        let mut finding = Finding::new("overwrite", Severity::Info, model.numbers([first, second]));
        finding.example = model.describe(&example.torrent, &[first, second]);
        finding.steps = model.numbers(example.steps);
        findings.push(finding);
    }

    if study.complete {
        for index in 0..model.rules.len() {
            if !study.acted.contains(&index) && !useless.contains(&index) {
                findings.push(Finding::new(
                    "never_reached",
                    Severity::Warning,
                    model.numbers([index]),
                ));
            }
        }
    }
}

/// The ranges of the rules (`stats.ratio: 1.4 - 2.4`) and the threshold drawn in each one,
/// `null` when it is not drawn yet. The rules that share a range share its threshold.
pub fn thresholds(rules: &str, drawn: &[(String, f64)]) -> Vec<Value> {
    let mut list: Vec<(String, Vec<usize>, Value)> = Vec::new();
    for (index, rule) in parse_rules(rules).0.iter().enumerate() {
        let mut terms = Vec::new();
        terms_of(&rule.expr, &mut terms);
        for term in terms {
            let Term::Range { path, low, high, key } = term else {
                continue;
            };
            if let Some((_, rules, _)) = list.iter_mut().find(|(known, _, _)| known == key) {
                rules.push(index + 1);
                continue;
            }
            let value = drawn.iter().find(|(known, _)| known == key).map(|(_, value)| *value);
            let range = json!({ "path": path, "low": low, "high": high, "value": value });
            list.push((key.clone(), vec![index + 1], range));
        }
    }
    list.into_iter()
        .map(|(_, rules, mut range)| {
            range["rules"] = json!(rules);
            range
        })
        .collect()
}

/// Checks the rules. It takes a second or so at most: not to be called from an async task.
pub fn check(input: &Input<'_>) -> Report {
    let (rules, problems) = parse_rules(input.rules);
    let mut findings = Vec::new();
    for problem in problems {
        let (line, error) = match problem {
            RuleProblem::Syntax { line, error } => (line, error),
            RuleProblem::Invalid(line) => (line, String::new()),
        };
        findings.push(
            Finding::new("syntax", Severity::Error, Vec::new())
                .with("line", line)
                .with("error", error),
        );
    }

    let mut parsed: Vec<(usize, &Rule)> = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        let number = index + 1;
        if !check_rule(number, rule, input, &mut findings) {
            parsed.push((number, rule));
        }
        let twin = rules[..index].iter().position(|other| {
            other.expr == rule.expr && other.action == rule.action && other.assign == rule.assign
        });
        if let Some(twin) = twin {
            findings.push(Finding::new("duplicate", Severity::Info, vec![twin + 1, number]));
        }
    }

    let model = build(input, &parsed);
    let useless = check_alone(&model, &mut findings);
    let space = Space::new(&model);
    let studies = study(&model, space.as_ref());
    let complete = studies.alone.complete;
    let situations = if complete {
        studies.alone.situations
    } else {
        studies.alone.situations + studies.by_hand.situations
    };
    let all = Rules { model: &model, space: space.as_ref(), parsed: &parsed, input };
    check_together(&all, studies, &useless, &mut findings);

    let ways = space.as_ref().map_or_default(|space| ways_to_deletion(&model, space));
    for (index, way) in ways {
        let mut finding = Finding::new("deletion", Severity::Info, model.numbers([index]))
            .with("cycles", way.cycles);
        finding.example = model.describe(&way.start, &way.steps);
        finding.steps = model.numbers(way.steps);
        findings.push(finding);
    }
    check_watcher(&model, space.as_ref(), input.watch_rules, &mut findings);

    findings.sort_by_key(|finding| finding.severity);
    Report {
        rules: rules
            .iter()
            .enumerate()
            .map(|(index, rule)| RuleLine { number: index + 1, text: rule.raw.clone() })
            .collect(),
        findings,
        situations,
        complete,
    }
}

#[cfg(test)]
#[path = "rule_check_tests.rs"]
mod tests;
