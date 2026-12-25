//! The daemon as the apps run it: start/stop, and the admin API used by the Daemon view.
//!
//! [`DaemonService::handle`] is independent of the transport: the server mounts it behind
//! `/api/daemon-admin/api/*`, and the desktop app calls it directly from a Tauri command.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use crate::backend::{Backend, Method};
use crate::config::ConfigManager;
use crate::engine::Engine;
use crate::logger::{DaemonLog, Level};
use crate::rule_check;

const STOPPED_ERROR: &str = "Le daemon principal est arrêté";

#[derive(Default)]
struct Running {
    engine: Option<Arc<Engine>>,
    task: Option<JoinHandle<()>>,
}

impl Running {
    fn is_running(&self) -> bool {
        self.task.as_ref().is_some_and(|task| !task.is_finished())
    }
}

pub struct DaemonService {
    backend: Arc<dyn Backend>,
    config: Arc<ConfigManager>,
    log: Arc<DaemonLog>,
    running: Mutex<Running>,
}

/// HTTP status and JSON body of an admin call.
pub type Reply = (u16, Value);

fn ok() -> Reply {
    (200, json!({ "success": true }))
}

fn failure(status: u16, error: &str) -> Reply {
    (status, json!({ "success": false, "error": error }))
}

impl DaemonService {
    pub fn new(
        backend: Arc<dyn Backend>,
        config: Arc<ConfigManager>,
        log: Arc<DaemonLog>,
    ) -> Arc<Self> {
        let service =
            Arc::new(Self { backend, config, log, running: Mutex::new(Running::default()) });
        service.apply_logging();
        service
    }

    pub const fn config(&self) -> &Arc<ConfigManager> {
        &self.config
    }

    /// Log level and file from the current settings.
    fn apply_logging(&self) {
        let settings = self.config.settings();
        self.log.set_level(Level::parse(&settings.rust_daemon_log).unwrap_or(Level::Info));
        self.log.set_file(&settings.logfile);
    }

    pub async fn is_running(&self) -> bool {
        self.running.lock().await.is_running()
    }

    pub async fn start(&self) {
        let mut running = self.running.lock().await;
        if running.is_running() {
            return;
        }
        self.apply_logging();
        let engine =
            Engine::new(Arc::clone(&self.backend), Arc::clone(&self.config), Arc::clone(&self.log));
        running.task = Some(tokio::spawn(Arc::clone(&engine).run()));
        running.engine = Some(engine);
    }

    async fn stop_locked(running: &mut Running) {
        if let Some(engine) = &running.engine {
            engine.stop();
        }
        if let Some(task) = running.task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
        }
    }

    pub async fn stop(&self) {
        Self::stop_locked(&mut *self.running.lock().await).await;
    }

    pub async fn restart(&self) {
        {
            let mut running = self.running.lock().await;
            Self::stop_locked(&mut running).await;
        }
        self.start().await;
    }

    async fn engine(&self) -> Option<Arc<Engine>> {
        self.running.lock().await.engine.clone()
    }

    /// One call of the admin API. `path` is relative to the API root (`/status`...).
    pub async fn handle(
        &self,
        method: &str,
        path: &str,
        query: &str,
        body: Option<Value>,
    ) -> Reply {
        let path = path.trim_matches('/');
        let method = method.to_ascii_uppercase();
        let get = method == "GET";
        let post = method == "POST";

        match path {
            "status" if get => {
                if self.is_running().await {
                    (200, json!({ "running": true, "pid": std::process::id() }))
                } else {
                    (200, json!({ "running": false }))
                }
            }
            "rules" if get => self.read_rules(),
            "rules" if post => self.write_rules(body).await,
            "rules/check" if get => self.check_rules().await,
            "logs" if get => self.read_logs(query),
            "logs/clear" if post => self.clear_logs(),
            "logs/archive" if post => self.archive_logs(),
            "watcher/status" if get => self.watcher_status().await,
            "watcher/state" if get => self.watcher_state().await,
            "watcher/clear_resume" if post => self.clear_resume(body).await,
            "watcher/rules" if get => {
                Self::read_watch_rules(&self.config.settings().watcher_rules_file)
            }
            "watcher/rules" if post => self.write_watch_rules(body).await,
            "env" if get => (200, self.config.to_json()),
            "env" if post => self.update_env(body),
            "env/reset" if post => {
                self.config.reset();
                self.apply_logging();
                (
                    200,
                    json!({ "status": "success", "message": "Configuration réinitialisée aux valeurs d'origine" }),
                )
            }
            _ => match (path.strip_prefix("daemon/"), path.strip_prefix("watcher/")) {
                (Some(action), _) if post => self.daemon_action(action).await,
                (_, Some(action)) if post => self.watcher_action(action).await,
                _ => (404, json!({ "error": "Not found" })),
            },
        }
    }

    async fn daemon_action(&self, action: &str) -> Reply {
        match action {
            "start" => self.start().await,
            "stop" => self.stop().await,
            "restart" => self.restart().await,
            _ => return failure(200, "Action invalide ou état incorrect"),
        }
        ok()
    }

    async fn watcher_action(&self, action: &str) -> Reply {
        let engine = {
            let running = self.running.lock().await;
            if !running.is_running() {
                return failure(200, STOPPED_ERROR);
            }
            running.engine.clone()
        };
        let Some(engine) = engine else {
            return failure(200, STOPPED_ERROR);
        };
        match action {
            "start" => engine.start_watcher(),
            "stop" => engine.stop_watcher().await,
            "restart" => {
                engine.stop_watcher().await;
                tokio::time::sleep(Duration::from_secs(3)).await;
                engine.start_watcher();
            }
            _ => return (404, json!({ "error": "Not found" })),
        }
        ok()
    }

    async fn watcher_status(&self) -> Reply {
        let Some(engine) = self.engine().await else {
            return (200, json!({ "running": false, "status": "stopped" }));
        };
        if engine.is_watcher_running() {
            (200, json!({ "running": true, "status": "ok", "pid": std::process::id() }))
        } else if let Some(error) = engine.watcher_error() {
            (200, json!({ "running": false, "status": "crashed", "error": error }))
        } else {
            (200, json!({ "running": false, "status": "stopped" }))
        }
    }

    async fn watcher_state(&self) -> Reply {
        self.engine().await.map_or_else(
            || (200, json!({ "state": {} })),
            |engine| (200, engine.watcher_snapshot()),
        )
    }

    async fn clear_resume(&self, body: Option<Value>) -> Reply {
        let tag = body
            .as_ref()
            .and_then(|b| b.get("tag"))
            .and_then(Value::as_str)
            .filter(|tag| !tag.is_empty())
            .map(str::to_string);
        let Some(engine) = self.engine().await else {
            return failure(409, STOPPED_ERROR);
        };
        match tag {
            Some(tag) => (200, json!({ "success": engine.clear_strike_and_resume(&tag).await })),
            None => failure(400, "Tag manquant"),
        }
    }

    fn read_rules(&self) -> Reply {
        let path = self.config.settings().rules_file;
        let content = std::fs::read_to_string(path).unwrap_or_default();
        (200, json!({ "content": content }))
    }

    /// Conflicts and inconsistencies of the saved rules (see [`crate::rule_check`]), and what
    /// they would do to the torrents now. Nothing is changed.
    async fn check_rules(&self) -> Reply {
        let settings = self.config.settings();
        let read = |path: &std::path::Path| std::fs::read_to_string(path).unwrap_or_default();
        let rules = read(&settings.rules_file);
        let watch_rules = std::fs::read_to_string(&settings.watcher_rules_file)
            .unwrap_or_else(|_| crate::watch_rules::DEFAULT_WATCH_RULES.to_string());
        let defaults = crate::engine::defaults_in(&read(&settings.defaults_file));
        let instances = self
            .backend
            .request(Method::Get, "instances", None)
            .await
            .and_then(|answer| answer.get("data").and_then(Value::as_array).cloned())
            .unwrap_or_default();

        // The daemon reads its files when it starts: what it applies may be older
        let (mut stale, mut drawn) = (Vec::new(), Vec::new());
        let running = self.is_running().await;
        if let Some(engine) = self.engine().await.filter(|_| running) {
            stale = engine.outdated_defaults(&rules, &defaults);
            drawn = engine.random_thresholds();
        }

        let thresholds = rule_check::thresholds(&rules, &drawn);
        let sample = crate::engine::fields_of(&instances);
        let study = tokio::task::spawn_blocking(move || {
            rule_check::check(&rule_check::Input {
                rules: &rules,
                watch_rules: &watch_rules,
                defaults: &defaults,
                sample: sample.as_ref(),
            })
        });
        let Ok(report) = study.await else {
            return failure(500, "The check of the rules failed");
        };
        let preview = crate::preview::preview(instances, &self.config, &drawn).await;
        (
            200,
            json!({
                "report": report,
                "preview": preview,
                "thresholds": thresholds,
                "running": running,
                "dry_run": settings.dry_run,
                "stale_defaults": stale,
            }),
        )
    }

    async fn write_rules(&self, body: Option<Value>) -> Reply {
        let content =
            body.as_ref().and_then(Value::as_object).and_then(|map| match map.get("content") {
                None => Some(""),
                Some(Value::String(text)) => Some(text.as_str()),
                Some(_) => None,
            });
        let Some(content) = content else {
            return failure(400, "JSON invalide");
        };

        let path = self.config.settings().rules_file;
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, content) {
            return failure(500, &e.to_string());
        }
        if let Some(engine) = self.engine().await {
            engine.load_configs();
        }
        ok()
    }

    /// The watcher rules file (the default rules when there is none yet) and its problems.
    fn read_watch_rules(path: &std::path::Path) -> Reply {
        let content = std::fs::read_to_string(path)
            .unwrap_or_else(|_| crate::watch_rules::DEFAULT_WATCH_RULES.to_string());
        let problems = watch_rule_problems(&content);
        (200, json!({ "content": content, "problems": problems }))
    }

    async fn write_watch_rules(&self, body: Option<Value>) -> Reply {
        let content = body.as_ref().and_then(|b| b.get("content")).and_then(Value::as_str);
        let Some(content) = content else {
            return failure(400, "JSON invalide");
        };
        let path = self.config.settings().watcher_rules_file;
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, content) {
            return failure(500, &e.to_string());
        }
        if let Some(engine) = self.engine().await {
            engine.load_watch_rules();
        }
        (200, json!({ "success": true, "problems": watch_rule_problems(content) }))
    }

    fn read_logs(&self, query: &str) -> Reply {
        let limit = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("lines="))
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(100)
            .clamp(1, 10_000);
        let limit = usize::try_from(limit).unwrap_or(100);

        let content =
            self.log.file().and_then(|path| std::fs::read_to_string(path).ok()).map_or_else(
                || "Fichier log introuvable.".to_string(),
                |text| {
                    let lines: Vec<&str> = text.split_inclusive('\n').collect();
                    lines[lines.len().saturating_sub(limit)..].concat()
                },
            );
        (200, json!({ "content": content }))
    }

    fn clear_logs(&self) -> Reply {
        if let Some(path) = self.log.file().filter(|path| path.exists()) {
            let _ = std::fs::write(path, "");
        }
        ok()
    }

    fn archive_logs(&self) -> Reply {
        let Some(path) = self.log.file().filter(|path| path.exists()) else {
            return failure(404, "Fichier de log introuvable");
        };
        let timestamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
        let stem = path.file_stem().map_or_default(|s| s.to_string_lossy().into_owned());
        let extension = path.extension().map_or_default(|e| format!(".{}", e.to_string_lossy()));
        let name = format!("{stem}_{timestamp}{extension}");
        let destination = path.with_file_name(&name);

        let result = std::fs::copy(&path, destination)
            .and_then(|_| std::fs::write(&path, format!("--- Logs archivés le {timestamp} ---\n")));
        match result {
            Ok(()) => (200, json!({ "success": true, "filename": name })),
            Err(e) => failure(500, &e.to_string()),
        }
    }

    fn update_env(&self, body: Option<Value>) -> Reply {
        let Some(Value::Object(data)) = body else {
            return (400, json!({ "status": "error", "message": "JSON invalide" }));
        };
        let data: Map<String, Value> = data;
        match self.config.update(&data) {
            Ok(()) => {
                self.apply_logging();
                (
                    200,
                    json!({ "status": "success", "message": "Variables mises à jour temporairement" }),
                )
            }
            Err(message) => (403, json!({ "status": "forbidden", "message": message })),
        }
    }
}

/// The lines of a watcher rules file that will be skipped, with the reason.
fn watch_rule_problems(content: &str) -> Vec<Value> {
    crate::watch_rules::parse_watch_rules(content)
        .1
        .into_iter()
        .map(|problem| match problem {
            crate::rules::RuleProblem::Syntax { line, error } => {
                json!({ "line": line, "error": error })
            }
            crate::rules::RuleProblem::Invalid(line) => json!({ "line": line, "error": "invalid" }),
        })
        .collect()
}
