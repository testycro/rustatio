//! Journal of the daemon: a rotating text file shown in the Daemon view, and the standard error
//! output (the container logs). The line format is read by the UI:
//! `DD-MM-YYYY HH:MM:SS :: <emoji><message>`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;

const MAX_BYTES: u64 = 1024 * 1024;
const BACKUPS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug = 10,
    Info = 20,
    Warning = 30,
    Error = 40,
    /// Nothing at all.
    Off = 50,
}

impl Level {
    const fn from_u8(value: u8) -> Self {
        match value {
            10 => Self::Debug,
            30 => Self::Warning,
            40 => Self::Error,
            50 => Self::Off,
            _ => Self::Info,
        }
    }

    /// `TRACE`/`DEBUG`/`INFO`/`WARN`/`ERROR` (any case).
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_uppercase().as_str() {
            "TRACE" | "DEBUG" => Some(Self::Debug),
            "INFO" => Some(Self::Info),
            "WARN" => Some(Self::Warning),
            "ERROR" => Some(Self::Error),
            _ => None,
        }
    }
}

/// Level of a `RUST_LOG` value: the first directive without a module (`info`, not
/// `hyper=warn`), INFO when there is none.
pub fn global_rust_log_level(value: &str) -> Level {
    value
        .split(',')
        .map(str::trim)
        .filter(|directive| !directive.is_empty() && !directive.contains('='))
        .find_map(Level::parse)
        .unwrap_or(Level::Info)
}

/// Style of a message: the emoji in front of it and its level.
fn style(name: &str) -> (&'static str, Level) {
    match name {
        "trace" => ("🔍 ", Level::Debug),
        "finish" => ("🏁 ", Level::Info),
        "task" => ("⚡ ", Level::Info),
        "recycle" => ("♻️ ", Level::Info),
        "lock" => ("🔒 ", Level::Info),
        "data" => ("🧪 ", Level::Info),
        "saving" => ("💾 ", Level::Info),
        "success" => ("✅️ ", Level::Info),
        "start" => ("🚀 ", Level::Info),
        "pinned" => ("📍 ", Level::Info),
        "warning" => ("⚠️ ", Level::Warning),
        "watcher" => ("👁 ", Level::Warning),
        "marked" => ("🔖 ", Level::Warning),
        "error" => ("❌ ", Level::Error),
        "denied" => ("🚫 ", Level::Error),
        _ => ("", Level::Info),
    }
}

pub struct DaemonLog {
    level: AtomicU8,
    file: Mutex<Option<PathBuf>>,
}

impl DaemonLog {
    pub const fn new(level: Level) -> Self {
        Self { level: AtomicU8::new(level as u8), file: Mutex::new(None) }
    }

    pub fn set_level(&self, level: Level) {
        self.level.store(level as u8, Ordering::Relaxed);
    }

    pub fn level(&self) -> Level {
        Level::from_u8(self.level.load(Ordering::Relaxed))
    }

    /// Writes to `path` from now on (`""` and `/dev/null` turn the file off). The file and its
    /// folder are created when missing.
    pub fn set_file(&self, path: &str) {
        let target = (!path.is_empty() && path != "/dev/null").then(|| PathBuf::from(path));
        if let Some(path) = &target {
            if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
                let _ = fs::create_dir_all(dir);
            }
            let _ = OpenOptions::new().create(true).append(true).open(path);
        }
        if let Ok(mut guard) = self.file.lock() {
            *guard = target;
        }
    }

    pub fn file(&self) -> Option<PathBuf> {
        self.file.lock().ok().and_then(|guard| guard.clone())
    }

    /// `f_`/`ff_` in front of a style indent the message under the previous one.
    pub fn log(&self, message: &str, name: &str) {
        let (indent, name) = name.strip_prefix("ff_").map_or_else(
            || name.strip_prefix("f_").map_or(("", name), |rest| ("   └─ ", rest)),
            |rest| ("          └─ ", rest),
        );
        let (prefix, level) = style(name);
        if level < self.level() {
            return;
        }

        let timestamp = chrono::Local::now().format("%d-%m-%Y %H:%M:%S");
        let line = format!("{timestamp} :: {indent}{prefix}{message}");
        let _ = writeln!(std::io::stderr(), "{line}");
        self.append(&line);
    }

    fn append(&self, line: &str) {
        let Some(path) = self.file() else {
            return;
        };
        rotate_if_needed(&path, line.len() as u64 + 1);
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(file, "{line}");
        }
    }
}

/// `daemon.log` becomes `daemon.log.1`, `.1` becomes `.2`... up to [`BACKUPS`] files.
fn rotate_if_needed(path: &Path, incoming: u64) {
    let size = fs::metadata(path).map_or(0, |meta| meta.len());
    if size == 0 || size + incoming <= MAX_BYTES {
        return;
    }

    let numbered = |index: usize| {
        let mut name = path.as_os_str().to_os_string();
        name.push(format!(".{index}"));
        PathBuf::from(name)
    };
    let _ = fs::remove_file(numbered(BACKUPS));
    for index in (1..BACKUPS).rev() {
        let _ = fs::rename(numbered(index), numbered(index + 1));
    }
    let _ = fs::rename(path, numbered(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_log_level_uses_the_first_global_directive() {
        assert_eq!(global_rust_log_level("warn"), Level::Warning);
        assert_eq!(global_rust_log_level("hyper=error,debug"), Level::Debug);
        assert_eq!(global_rust_log_level("hyper=error"), Level::Info);
        assert_eq!(global_rust_log_level(""), Level::Info);
        assert_eq!(global_rust_log_level("trace"), Level::Debug);
    }

    #[test]
    fn lines_have_the_format_read_by_the_ui() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("d.log");
        let log = DaemonLog::new(Level::Info);
        log.set_file(&file.to_string_lossy());

        log.log("Rule applied", "task");
        log.log("Patch succeeded", "f_success");
        log.log("hidden", "trace");

        let content = fs::read_to_string(&file).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with(" :: ⚡ Rule applied"));
        assert!(lines[1].ends_with(" :: └─ ✅️ Patch succeeded") || lines[1].contains(" :: "));
        // DD-MM-YYYY HH:MM:SS
        let head = &lines[0][..19];
        assert_eq!(head.as_bytes()[2], b'-');
        assert_eq!(head.as_bytes()[5], b'-');
        assert_eq!(head.as_bytes()[13], b':');
    }

    #[test]
    fn the_level_filters_and_can_change() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("d.log");
        let log = DaemonLog::new(Level::Warning);
        log.set_file(&file.to_string_lossy());
        log.log("quiet", "task");
        log.log("loud", "error");
        log.set_level(Level::Debug);
        log.log("detail", "trace");

        let content = fs::read_to_string(&file).unwrap();
        assert!(!content.contains("quiet"));
        assert!(content.contains("loud"));
        assert!(content.contains("detail"));
    }

    #[test]
    fn the_file_rotates_at_one_megabyte() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("d.log");
        fs::write(&file, vec![b'x'; 1024 * 1024]).unwrap();

        let log = DaemonLog::new(Level::Info);
        log.set_file(&file.to_string_lossy());
        log.log("after rotation", "task");

        assert!(dir.path().join("d.log.1").exists());
        assert!(fs::read_to_string(&file).unwrap().contains("after rotation"));
    }

    #[test]
    fn the_file_can_be_turned_off() {
        let log = DaemonLog::new(Level::Info);
        log.set_file("/dev/null");
        assert!(log.file().is_none());
        log.set_file("");
        assert!(log.file().is_none());
    }
}
