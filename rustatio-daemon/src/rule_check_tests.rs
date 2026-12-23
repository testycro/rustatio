#![allow(clippy::unwrap_used, clippy::excessive_nesting)]

use std::sync::Arc;

use super::*;
use crate::config::{ConfigManager, DaemonPaths};
use crate::engine::Engine;
use crate::logger::{DaemonLog, Level};
use crate::preview::NoteTaker;

fn defaults() -> Value {
    json!({ "upload_rate": 50.0, "download_rate": 100.0, "port": 6881 })
}

fn report_with(rules: &str, watch_rules: &str) -> Report {
    check(&Input { rules, watch_rules, defaults: &defaults(), sample: None })
}

fn report(rules: &str) -> Report {
    report_with(rules, "")
}

fn codes(rules: &str) -> Vec<(&'static str, Vec<usize>)> {
    report(rules).findings.iter().map(|f| (f.code, f.rules.clone())).collect()
}

fn model_of(rules: &str) -> Model {
    let (parsed, problems) = parse_rules(rules);
    assert_eq!(problems, Vec::new(), "{rules}");
    let defaults = defaults();
    let input = Input { rules, watch_rules: "", defaults: &defaults, sample: None };
    let numbered: Vec<(usize, &Rule)> =
        parsed.iter().enumerate().map(|(index, rule)| (index + 1, rule)).collect();
    build(&input, &numbered)
}

/// Real rules where 10 and 11 conflict with 13. They are kept here, apart from the default rules,
/// so that those can change freely.
const RULES_WITH_CONFLICTS: &str = r#"stats.seeders <= 2 AND tags != P | addtags | P
stats.seeders > 2 AND tags = P | removetags | P
stats.leechers = 0 AND tags != I AND stats.is_idling = false | addtags | I
stats.leechers = 0 AND tags = I AND stats.is_idling = true | removetags | I
stats.leechers > 0 AND tags = I | removetags | I
stats.ratio: 1.4 - 2.4 AND config.upload_rate > 2 AND tags != SR AND tags != P | addtags | SR
stats.leechers > 10 AND stats.seeders > 100 AND stats.ratio < 6.5 AND tags = SR AND tags != P AND tags != I AND tags != F | addtags | F
stats.leechers < 10 AND tags = F AND tags = SR AND tags != P AND tags != I | removetags | F
tags = F AND stats.ratio: 6.5 - 11.5 | removetags | F
tags = P AND config.upload_rate > 0 | update | config.upload_rate = 0
tags = I AND config.upload_rate > 0 | update | config.upload_rate = 0
tags != SR AND tags != P AND tags != I AND config.upload_rate <= 1.1 | update | config.upload_rate = default_config.upload_rate
tags = F AND config.upload_rate != default_config.upload_rate | update | config.upload_rate = default_config.upload_rate
tags = SR AND tags != P AND tags != I AND tags != F AND config.upload_rate != 1.1 | update | config.upload_rate = 1.1
stats.stop_condition_met = true AND stats.is_idling = true AND stats.idling_reason = "stop_condition_met" AND tags != end | addtags | end
tags = end AND stats.state != "Stopped" | stop |
stats.state: Stopped AND tags = end | delete | instance,watchfile,archive
stats.state = "Stopped" AND stats.stop_condition_met = False AND tags != end | start |"#;

#[test]
fn the_default_rules_have_no_mistake() {
    let report = report_with(crate::DEFAULT_RULES, crate::watch_rules::DEFAULT_WATCH_RULES);
    assert!(report.complete);
    let mistakes: Vec<_> = report
        .findings
        .iter()
        .filter(|finding| finding.severity == Severity::Error)
        .map(|finding| (finding.code, &finding.rules))
        .collect();
    assert_eq!(mistakes, Vec::new());
}

#[test]
fn real_rules_are_studied_in_full() {
    let report = report_with(RULES_WITH_CONFLICTS, crate::watch_rules::DEFAULT_WATCH_RULES);
    assert!(report.complete);
    let found: Vec<_> = report.findings.iter().map(|f| (f.code, f.rules.clone())).collect();
    // A popular torrent (F) that loses its seeders (P) or leechers (I): rules 10 and 11 set its
    // rate to 0, rule 13 puts it back in the same cycle
    assert_eq!(
        found,
        [("conflict", vec![10, 13]), ("conflict", vec![11, 13]), ("deletion", vec![17])]
    );
    assert_eq!(report.findings[2].steps, [15, 16, 17]);

    // F prevents nothing from adding P: the way there, from a torrent without any tag
    let conflict = &report.findings[0];
    assert_eq!(conflict.values["by_hand"], json!(false));
    let tags: Vec<_> = conflict.path.iter().map(|moment| moment.tags.join(" ")).collect();
    assert_eq!(tags.last().map(String::as_str), Some("F P SR"));
    assert!(tags.iter().any(|tags| tags == "F SR"), "{tags:?}");
    // Either rule can give way, and both changes are checked
    let fixes: Vec<_> = conflict.fixes.iter().map(|fix| (fix.rule, fix.text.as_str())).collect();
    assert_eq!(fixes[0].0, 10);
    assert_eq!(fixes[1].0, 13);
    assert!(fixes[1].1.contains("!= default_config.upload_rate AND tags != P |"), "{fixes:?}");
}

#[test]
fn the_proposed_changes_end_the_conflicts() {
    let mut rules: Vec<String> = RULES_WITH_CONFLICTS.lines().map(str::to_string).collect();
    for _ in 0..2 {
        let found = report(&rules.join("\n"));
        let conflict = found.findings.iter().find(|f| f.code == "conflict").unwrap();
        let fix = conflict.fixes.iter().find(|fix| fix.rule == 13).unwrap();
        rules[12].clone_from(&fix.text);
    }
    assert_eq!(codes(&rules.join("\n")), [("deletion", vec![17])]);
}

#[test]
fn tags_changed_by_hand_are_studied_too() {
    // A and B never meet by themselves: B needs A to be absent, and A is put first for good
    let rules = "stats.seeders >= 0 AND tags != A AND tags != B | addtags | A\n\
                 stats.seeders < 0 | addtags | B\n\
                 tags = A AND config.upload_rate != 1 | update | config.upload_rate = 1\n\
                 tags = B AND config.upload_rate != 2 | update | config.upload_rate = 2";
    let report = report(rules);
    let conflict = report.findings.iter().find(|f| f.code == "conflict").unwrap();
    assert_eq!(conflict.rules, [3, 4]);
    assert_eq!((conflict.severity, &conflict.values["by_hand"]), (Severity::Info, &json!(true)));
    assert_eq!(conflict.path.len(), 0);
}

#[test]
fn rules_that_undo_each_other_are_found() {
    // The ratio is above both limits: the tag comes and goes
    let rules = "stats.ratio > 1 AND tags != A | addtags | A\n\
                 stats.ratio > 2 AND tags = A | removetags | A";
    let found = report(rules);
    assert_eq!(codes(rules), [("conflict", vec![1, 2])]);
    let conflict = &found.findings[0];
    assert_eq!(conflict.values["targets"], json!(["tag A"]));
    let ratio = conflict.example.iter().find(|(path, _)| path == "stats.ratio").unwrap();
    assert!(ratio.1.as_f64().unwrap() > 2.0);
    // Limits that do not overlap: no conflict
    assert_eq!(
        codes("stats.ratio > 2 AND tags != A | addtags | A\nstats.ratio <= 2 AND tags = A | removetags | A"),
        []
    );
}

#[test]
fn a_torrent_started_again_after_its_limit_is_found() {
    let rules = "stats.stop_condition_met = true | stop |\nstats.state = Stopped | start |";
    let found = report(rules);
    assert_eq!(found.findings[0].code, "conflict");
    assert_eq!(found.findings[0].severity, Severity::Error);
    assert_eq!(found.findings[0].rules, [1, 2]);
}

#[test]
fn a_random_range_is_tried_at_both_ends() {
    let rules = "stats.ratio: 1.8 - 2.4 AND tags != A | addtags | A\n\
                 stats.ratio < 2 AND tags = A | removetags | A";
    assert_eq!(codes(rules), [("conflict", vec![1, 2])]);
}

#[test]
fn rules_that_repeat_themselves_are_found() {
    assert_eq!(codes("stats.seeders < 2 | update | config.upload_rate = 0"), [("repeat", vec![1])]);
    assert_eq!(
        codes("stats.seeders < 2 AND config.upload_rate > 0 | update | config.upload_rate = 0"),
        []
    );
    assert_eq!(codes("stats.seeders < 2 | addtags | A"), [("repeat_tags", vec![1])]);
}

#[test]
fn rules_that_never_apply_are_found() {
    // The states start with a capital letter
    assert_eq!(codes("stats.state = running | stop |"), [("never_true", vec![1])]);
    assert_eq!(codes("stats.ratio > 3 AND stats.ratio < 2 | stop |"), [("never_true", vec![1])]);
    assert_eq!(codes("tags = A AND tags != A | stop |"), [("never_true", vec![1])]);
    assert_eq!(codes("stats.is_idling = \"true\" | stop |"), [("never_true", vec![1])]);
    assert_eq!(codes("stats.state = Stopped | stop |"), [("wrong_state", vec![1])]);
    // The first rule removes the tag before the second one can see it
    assert_eq!(
        codes("tags = A | removetags | A\ntags = A AND stats.ratio > 1 | addtags | B"),
        [("never_reached", vec![2])]
    );
}

#[test]
fn mistakes_in_the_text_are_found() {
    let one = |rules: &str| report(rules).findings[0].code;
    assert_eq!(one("stats.ratio >= x | stop |"), "syntax");
    assert_eq!(one("stats.ratio > 1"), "syntax");
    assert_eq!(one("stats.ratio > 1 | halt |"), "unknown_action");
    assert_eq!(one("stats.seedrs > 1 | stop |"), "unknown_field");
    assert_eq!(one("stats.ratio > 1 | addtags |"), "no_tags");
    assert_eq!(one("stats.ratio > 1 | delete | all"), "no_target");
    assert_eq!(one("stats.ratio > 1 | delete | watchfile"), "delete_without_instance");
    assert_eq!(one("stats.ratio > 1 | update | upload_rate = 1"), "bad_assignment");
    assert_eq!(one("stats.ratio > 1 | update | config.speed = 1"), "unknown_setting");
    assert_eq!(one("stats.ratio > 1 | update | config.port = 70000"), "bad_value");
    assert_eq!(one("stats.ratio > 1 | update | config.upload_rate = fast"), "bad_value");
    assert_eq!(
        one("stats.ratio > 1 | update | config.upload_rate = default_config.nope"),
        "missing_default"
    );
    assert_eq!(one("config.upload_rate > default_config.nope | stop |"), "missing_default");
    assert_eq!(one("stats.ratio >= 0 | delete | instance"), "always_true");
    let twice = "stats.ratio > 1 | stop |\nstats.ratio  >  1 | stop |";
    assert!(codes(twice).contains(&("duplicate", vec![1, 2])));
}

#[test]
fn the_engine_looks_for_the_fields_on_the_first_torrent() {
    let sample = json!({ "stats": { "ratio": 1.0, "state": "Running" }, "config": {} });
    let defaults = defaults();
    let input = Input {
        rules: "stats.seeders > 1 | stop |",
        watch_rules: "",
        defaults: &defaults,
        sample: Some(&sample),
    };
    assert_eq!(check(&input).findings[0].code, "unknown_field");
}

#[test]
fn a_rule_that_starts_a_torrent_stopped_by_the_watcher_is_found() {
    let watch = "log.message ~ \"unregistered\" | stop | Dead | strikes=1";
    let start = "stats.state = Stopped | start |";
    let found = report_with(start, watch);
    let undone = found.findings.iter().find(|f| f.code == "watcher_undone").unwrap();
    assert_eq!((undone.rules.as_slice(), &undone.values["watcher"]), ([1].as_slice(), &json!(1)));
    let guarded = "stats.state = Stopped AND tags != Dead | start |";
    assert!(report_with(guarded, watch).findings.iter().all(|f| f.code != "watcher_undone"));
}

// ---------------------------------------------------------------------------
// The model against the real engine
// ---------------------------------------------------------------------------

fn pick<'a>(dice: &mut Dice, items: &[&'a str]) -> &'a str {
    items[dice.below(items.len())]
}

fn random_condition(dice: &mut Dice, depth: usize) -> String {
    if depth > 0 && dice.below(3) > 0 {
        let joined = [random_condition(dice, depth - 1), random_condition(dice, depth - 1)]
            .join(pick(dice, &[" AND ", " AND ", " OR "]));
        return if dice.below(6) == 0 { format!("NOT ({joined})") } else { format!("({joined})") };
    }
    pick(
        dice,
        &[
            "tags = A",
            "tags != A",
            "tags = B",
            "tags != B",
            "tags = C",
            "tags != C",
            "stats.seeders <= 2",
            "stats.seeders > 5",
            "stats.leechers = 0",
            "stats.leechers > 3",
            "stats.ratio > 1",
            "stats.ratio: 1.5 - 2.5",
            "stats.ratio >= 2",
            "stats.ratio < 1.8",
            "stats.state = Running",
            "stats.state = \"Stopped\"",
            "stats.state != Paused",
            "stats.is_idling = true",
            "stats.is_idling = false",
            "stats.stop_condition_met = false",
            "stats.stop_condition_met = true",
            "stats.idling_reason = stop_condition_met",
            "stats.idling_reason = null",
            "config.upload_rate > 10",
            "config.upload_rate = 0",
            "config.upload_rate != default_config.upload_rate",
            "config.upload_rate <= 1.1",
            "config.port = default_config.port",
            "config.stop_at_ratio = null",
            "config.randomize_rates = true",
            "torrent.name ~ linux",
            "torrent.name ~ iso",
            "torrent.info_hash = 0102",
        ],
    )
    .to_string()
}

fn random_rules(dice: &mut Dice) -> String {
    let mut lines = Vec::new();
    for _ in 0..2 + dice.below(5) {
        let action = pick(
            dice,
            &[
                "addtags | A",
                "addtags | B, C",
                "removetags | A",
                "removetags | B",
                "stop |",
                "start |",
                "pause |",
                "resume |",
                "update | config.upload_rate = 0",
                "update | config.upload_rate = default_config.upload_rate",
                "update | config.upload_rate = 1.1",
                "update | config.port = 7000",
                "update | config.stop_at_ratio = null",
                "update | config.randomize_rates = false",
                "delete | instance",
                "delete | watchfile",
            ],
        );
        lines.push(format!("{} | {action}", random_condition(dice, 2)));
    }
    lines.join("\n")
}

/// The torrent of the model, as the app gives it.
fn to_instance(model: &Model, torrent: &Torrent) -> Value {
    let mut instance = json!({
        "id": "x",
        "tags": model.tags.iter().zip(&torrent.tags).filter(|(_, on)| **on)
            .map(|(tag, _)| tag.name.clone()).collect::<Vec<_>>(),
        "torrent": { "name": "t", "announce": "http://x", "info_hash": [9, 9] },
        "config": FakerConfig::default(),
        "stats": {
            "state": STATES[torrent.status.state], "is_idling": torrent.idling,
            "idling_reason": REASONS[torrent.status.reason], "seeders": 1, "leechers": 1,
            "stop_condition_met": torrent.status.met, "ratio": 0.5,
        },
    });
    for (var, &value) in model.vars.iter().zip(&torrent.vars) {
        if var.path.starts_with("torrent.info_hash") {
            if var.values[value] == json!(true) {
                instance["torrent"]["info_hash"] = json!([1, 2]);
            }
        } else {
            let (group, key) = var.path.split_once('.').unwrap();
            instance[group][key] = var.values[value].clone();
        }
    }
    instance
}

#[tokio::test]
async fn the_model_does_what_the_engine_does() {
    let mut dice = Dice(42);
    let dir = tempfile::tempdir().unwrap();
    let paths = DaemonPaths::in_data_dir(dir.path());
    std::fs::write(&paths.defaults, json!({ "default_config": defaults() }).to_string()).unwrap();
    let settings = BTreeMap::from([("TOR_KEEP_LAST".to_string(), json!(0))]);
    let config = Arc::new(ConfigManager::new(&paths, &settings));
    let (mut cycles, mut acting) = (0, 0);

    for set in 0..400 {
        let rules =
            if set == 0 { crate::DEFAULT_RULES.to_string() } else { random_rules(&mut dice) };
        std::fs::write(&paths.rules, &rules).unwrap();
        let model = model_of(&rules);
        for turn in 0..if set == 0 { 1500 } else { 25 } {
            let status = model.statuses[dice.below(model.statuses.len())];
            let before = Torrent {
                vars: model.vars.iter().map(|var| dice.below(var.values.len())).collect(),
                tags: model.tags.iter().map(|_| dice.below(2) == 1).collect(),
                status,
                idling: status.reason != 0,
            };
            let draw = turn % DRAWS.len();
            let backend = NoteTaker::new(vec![to_instance(&model, &before)]);
            let app: Arc<dyn crate::backend::Backend> = Arc::<NoteTaker>::clone(&backend);
            let engine =
                Engine::new(app, Arc::clone(&config), Arc::new(DaemonLog::new(Level::Off)));
            engine.load_configs();
            engine
                .set_random_source(Box::new(move |low, high| DRAWS[draw].mul_add(high - low, low)));
            engine.process_rules().await;

            let mut after = before.clone();
            let cycle = model.cycle(&mut after, draw);
            let context = format!("{rules}\n{:?}", to_instance(&model, &before));
            // The calls the engine must have made, one after the other
            let expected: Vec<String> = cycle
                .acted
                .iter()
                .filter_map(|&(rule, changed)| match model.rules[rule].action.as_str() {
                    "addtags" | "removetags" => {
                        // A tag that no rule reads is sent the first time, the model skips it
                        changed.then(|| "grid/tag".to_string())
                    }
                    "update" => Some("instances/x/config".to_string()),
                    "delete" => {
                        matches!(model.rules[rule].effect, Effect::Delete { instance: true })
                            .then(|| "instances/x?force=true".to_string())
                    }
                    "pause" => Some("grid/pause".to_string()),
                    "resume" => Some("grid/resume".to_string()),
                    action => Some(format!("faker/x/{action}")),
                })
                .collect();
            let known = |payload: &Option<Value>| {
                payload.as_ref().is_none_or(|body| {
                    let names = ["add_tags", "remove_tags"].iter().flat_map(|key| {
                        body.get(key).and_then(Value::as_array).cloned().unwrap_or_default()
                    });
                    let names: Vec<Value> = names.collect();
                    names.is_empty()
                        || names
                            .iter()
                            .any(|name| model.tags.iter().any(|tag| *name == json!(tag.name)))
                })
            };
            let made: Vec<String> = backend
                .calls()
                .into_iter()
                .filter(|(_, _, payload)| known(payload))
                .map(|(_, endpoint, _)| endpoint)
                .collect();
            assert_eq!(made, expected, "{context}");

            if !cycle.deleted {
                let seen = to_instance(&model, &after);
                let real = engine.instance_for_tests();
                let tags = |value: &Value| {
                    let mut tags: Vec<String> = value["tags"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|tag| tag.as_str().unwrap().to_string())
                        .filter(|tag| model.tags.iter().any(|known| known.name == *tag))
                        .collect();
                    tags.sort();
                    tags
                };
                assert_eq!(tags(&real), tags(&seen), "{context}");
                for var in model.vars.iter().filter(|var| var.set_by_rules) {
                    let (real, seen) = (get_path(&real, &var.path), get_path(&seen, &var.path));
                    let answers = |value: Option<&Value>| {
                        let mut list = Vec::new();
                        let (parsed, _) = parse_rules(&rules);
                        for rule in &parsed {
                            let mut terms = Vec::new();
                            terms_of(&rule.expr, &mut terms);
                            for term in terms.into_iter().filter(|term| path_of(term) == var.path) {
                                list.push(term_answer(
                                    term,
                                    &var.path,
                                    value.unwrap(),
                                    &defaults(),
                                    draw,
                                ));
                            }
                        }
                        list
                    };
                    assert_eq!(answers(real), answers(seen), "{} {context}", var.path);
                }
            }
            cycles += 1;
            acting += usize::from(!cycle.acted.is_empty());
        }
    }
    assert!(acting * 3 > cycles, "too few cycles with an action: {acting}/{cycles}");
}

/// Everything found by the study is found again by following each torrent one at a time, with
/// none of its shortcuts.
#[test]
fn the_study_finds_the_same_conflicts_as_brute_force() {
    let mut dice = Dice(7);
    let (mut studied, mut with_conflict) = (0, 0);
    while studied < 80 {
        let rules = random_rules(&mut dice);
        let model = model_of(&rules);
        let Some(space) = Space::new(&model).filter(|space| space.total() < 2_500) else {
            continue;
        };
        studied += 1;
        let study = study_all(&model, &space, space.first_owns(&model));

        let mut owned: HashSet<(Vec<usize>, Vec<bool>)> = HashSet::new();
        let own = |torrent: &Torrent| {
            let set = (0..model.vars.len()).filter(|&var| model.vars[var].set_by_rules);
            (set.map(|var| torrent.vars[var]).collect::<Vec<_>>(), torrent.tags.clone())
        };
        let everything: Vec<Torrent> = (0..space.total())
            .map(|node| space.torrent(&model, node))
            .filter(|torrent| model.is_possible(torrent))
            .collect();
        for torrent in &everything {
            if model.tags.iter().zip(&torrent.tags).all(|(tag, on)| !(tag.added && *on)) {
                owned.insert(own(torrent));
            }
        }
        loop {
            let known = owned.len();
            for torrent in &everything {
                if owned.contains(&own(torrent)) {
                    for draw in 0..DRAWS.len() {
                        let mut torrent = torrent.clone();
                        if !model.cycle(&mut torrent, draw).deleted {
                            owned.insert(own(&torrent));
                        }
                    }
                }
            }
            if owned.len() == known {
                break;
            }
        }
        let mut fights: BTreeSet<BTreeSet<usize>> = BTreeSet::new();
        let mut repeats = BTreeSet::new();
        for start in everything.iter().filter(|torrent| owned.contains(&own(torrent))) {
            for draw in 0..DRAWS.len() {
                let mut torrent = start.clone();
                let alive = (0..60).all(|_| !model.cycle(&mut torrent, draw).deleted);
                if !alive {
                    continue;
                }
                let (mut changing, mut acting) = (BTreeSet::new(), BTreeSet::new());
                for _ in 0..60 {
                    for (rule, changed) in model.cycle(&mut torrent, draw).acted {
                        acting.insert(rule);
                        if changed {
                            changing.insert(rule);
                        }
                    }
                }
                if changing.is_empty() {
                    repeats.extend(acting);
                } else {
                    fights.insert(changing);
                }
            }
        }
        with_conflict += usize::from(!fights.is_empty());
        assert_eq!(study.fights.into_keys().collect::<BTreeSet<_>>(), fights, "{rules}");
        assert_eq!(study.repeats.into_keys().collect::<BTreeSet<_>>(), repeats, "{rules}");
    }
    assert!(with_conflict > 10, "too few rules with a conflict: {with_conflict}");
}

#[test]
fn too_many_situations_are_sampled() {
    use std::fmt::Write as _;
    let mut rules = String::new();
    for index in 0..24 {
        let _ = writeln!(rules, "stats.ratio > {index} AND tags != T{index} | addtags | T{index}");
    }
    rules.push_str("stats.ratio > 30 AND tags = T3 | removetags | T3\n");
    let report = report(&rules);
    assert!(!report.complete);
    let found: Vec<_> = report.findings.iter().map(|f| (f.code, f.rules.clone())).collect();
    assert_eq!(found, [("conflict", vec![4, 25])]);
}
