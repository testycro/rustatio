//! What the rules would do right now, without doing it: the real engine runs one cycle on a copy
//! of the torrents, against an app that only takes notes.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::backend::{Backend, LogLines, Method};
use crate::config::ConfigManager;
use crate::engine::Engine;
use crate::logger::{DaemonLog, Level};
use crate::rules::get_path;

/// Names shown for each kind of action.
const MAX_NAMES: usize = 50;

type Call = (Method, String, Option<Value>);

/// The torrents are given once, every change is accepted and written down.
pub struct NoteTaker {
    instances: Mutex<Option<Vec<Value>>>,
    calls: Mutex<Vec<Call>>,
}

impl NoteTaker {
    pub fn new(instances: Vec<Value>) -> Arc<Self> {
        Arc::new(Self { instances: Mutex::new(Some(instances)), calls: Mutex::new(Vec::new()) })
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().map_or_default(|calls| calls.clone())
    }
}

#[async_trait]
impl Backend for NoteTaker {
    async fn health(&self) -> bool {
        true
    }

    async fn request(
        &self,
        method: Method,
        endpoint: &str,
        payload: Option<Value>,
    ) -> Option<Value> {
        if method == Method::Get {
            // Asked again (a slow cycle), the engine keeps its own copy, with its changes.
            // No watch folder file either: nothing on the disk is ever touched
            let instances = (endpoint == "instances")
                .then(|| self.instances.lock().ok().and_then(|mut list| list.take()))
                .flatten()?;
            return Some(json!({ "success": true, "data": instances }));
        }
        if let Ok(mut calls) = self.calls.lock() {
            calls.push((method, endpoint.to_string(), payload));
        }
        Some(json!({ "success": true, "data": {} }))
    }

    async fn logs(&self) -> Result<LogLines, String> {
        Err("preview".to_string())
    }
}

/// `faker/<id>/start` → `<id>`.
fn id_in<'e>(endpoint: &'e str, before: &str, after: &str) -> Option<&'e str> {
    endpoint.strip_prefix(before)?.strip_suffix(after)
}

/// `{ "torrents": 3, "delete": { "count": 1, "names": [..] }, "stop": .. }`.
pub async fn preview(instances: Vec<Value>, config: &ConfigManager) -> Value {
    let text = |value: &Value| value.as_str().map_or_else(|| value.to_string(), str::to_string);
    let names: BTreeMap<String, String> = instances
        .iter()
        .map(|instance| {
            let id = instance.get("id").map_or_default(text);
            let name = get_path(instance, "torrent.name").and_then(Value::as_str);
            (id.clone(), name.map_or(id, str::to_string))
        })
        .collect();
    let torrents = instances.len();

    let notes = NoteTaker::new(instances);
    let backend: Arc<dyn Backend> = Arc::<NoteTaker>::clone(&notes);
    let config = Arc::new(config.without_dry_run());
    let engine = Engine::new(backend, config, Arc::new(DaemonLog::new(Level::Off)));
    engine.load_configs();
    engine.process_rules().await;

    let mut actions: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (method, endpoint, payload) in notes.calls() {
        let listed = || {
            payload
                .as_ref()
                .and_then(|body| body.get("ids")?.as_array()?.first().map(text))
                .unwrap_or_default()
        };
        let (action, id) = match (method, endpoint.as_str()) {
            (Method::Delete, path) => {
                let path = path.split('?').next().unwrap_or_default();
                ("delete", id_in(path, "instances/", "").unwrap_or_default().to_string())
            }
            (Method::Patch, path) => {
                ("update", id_in(path, "instances/", "/config").unwrap_or_default().to_string())
            }
            (_, "grid/tag") => ("tags", listed()),
            (_, "grid/pause") => ("pause", listed()),
            (_, "grid/resume") => ("resume", listed()),
            (_, path) if path.ends_with("/stop") => {
                ("stop", id_in(path, "faker/", "/stop").unwrap_or_default().to_string())
            }
            (_, path) => ("start", id_in(path, "faker/", "/start").unwrap_or_default().to_string()),
        };
        let list = actions.entry(action).or_default();
        let name = names.get(&id).cloned().unwrap_or(id);
        if !list.contains(&name) {
            list.push(name);
        }
    }

    let mut result = json!({ "torrents": torrents });
    for (action, mut list) in actions {
        let count = list.len();
        list.truncate(MAX_NAMES);
        result[action] = json!({ "count": count, "names": list });
    }
    result
}
