//! Admin daemon of Rustatio.
//!
//! Evaluates the rules of the user on every instance (start, stop, tags, rates...) and watches
//! the logs of Rustatio to pause the torrents a tracker keeps refusing. It runs as a task
//! inside the server and the desktop app and talks to them through their REST API.

pub mod backend;
pub mod config;
pub mod engine;
pub mod logger;
pub mod preview;
pub mod rule_check;
pub mod rules;
pub mod service;
pub mod watch_rules;
pub mod watcher;

use std::path::Path;

/// Rules a new installation starts with.
pub const DEFAULT_RULES: &str = include_str!("default_rules.txt");

/// Writes [`DEFAULT_RULES`] to `path` when there is no rules file yet.
pub fn ensure_default_rules(path: &Path) -> std::io::Result<bool> {
    ensure_file(path, DEFAULT_RULES)
}

/// Writes the default watcher rules to `path` when there is no watcher rules file yet.
pub fn ensure_default_watch_rules(path: &Path) -> std::io::Result<bool> {
    ensure_file(path, watch_rules::DEFAULT_WATCH_RULES)
}

fn ensure_file(path: &Path, content: &str) -> std::io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, content)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_rules_are_written_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("rules.txt");
        assert!(ensure_default_rules(&path).unwrap());
        std::fs::write(&path, "mine").unwrap();
        assert!(!ensure_default_rules(&path).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine");
    }
}
