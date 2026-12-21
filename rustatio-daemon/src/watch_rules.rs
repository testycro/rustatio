//! Rules of the log watcher: `condition | action | tags | options`, one per line.
//!
//! They use the condition language of the daemon rules (see [`crate::rules`]), evaluated
//! against the log line and the torrent it is about:
//! - `log.level` (`TRACE`, `DEBUG`, `INFO`, `WARN`, `ERROR`), `log.message` (the whole line),
//!   `log.error` (the text after the torrent name), `log.torrent` (the torrent name),
//!   `log.announcing` (`true` while an announce is running, always `true` when the app does
//!   not log its announces);
//! - the fields of the torrent: `tags`, `stats.state`, `torrent.announce`...
//!
//! `log.message ~ "unregistered torrent"` detects a word or a sentence, whatever the case.
//!
//! The watcher only does what it did before, with more freedom:
//! - actions: `pause`, `stop` or `addtags`, undone when the duration is over (resume, start,
//!   remove the tags);
//! - tags: the tags put on the torrent (`{time}` is replaced by the time of the action);
//!   `pause` and `stop` without tags use `Err {time}`, as before;
//! - options, the own settings of each rule: `strikes=3` (matches before the action),
//!   `window=1h` (strikes forgotten after this time without a match), `duration=30min` (how
//!   long the action lasts, `0` = for good), `announce=130` (how long after an announce
//!   `log.announcing` stays true), `announce_on=announcing` (words of an INFO line that starts
//!   an announce), `reset_on=complete/successfully` (words of an INFO line that ends it well
//!   and forgets the strikes of the rule). Words are separated by `/`, quoted when they hold
//!   spaces (`reset_on="announce ok"/done`); an empty list turns the keyword off. A missing
//!   option takes the built-in value below, which is what the former watcher did; nothing
//!   comes from the settings of the daemon, which only turn the watcher on or off.

use crate::rules::{parse_condition, Expr, RuleProblem};

/// Rules a new installation starts with: the behaviour of the former watcher.
pub const DEFAULT_WATCH_RULES: &str = include_str!("default_watcher_rules.txt");

/// Values of an option left out of a rule.
pub const DEFAULT_STRIKES: u64 = 3;
pub const DEFAULT_WINDOW: f64 = 3600.0;
pub const DEFAULT_DURATION: f64 = 3600.0;
pub const DEFAULT_ANNOUNCE: f64 = 130.0;
pub const DEFAULT_ANNOUNCE_ON: &[&str] = &["announcing"];
pub const DEFAULT_RESET_ON: &[&str] = &["complete", "successfully"];

/// What the watcher may do to a torrent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchAction {
    Pause,
    Stop,
    AddTags,
}

impl WatchAction {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "pause" => Some(Self::Pause),
            "stop" => Some(Self::Stop),
            "addtags" => Some(Self::AddTags),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Stop => "stop",
            Self::AddTags => "addtags",
        }
    }

    /// The action that undoes this one.
    pub const fn revert(self) -> &'static str {
        match self {
            Self::Pause => "resume",
            Self::Stop => "start",
            Self::AddTags => "removetags",
        }
    }
}

#[derive(Debug, Clone)]
pub struct WatchRule {
    /// Number of the rule (1 for the first one), used to name its strikes.
    pub number: usize,
    pub raw: String,
    pub expr: Expr,
    pub action: WatchAction,
    /// Tags to put on the torrent, `{time}` not yet replaced.
    pub tags: Vec<String>,
    /// Matches before the action.
    pub strikes: u64,
    /// Seconds without a match before the strikes are forgotten.
    pub window: f64,
    /// Seconds, 0 = never undone.
    pub duration: f64,
    /// Seconds after an announce during which `log.announcing` is true.
    pub announce: f64,
    /// Words (lower case) of an INFO line that starts an announce.
    pub announce_on: Vec<String>,
    /// Words (lower case) of an INFO line that forgets the strikes of the rule.
    pub reset_on: Vec<String>,
}

impl WatchRule {
    /// `message` (lower case) holds one of `words`.
    fn has_word(words: &[String], message: &str) -> bool {
        words.iter().any(|word| message.contains(word.as_str()))
    }

    /// An INFO line that starts an announce for this rule.
    pub fn starts_announce(&self, message: &str) -> bool {
        Self::has_word(&self.announce_on, message)
    }

    /// An INFO line that forgets the strikes of this rule.
    pub fn resets(&self, message: &str) -> bool {
        Self::has_word(&self.reset_on, message)
    }

    /// Tags put by the rule; `pause` and `stop` put `Err {time}` when none are given.
    pub fn tag_templates(&self) -> Vec<String> {
        if self.tags.is_empty() && self.action != WatchAction::AddTags {
            return vec!["Err {time}".to_string()];
        }
        self.tags.clone()
    }
}

/// `3600`, `90s`, `30min`, `30m`, `2h`, `1h30`, `1d`.
pub fn parse_duration(text: &str) -> Option<f64> {
    let text = text.trim().to_ascii_lowercase();
    if text.is_empty() {
        return None;
    }
    if let Ok(seconds) = text.parse::<f64>() {
        return (seconds >= 0.0).then_some(seconds);
    }
    // `1h30`: hours then minutes
    if let Some((hours, minutes)) = text.split_once('h') {
        if let (Ok(hours), Ok(minutes)) =
            (hours.parse::<f64>(), minutes.trim_end_matches("min").trim_end_matches('m').parse())
        {
            let minutes: f64 = minutes;
            return (hours >= 0.0 && minutes >= 0.0)
                .then_some(hours.mul_add(3600.0, minutes * 60.0));
        }
    }
    let units = [("min", 60.0), ("s", 1.0), ("m", 60.0), ("h", 3600.0), ("d", 86400.0)];
    for (unit, factor) in units {
        if let Some(number) = text.strip_suffix(unit) {
            if let Ok(value) = number.trim().parse::<f64>() {
                return (value >= 0.0).then_some(value * factor);
            }
        }
    }
    None
}

/// `a b="c d" e` → `a`, `b="c d"`, `e`: spaces, commas and semicolons split, not in quotes.
fn split_options(text: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for ch in text.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                current.push(ch);
            }
            ' ' | ',' | ';' | '\t' if !quoted => {
                if !current.is_empty() {
                    items.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        items.push(current);
    }
    items
}

/// `announcing`, `complete/successfully`, `"announce ok"/done`, `""` (none).
fn parse_words(value: &str) -> Vec<String> {
    value
        .split('/')
        .map(|word| word.trim().trim_matches('"').trim().to_lowercase())
        .filter(|word| !word.is_empty())
        .collect()
}

fn parse_options(text: &str, rule: &mut WatchRule) -> Result<(), String> {
    for item in split_options(text) {
        let Some((key, value)) = item.split_once('=') else {
            return Err(format!("option '{item}' must be written key=value"));
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "strikes" => {
                let strikes =
                    value.parse::<u64>().ok().filter(|n| *n > 0).ok_or_else(|| {
                        format!("strikes must be a number above 0, not '{value}'")
                    })?;
                rule.strikes = strikes;
            }
            "window" => {
                rule.window = parse_duration(value)
                    .filter(|seconds| *seconds > 0.0)
                    .ok_or_else(|| format!("window must be a duration above 0, not '{value}'"))?;
            }
            "duration" => {
                rule.duration = parse_duration(value)
                    .ok_or_else(|| format!("unreadable duration '{value}'"))?;
            }
            "announce" => {
                rule.announce = parse_duration(value)
                    .filter(|seconds| *seconds > 0.0)
                    .ok_or_else(|| format!("announce must be a duration above 0, not '{value}'"))?;
            }
            "announce_on" => rule.announce_on = parse_words(value),
            "reset_on" => rule.reset_on = parse_words(value),
            other => return Err(format!("unknown option '{other}'")),
        }
    }
    Ok(())
}

fn parse_line(line: &str, number: usize) -> Result<WatchRule, String> {
    let parts: Vec<&str> = line.splitn(4, '|').map(str::trim).collect();
    if parts.len() < 3 {
        return Err("expected condition | action | tags | options".to_string());
    }
    let expr = parse_condition(parts[0])?;
    let action = WatchAction::parse(parts[1]).ok_or_else(|| {
        format!("action '{}' is not allowed for the watcher (pause, stop, addtags)", parts[1])
    })?;
    let tags: Vec<String> = parts[2]
        .split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_string)
        .collect();
    if action == WatchAction::AddTags && tags.is_empty() {
        return Err("addtags needs at least one tag".to_string());
    }

    let mut rule = WatchRule {
        number,
        raw: line.to_string(),
        expr,
        action,
        tags,
        strikes: DEFAULT_STRIKES,
        window: DEFAULT_WINDOW,
        duration: DEFAULT_DURATION,
        announce: DEFAULT_ANNOUNCE,
        announce_on: DEFAULT_ANNOUNCE_ON.iter().map(|word| (*word).to_string()).collect(),
        reset_on: DEFAULT_RESET_ON.iter().map(|word| (*word).to_string()).collect(),
    };
    if let Some(options) = parts.get(3) {
        parse_options(options, &mut rule)?;
    }
    Ok(rule)
}

/// Reads the watcher rules file: comments and empty lines are skipped, a wrong line does not
/// prevent the others from loading.
pub fn parse_watch_rules(text: &str) -> (Vec<WatchRule>, Vec<RuleProblem>) {
    let mut rules = Vec::new();
    let mut problems = Vec::new();
    let lines =
        text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'));

    for line in lines {
        match parse_line(line, rules.len() + 1) {
            Ok(rule) => rules.push(rule),
            Err(error) => problems.push(RuleProblem::Syntax { line: line.to_string(), error }),
        }
    }
    (rules, problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_accept_units() {
        assert_eq!(parse_duration("3600"), Some(3600.0));
        assert_eq!(parse_duration("90s"), Some(90.0));
        assert_eq!(parse_duration("30min"), Some(1800.0));
        assert_eq!(parse_duration("30m"), Some(1800.0));
        assert_eq!(parse_duration("2h"), Some(7200.0));
        assert_eq!(parse_duration("1h30"), Some(5400.0));
        assert_eq!(parse_duration("1d"), Some(86400.0));
        assert_eq!(parse_duration("0"), Some(0.0));
        assert_eq!(parse_duration("soon"), None);
        assert_eq!(parse_duration("-5"), None);
    }

    #[test]
    fn a_full_rule_is_read() {
        let text = "log.message ~ \"unregistered torrent\" | stop | Dead, {time} | \
                    strikes=1 window=10min duration=0 announce=1min";
        let (rules, problems) = parse_watch_rules(text);
        assert!(problems.is_empty(), "{problems:?}");
        let rule = &rules[0];
        assert_eq!(rule.number, 1);
        assert_eq!(rule.action, WatchAction::Stop);
        assert_eq!(rule.tags, vec!["Dead".to_string(), "{time}".to_string()]);
        assert_eq!(rule.strikes, 1);
        assert_eq!(rule.window, 600.0);
        assert_eq!(rule.duration, 0.0);
        assert_eq!(rule.announce, 60.0);
    }

    #[test]
    fn missing_options_take_the_built_in_values() {
        let (rules, problems) = parse_watch_rules("log.level = WARN | pause |");
        assert_eq!(problems.len(), 0);
        assert_eq!(rules[0].strikes, DEFAULT_STRIKES);
        assert_eq!(rules[0].window, DEFAULT_WINDOW);
        assert_eq!(rules[0].duration, DEFAULT_DURATION);
        assert_eq!(rules[0].announce, DEFAULT_ANNOUNCE);
        assert_eq!(rules[0].announce_on, vec!["announcing".to_string()]);
        assert_eq!(rules[0].reset_on, vec!["complete".to_string(), "successfully".to_string()]);
        assert_eq!(rules[0].tag_templates(), vec!["Err {time}".to_string()]);
    }

    #[test]
    fn keywords_can_be_changed_quoted_or_turned_off() {
        let text = "log.level ~ WARN | pause | | announce_on=Announcing/\"sending announce\" \
                    reset_on=\"\"";
        let (rules, problems) = parse_watch_rules(text);
        assert!(problems.is_empty(), "{problems:?}");
        let rule = &rules[0];
        assert_eq!(
            rule.announce_on,
            vec!["announcing".to_string(), "sending announce".to_string()]
        );
        assert_eq!(rule.reset_on.len(), 0);
        assert!(rule.starts_announce("[t] sending announce to tracker"));
        assert!(!rule.resets("[t] announce completed successfully"));
    }

    #[test]
    fn wrong_lines_are_reported_and_skipped() {
        let text = "# comment\n\
                    log.level = WARN | delete | x\n\
                    log.level = WARN | addtags |\n\
                    log.level = WARN | pause | | strikes=zero\n\
                    log.level = WARN | pause | | colour=red\n\
                    log.level = WARN | pause | | window=0\n\
                    log.level = | pause |\n\
                    log.level = WARN | pause | | strikes=2";
        let (rules, problems) = parse_watch_rules(text);
        assert_eq!(problems.len(), 6);
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].number, 1);
        assert_eq!(rules[0].strikes, 2);
    }

    #[test]
    fn the_default_rules_load() {
        let (rules, problems) = parse_watch_rules(DEFAULT_WATCH_RULES);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].action, WatchAction::Pause);
    }
}
