//! Rules of the daemon: `condition | action | assignment`, one per line.
//!
//! The condition language is the one of the former Python daemon:
//! - `path <= 2`, `path >= 2`, `path < 2`, `path > 2`: number comparison;
//! - `path = x`, `path : x`, `path != x`: text (or number) comparison, quotes optional;
//! - `path = true|false|null`: boolean comparison;
//! - `path <op> default_config.key`: comparison with a default setting;
//! - `path: 1.8 - 2.4`: the value is above a random threshold of the range, drawn once and kept
//!   until an action succeeds;
//! - `torrent.name ~ text`: contains, whatever the case;
//! - `tags = x`, `tags != x`: the tag is (not) on the instance;
//! - `torrent.info_hash = <hex>` (or `torrent.info_hash <hex>`);
//! - `AND`, `OR`, `NOT` and parentheses.
//!
//! A condition is parsed once into an [`Expr`] and evaluated against the JSON of an instance.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;

use rand::RngExt;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Cmp {
    fn apply<T: PartialOrd>(self, left: &T, right: &T) -> bool {
        match self {
            Self::Eq => left == right,
            Self::Ne => left != right,
            Self::Lt => left < right,
            Self::Le => left <= right,
            Self::Gt => left > right,
            Self::Ge => left >= right,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Term {
    /// `path <op> default_config.key`
    Default { path: String, op: Cmp, key: String },
    /// `path = true|false|null`
    Literal { path: String, value: Value, negate: bool },
    /// `path: low - high`; `key` identifies the random value in the cache.
    Range { path: String, low: f64, high: f64, key: String },
    /// `path ~ text` (lower case)
    Contains { path: String, needle: String },
    /// `tags = name`
    Tag { name: String, negate: bool },
    /// `torrent.info_hash = hex` (lower case)
    InfoHash { hex: String, negate: bool },
    /// `path < 2`
    Number { path: String, op: Cmp, value: f64 },
    /// `path = text`
    Text { path: String, text: String, negate: bool, bare_number: Option<f64> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Or(Vec<Self>),
    And(Vec<Self>),
    Not(Box<Self>),
    Term(Term),
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub raw: String,
    pub expr: Expr,
    pub action: String,
    pub assign: String,
    /// `default_config.<key>` used by the condition: must exist in the defaults.
    pub default_keys: BTreeSet<String>,
    /// Paths read from the instance: must exist on it.
    pub instance_keys: BTreeSet<String>,
}

// ---------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------

struct Parser<'a> {
    src: &'a str,
    pos: usize,
}

const fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

const fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.'
}

/// Characters of a value written without quotes.
const fn is_bare(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '@' | '.' | '/' | ':' | '-')
}

impl<'a> Parser<'a> {
    const fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn skip_spaces(&mut self) {
        // A space can take several bytes (non-breaking space of a pasted text)
        while let Some(space) = self.peek().filter(|c| c.is_whitespace()) {
            self.pos += space.len_utf8();
        }
    }

    fn eat(&mut self, text: &str) -> bool {
        if self.rest().starts_with(text) {
            self.pos += text.len();
            return true;
        }
        false
    }

    fn take_while(&mut self, accept: impl Fn(char) -> bool) -> &'a str {
        let start = self.pos;
        while self.peek().is_some_and(&accept) {
            self.pos += self.peek().map_or(1, char::len_utf8);
        }
        &self.src[start..self.pos]
    }

    /// `and`/`or`/`not`, whatever the case, as a whole word.
    fn keyword(&mut self, word: &str) -> bool {
        self.skip_spaces();
        let rest = self.rest();
        let Some(head) = rest.get(..word.len()) else {
            return false;
        };
        let boundary = rest[word.len()..].chars().next().is_none_or(|c| !is_ident(c));
        if head.eq_ignore_ascii_case(word) && boundary {
            self.pos += word.len();
            return true;
        }
        false
    }

    fn parse(mut self) -> Result<Expr, String> {
        let expr = self.or()?;
        self.skip_spaces();
        if self.pos < self.src.len() {
            return Err(format!("unexpected text near '{}'", self.rest()));
        }
        Ok(expr)
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut items = vec![self.and()?];
        while self.keyword("or") {
            items.push(self.and()?);
        }
        Ok(if items.len() == 1 { items.remove(0) } else { Expr::Or(items) })
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut items = vec![self.not()?];
        while self.keyword("and") {
            items.push(self.not()?);
        }
        Ok(if items.len() == 1 { items.remove(0) } else { Expr::And(items) })
    }

    fn not(&mut self) -> Result<Expr, String> {
        if self.keyword("not") {
            return Ok(Expr::Not(Box::new(self.not()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, String> {
        self.skip_spaces();
        if self.eat("(") {
            let inner = self.or()?;
            self.skip_spaces();
            if !self.eat(")") {
                return Err("missing ')'".to_string());
            }
            return Ok(inner);
        }
        self.term().map(Expr::Term)
    }

    fn operator(&mut self) -> Result<&'static str, String> {
        self.skip_spaces();
        for op in ["<=", ">=", "!=", "<", ">", "=", ":", "~"] {
            if self.eat(op) {
                return Ok(op);
            }
        }
        Err(format!("operator expected near '{}'", self.rest()))
    }

    /// `"text"`, `'text'` or a word without quotes.
    fn value(&mut self) -> Result<(String, bool), String> {
        self.skip_spaces();
        if let Some(quote @ ('"' | '\'')) = self.peek() {
            self.pos += 1;
            let text = self.take_while(|c| c != quote);
            if text.is_empty() || !self.eat(&quote.to_string()) {
                return Err("unterminated or empty quoted value".to_string());
            }
            Ok((text.to_string(), true))
        } else {
            let word = self.take_while(is_bare);
            if word.is_empty() {
                return Err(format!("value expected near '{}'", self.rest()));
            }
            Ok((word.to_string(), false))
        }
    }

    /// `1.8 - 2.4` right after a `:`; nothing is consumed when it is not a range. Gives the
    /// bounds, the text of the low bound and the text from the low bound to the end.
    fn range(&mut self) -> Option<(f64, f64, &'a str, &'a str, &'a str)> {
        let start = self.pos;
        self.skip_spaces();
        let tail_start = self.pos;
        let low_text = self.take_while(|c| c.is_ascii_digit() || c == '.');
        self.skip_spaces();
        let dash = self.eat("-");
        self.skip_spaces();
        let high_text = self.take_while(|c| c.is_ascii_digit() || c == '.');
        if let (true, Ok(low), Ok(high)) = (dash, low_text.parse::<f64>(), high_text.parse::<f64>())
        {
            return Some((low, high, low_text, high_text, &self.src[tail_start..self.pos]));
        }
        self.pos = start;
        None
    }

    fn term(&mut self) -> Result<Term, String> {
        self.skip_spaces();
        if !self.peek().is_some_and(is_ident_start) {
            return Err(format!("condition expected near '{}'", self.rest()));
        }
        let path = self.take_while(is_ident).to_string();

        // `torrent.info_hash <hex>`, without an operator, is accepted like `=`
        if path == "torrent.info_hash" {
            let before = self.pos;
            self.skip_spaces();
            let hex = self.take_while(|c| c.is_ascii_hexdigit());
            let ends = self.peek().is_none_or(|c| c.is_whitespace() || c == ')');
            if !hex.is_empty() && ends {
                return Ok(Term::InfoHash { hex: hex.to_lowercase(), negate: false });
            }
            self.pos = before;
        }

        let op = self.operator()?;

        if op == ":" {
            if let Some((low, high, low_text, high_text, tail)) = self.range() {
                let key = range_key(&path, low_text, high_text, tail);
                return Ok(Term::Range { path, low, high, key });
            }
        }

        let (value, quoted) = self.value()?;
        build_term(path, op, value, quoted)
    }
}

/// A number of a rule as Python writes it: `2`, `2.0`, `0.5`.
fn python_number(text: &str) -> String {
    if text.contains('.') {
        text.parse::<f64>().map_or_else(|_| text.to_string(), |value| format!("{value:?}"))
    } else {
        text.parse::<u64>().map_or_else(|_| text.to_string(), |value| value.to_string())
    }
}

/// Key of the random threshold of `path: low - high`, written exactly as the Python daemon wrote
/// it, so that the same conditions share a threshold. `tail` is the text from the low bound to
/// the end of the range. Python rewrote the text of the range inside its own key (the
/// substitutions of the other operators also applied to it): as a result, the spaces between
/// `:` and the low bound do not matter, everything else does.
fn range_key(path: &str, low_text: &str, high_text: &str, tail: &str) -> String {
    let split = tail.find(' ').unwrap_or(tail.len());
    let (token, rest) = tail.split_at(split);
    let mangled = if path == "tags" {
        format!("(\"{token}\" in __tags__){rest}")
    } else {
        format!("(str(__get__(\"{path}\", \"\")) == \"{token}\"){rest}")
    };
    format!("{path}:{}:{}:{mangled}", python_number(low_text), python_number(high_text))
}

fn cmp_of(op: &str) -> Option<Cmp> {
    match op {
        "=" | ":" => Some(Cmp::Eq),
        "!=" => Some(Cmp::Ne),
        "<" => Some(Cmp::Lt),
        "<=" => Some(Cmp::Le),
        ">" => Some(Cmp::Gt),
        ">=" => Some(Cmp::Ge),
        _ => None,
    }
}

fn build_term(path: String, op: &str, value: String, quoted: bool) -> Result<Term, String> {
    if !quoted {
        if let (Some(key), Some(op)) = (value.strip_prefix("default_config."), cmp_of(op)) {
            return Ok(Term::Default { path, op, key: key.to_string() });
        }
    }

    if path == "tags" {
        return match op {
            "=" | ":" => Ok(Term::Tag { name: value, negate: false }),
            "!=" => Ok(Term::Tag { name: value, negate: true }),
            _ => Err(format!("'{op}' cannot be used with tags")),
        };
    }

    if op == "~" {
        return Ok(Term::Contains { path, needle: value.to_lowercase() });
    }

    if path == "torrent.info_hash" && matches!(op, "=" | ":" | "!=") {
        return Ok(Term::InfoHash { hex: value.to_lowercase(), negate: op == "!=" });
    }

    if !quoted && matches!(op, "=" | ":" | "!=") {
        let literal = match value.to_ascii_lowercase().as_str() {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            "null" => Some(Value::Null),
            _ => None,
        };
        if let Some(value) = literal {
            return Ok(Term::Literal { path, value, negate: op == "!=" });
        }
    }

    match op {
        "<" | "<=" | ">" | ">=" => {
            let number = value
                .parse::<f64>()
                .map_err(|_| format!("a number is expected after '{op}', not '{value}'"))?;
            let op = cmp_of(op).ok_or_else(|| format!("unknown operator '{op}'"))?;
            Ok(Term::Number { path, op, value: number })
        }
        "=" | ":" | "!=" => {
            let bare_number = if quoted { None } else { value.parse::<f64>().ok() };
            Ok(Term::Text { path, text: value, negate: op == "!=", bare_number })
        }
        _ => Err(format!("unknown operator '{op}'")),
    }
}

pub fn parse_condition(condition: &str) -> Result<Expr, String> {
    Parser::new(condition).parse()
}

fn collect_keys(expr: &Expr, defaults: &mut BTreeSet<String>, instance: &mut BTreeSet<String>) {
    match expr {
        Expr::Or(items) | Expr::And(items) => {
            for item in items {
                collect_keys(item, defaults, instance);
            }
        }
        Expr::Not(inner) => collect_keys(inner, defaults, instance),
        Expr::Term(term) => match term {
            Term::Default { path, key, .. } => {
                defaults.insert(key.clone());
                instance.insert(path.clone());
            }
            Term::Literal { path, .. }
            | Term::Range { path, .. }
            | Term::Contains { path, .. }
            | Term::Number { path, .. }
            | Term::Text { path, .. } => {
                instance.insert(path.clone());
            }
            Term::Tag { .. } | Term::InfoHash { .. } => {}
        },
    }
}

/// Why a line of the rules file was not kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleProblem {
    /// Not `condition | action | assignment`.
    Invalid(String),
    /// The condition cannot be read.
    Syntax { line: String, error: String },
}

/// Reads the rules file: comments and empty lines are skipped, a wrong line does not prevent
/// the others from loading.
pub fn parse_rules(text: &str) -> (Vec<Rule>, Vec<RuleProblem>) {
    let mut rules = Vec::new();
    let mut problems = Vec::new();

    for line in
        text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let parts: Vec<&str> = line.splitn(3, '|').map(str::trim).collect();
        let [condition, action, assign] = parts[..] else {
            problems.push(RuleProblem::Invalid(line.to_string()));
            continue;
        };

        match parse_condition(condition) {
            Ok(expr) => {
                let (mut default_keys, mut instance_keys) = (BTreeSet::new(), BTreeSet::new());
                collect_keys(&expr, &mut default_keys, &mut instance_keys);
                rules.push(Rule {
                    raw: line.to_string(),
                    expr,
                    action: action.to_string(),
                    assign: assign.to_string(),
                    default_keys,
                    instance_keys,
                });
            }
            Err(error) => problems.push(RuleProblem::Syntax { line: line.to_string(), error }),
        }
    }

    (rules, problems)
}

// ---------------------------------------------------------------------------
// Evaluation
// ---------------------------------------------------------------------------

/// Value at `a.b.c`, going through objects only.
pub fn get_path<'v>(data: &'v Value, path: &str) -> Option<&'v Value> {
    path.split('.').try_fold(data, |current, part| current.as_object()?.get(part))
}

/// The number of a value, like `float()`.
fn to_float(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// The number at `path`, 0 when it is missing or is not a number.
fn get_num(data: &Value, path: &str) -> f64 {
    get_path(data, path).and_then(to_float).unwrap_or(0.0)
}

/// Text of a value like `str()`: `True`, `None`, `1.0`...
fn to_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Null => "None".to_string(),
        other => other.to_string(),
    }
}

/// Everything a condition reads.
pub struct EvalContext<'a> {
    pub instance: &'a Value,
    pub defaults: &'a Value,
}

/// Random thresholds of the `a: 1 - 2` conditions: drawn once, then kept until an action
/// succeeds (see `Manager`), so a rule does not flip at every cycle.
#[derive(Default)]
pub struct RandomCache {
    values: HashMap<String, f64>,
    /// Draws `low..=high` (`low <= high`); the system generator when `None`.
    source: Option<RandomSource>,
}

/// A generator of uniform numbers in `low..=high`.
pub type RandomSource = Box<dyn FnMut(f64, f64) -> f64 + Send>;

impl std::fmt::Debug for RandomCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RandomCache").field("values", &self.values).finish_non_exhaustive()
    }
}

impl RandomCache {
    /// A cache that draws its numbers from `source` (tests, reproducible runs).
    pub fn with_source(source: RandomSource) -> Self {
        Self { values: HashMap::new(), source: Some(source) }
    }

    fn get(&mut self, key: &str, low: f64, high: f64) -> f64 {
        let source = &mut self.source;
        *self.values.entry(key.to_string()).or_insert_with(|| {
            let (low, high) = if low > high { (high, low) } else { (low, high) };
            source
                .as_mut()
                .map_or_else(|| rand::rng().random_range(low..=high), |draw| draw(low, high))
        })
    }

    /// The thresholds currently kept, sorted by key.
    pub fn snapshot(&self) -> Vec<(String, f64)> {
        let mut entries: Vec<_> = self.values.iter().map(|(k, v)| (k.clone(), *v)).collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    }

    /// Takes over thresholds drawn elsewhere (see [`Self::snapshot`]).
    pub fn restore(&mut self, values: &[(String, f64)]) {
        self.values.extend(values.iter().cloned());
    }

    /// Forgets the values that were used by a rule whose action succeeded.
    pub fn clear(&mut self, keys: &[String]) {
        for key in keys {
            self.values.remove(key);
        }
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

fn hex_of_info_hash(instance: &Value) -> String {
    get_path(instance, "torrent.info_hash").and_then(Value::as_array).map_or_default(|bytes| {
        bytes.iter().filter_map(Value::as_u64).fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{:02x}", byte & 0xff);
            hex
        })
    })
}

fn literal_matches(value: Option<&Value>, literal: &Value) -> bool {
    match (value, literal) {
        (None | Some(Value::Null), Value::Null) => true,
        (Some(Value::Bool(left)), Value::Bool(right)) => left == right,
        (Some(Value::Number(number)), Value::Bool(flag)) => {
            number.as_f64() == Some(f64::from(u8::from(*flag)))
        }
        _ => false,
    }
}

fn compare_default(instance: Option<&Value>, default: Option<&Value>, op: Cmp) -> bool {
    if let (Some(left), Some(right)) = (instance.and_then(to_float), default.and_then(to_float)) {
        return op.apply(&left, &right);
    }
    let text = |value: Option<&Value>| value.map_or_else(|| "None".to_string(), to_text);
    op.apply(&text(instance), &text(default))
}

fn text_matches(value: Option<&Value>, text: &str, bare_number: Option<f64>) -> bool {
    if let (Some(Value::Number(number)), Some(expected)) = (value, bare_number) {
        return number.as_f64() == Some(expected);
    }
    value.map_or_else(String::new, to_text) == text
}

impl Term {
    fn eval(&self, ctx: &EvalContext<'_>, cache: &mut RandomCache, used: &mut Vec<String>) -> bool {
        match self {
            Self::Default { path, op, key } => {
                compare_default(get_path(ctx.instance, path), get_path(ctx.defaults, key), *op)
            }
            Self::Literal { path, value, negate } => {
                literal_matches(get_path(ctx.instance, path), value) != *negate
            }
            Self::Range { path, low, high, key } => {
                let threshold = cache.get(key, *low, *high);
                used.push(key.clone());
                get_num(ctx.instance, path) > threshold
            }
            Self::Contains { path, needle } => get_path(ctx.instance, path)
                .map_or_else(String::new, to_text)
                .to_lowercase()
                .contains(needle),
            Self::Tag { name, negate } => {
                let present = get_path(ctx.instance, "tags").is_some_and(|tags| match tags {
                    Value::Array(items) => items.iter().any(|tag| tag.as_str() == Some(name)),
                    Value::String(text) => text.split(',').any(|tag| tag.trim() == name),
                    _ => false,
                });
                present != *negate
            }
            Self::InfoHash { hex, negate } => (hex_of_info_hash(ctx.instance) == *hex) != *negate,
            Self::Number { path, op, value } => op.apply(&get_num(ctx.instance, path), value),
            Self::Text { path, text, negate, bare_number } => {
                text_matches(get_path(ctx.instance, path), text, *bare_number) != *negate
            }
        }
    }
}

impl Expr {
    /// `used` receives the random thresholds read by the conditions that were evaluated.
    pub fn eval(
        &self,
        ctx: &EvalContext<'_>,
        cache: &mut RandomCache,
        used: &mut Vec<String>,
    ) -> bool {
        match self {
            Self::Or(items) => items.iter().any(|item| item.eval(ctx, cache, used)),
            Self::And(items) => items.iter().all(|item| item.eval(ctx, cache, used)),
            Self::Not(inner) => !inner.eval(ctx, cache, used),
            Self::Term(term) => term.eval(ctx, cache, used),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn instance() -> Value {
        json!({
            "id": "7",
            "tags": ["P", "SR"],
            "torrent": {
                "name": "Linux.ISO.Collection",
                "announce": "https://Tracker.Example/announce?key=1",
                "info_hash": [171, 205, 1, 2],
            },
            "config": { "upload_rate": 1.1, "port": 6881, "randomize_rates": true },
            "stats": {
                "state": "Running",
                "seeders": 2,
                "leechers": 0,
                "ratio": 2.0,
                "is_idling": false,
                "idling_reason": null,
                "stop_condition_met": false,
            },
        })
    }

    fn defaults() -> Value {
        json!({ "upload_rate": 50, "port": 6881, "client_type": "qbittorrent" })
    }

    fn check(condition: &str) -> bool {
        let expr = parse_condition(condition).unwrap_or_else(|e| panic!("{condition}: {e}"));
        let (instance, defaults) = (instance(), defaults());
        let ctx = EvalContext { instance: &instance, defaults: &defaults };
        expr.eval(&ctx, &mut RandomCache::default(), &mut Vec::new())
    }

    #[test]
    fn non_breaking_spaces_are_spaces() {
        // U+00A0 and U+202F, typed by a French keyboard or pasted from a page
        for space in ['\u{a0}', '\u{202f}'] {
            let text = format!(
                "stats.ratio{space}>{space}2{space}AND{space}tags{space}={space}P | stop |"
            );
            let (rules, problems) = parse_rules(&text);
            assert_eq!((rules.len(), problems.len()), (1, 0), "{text}");
            let plain = parse_condition("stats.ratio > 2 AND tags = P").unwrap();
            assert_eq!(format!("{:?}", rules[0].expr), format!("{plain:?}"));
        }
    }

    #[test]
    fn numbers_are_compared_as_numbers() {
        assert!(check("stats.seeders <= 2"));
        assert!(check("stats.seeders >= 2"));
        assert!(!check("stats.seeders > 2"));
        assert!(check("stats.leechers < 1"));
        assert!(check("config.upload_rate > 1"));
        assert!(check("config.upload_rate <= 1.1"));
    }

    #[test]
    fn a_missing_number_is_zero() {
        assert!(check("stats.nothing < 1"));
        assert!(!check("stats.nothing > 0"));
    }

    #[test]
    fn equality_works_on_numbers_and_text() {
        assert!(check("stats.leechers = 0"));
        assert!(check("stats.seeders != 3"));
        assert!(check("config.upload_rate = 1.1"));
        assert!(check("config.upload_rate != 1.2"));
        assert!(check("stats.state = Running"));
        assert!(check("stats.state = \"Running\""));
        assert!(check("stats.state: Running"));
        assert!(check("stats.state != \"Stopped\""));
        assert!(!check("stats.state = \"running\""));
    }

    #[test]
    fn booleans_and_null() {
        assert!(check("stats.is_idling = false"));
        assert!(check("stats.stop_condition_met = False"));
        assert!(!check("stats.is_idling = true"));
        assert!(check("stats.idling_reason = null"));
        assert!(check("stats.idling_reason: NULL"));
        assert!(check("stats.is_idling != true"));
        assert!(check("config.randomize_rates = true"));
    }

    #[test]
    fn tags_are_looked_up_on_the_instance() {
        assert!(check("tags = P"));
        assert!(check("tags: SR"));
        assert!(check("tags = \"P\""));
        assert!(check("tags != X"));
        assert!(!check("tags != P"));
        assert!(!check("tags = X"));
    }

    #[test]
    fn contains_ignores_the_case() {
        assert!(check("torrent.name ~ iso"));
        assert!(check("torrent.name ~ \"LINUX.iso\""));
        assert!(check("torrent.announce ~ tracker.example"));
        assert!(!check("torrent.name ~ windows"));
    }

    fn range_key_of(condition: &str) -> String {
        match parse_condition(condition).unwrap() {
            Expr::Term(Term::Range { key, .. }) => key,
            other => panic!("not a range: {other:?}"),
        }
    }

    #[test]
    fn range_keys_are_the_python_ones() {
        assert_eq!(
            range_key_of("stats.ratio: 1.8 - 2.4"),
            r#"stats.ratio:1.8:2.4:(str(__get__("stats.ratio", "")) == "1.8") - 2.4"#
        );
        assert_eq!(
            range_key_of("stats.ratio:2-2"),
            r#"stats.ratio:2:2:(str(__get__("stats.ratio", "")) == "2-2")"#
        );
        assert_eq!(
            range_key_of("stats.ratio: 2.0 - 5."),
            r#"stats.ratio:2.0:5.0:(str(__get__("stats.ratio", "")) == "2.0") - 5."#
        );
        // Python shared one threshold between these two writings
        assert_eq!(range_key_of("stats.ratio:1.8 - 2.4"), range_key_of("stats.ratio:   1.8 - 2.4"));
        assert_ne!(range_key_of("stats.ratio: 1.8 - 2.4"), range_key_of("stats.ratio: 1.8 -2.4"));
    }

    #[test]
    fn info_hash_is_compared_in_hex() {
        assert!(check("torrent.info_hash = abcd0102"));
        assert!(check("torrent.info_hash: \"ABCD0102\""));
        assert!(!check("torrent.info_hash = 00"));
        assert!(check("torrent.info_hash abcd0102"));
        assert!(check("torrent.info_hash ABCD0102 AND tags != x"));
    }

    #[test]
    fn comparison_with_the_default_config() {
        assert!(check("config.upload_rate < default_config.upload_rate"));
        assert!(check("config.upload_rate != default_config.upload_rate"));
        assert!(check("config.port = default_config.port"));
        assert!(!check("config.port != default_config.port"));
    }

    #[test]
    fn connectors_parentheses_and_not() {
        assert!(check("stats.seeders <= 2 AND tags = P"));
        assert!(!check("stats.seeders > 2 AND tags = P"));
        assert!(check("stats.seeders > 2 OR tags = P"));
        assert!(check("stats.seeders > 2 or tags = P"));
        assert!(check("(stats.seeders > 2 OR tags = P) AND tags != X"));
        assert!(check("NOT tags = X"));
        assert!(check("stats.seeders = 1 OR stats.seeders = 2 AND tags = P"));
        assert!(!check("(stats.seeders = 1 OR stats.seeders = 2) AND tags = X"));
    }

    #[test]
    fn a_range_is_a_random_threshold_kept_until_cleared() {
        let expr = parse_condition("stats.ratio: 1.8 - 2.4").unwrap();
        let (instance, defaults) = (instance(), defaults());
        let ctx = EvalContext { instance: &instance, defaults: &defaults };
        let mut cache = RandomCache::default();

        let mut used = Vec::new();
        let first = expr.eval(&ctx, &mut cache, &mut used);
        assert_eq!(used.len(), 1);
        assert_eq!(cache.len(), 1);
        // ratio 2.0 is above the threshold when it falls in 1.8..2.0
        for _ in 0..20 {
            assert_eq!(expr.eval(&ctx, &mut cache, &mut Vec::new()), first);
        }

        cache.clear(&used);
        assert!(cache.is_empty());
    }

    #[test]
    fn a_range_with_low_above_high_still_works() {
        let expr = parse_condition("stats.ratio: 2.4 - 1.8").unwrap();
        let (instance, defaults) = (instance(), defaults());
        let ctx = EvalContext { instance: &instance, defaults: &defaults };
        let mut cache = RandomCache::default();
        let _ = expr.eval(&ctx, &mut cache, &mut Vec::new());
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn wrong_conditions_are_reported() {
        for bad in [
            "stats.seeders <",
            "stats.seeders <= many",
            "tags < P",
            "(tags = P",
            "stats.seeders 2",
            "= 3",
            "tags = P AND",
            "stats.state = \"open",
        ] {
            assert!(parse_condition(bad).is_err(), "{bad} should not parse");
        }
    }

    #[test]
    fn rules_are_read_line_by_line() {
        let text = "\
# comment
   # indented comment

stats.seeders <= 2 AND tags != P | addtags | P
tags = end AND stats.state != \"Stopped\" | stop |
stats.state: Stopped AND tags = end | delete | watchfile,archive
broken line without bars
stats.seeders <= | addtags | P
";
        let (rules, problems) = parse_rules(text);
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].action, "addtags");
        assert_eq!(rules[0].assign, "P");
        assert_eq!(rules[1].action, "stop");
        assert_eq!(rules[1].assign, "");
        assert_eq!(rules[2].assign, "watchfile,archive");
        assert_eq!(problems.len(), 2);
        assert!(matches!(problems[0], RuleProblem::Invalid(_)));
        assert!(matches!(problems[1], RuleProblem::Syntax { .. }));
    }

    #[test]
    fn the_assignment_may_contain_bars() {
        let (rules, _) = parse_rules("tags = a | update | config.x = \"a|b\"");
        assert_eq!(rules[0].assign, "config.x = \"a|b\"");
    }

    #[test]
    fn keys_to_validate_are_collected() {
        let (rules, _) = parse_rules(
            "config.upload_rate != default_config.upload_rate AND tags = F AND stats.seeders > 1 AND torrent.info_hash = ab | stop |",
        );
        let rule = &rules[0];
        assert_eq!(rule.default_keys.iter().collect::<Vec<_>>(), vec!["upload_rate"]);
        assert_eq!(
            rule.instance_keys.iter().map(String::as_str).collect::<Vec<_>>(),
            vec!["config.upload_rate", "stats.seeders"]
        );
    }

    #[test]
    fn the_default_rules_all_parse() {
        let (rules, problems) = parse_rules(include_str!("default_rules.txt"));
        assert!(problems.is_empty(), "{problems:?}");
        assert!(rules.len() > 1);
    }

    #[test]
    fn paths_follow_objects_only() {
        let data = instance();
        assert_eq!(get_path(&data, "stats.state"), Some(&json!("Running")));
        assert_eq!(get_path(&data, "stats.idling_reason"), Some(&Value::Null));
        assert!(get_path(&data, "stats.missing").is_none());
        assert!(get_path(&data, "tags.0").is_none());
    }
}
