use crate::archive::{archive_torrent_file, is_inside, validate_archive_dir};
use crate::paths::relative_watch_path;
use crate::scan::{is_torrent_file, scan_torrent_paths};
use crate::types::{EngineConfig, WatchStatus, WatchedFile, WatchedFileStatus};
use async_trait::async_trait;
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rustatio_core::{TorrentInfo, TorrentSummary};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};
use tokio::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceSource {
    Manual,
    WatchFolder,
}

#[derive(Clone)]
pub struct InstanceState {
    pub id: String,
    pub info_hash: [u8; 20],
    pub source: InstanceSource,
    pub state: String,
    pub name: String,
}

pub struct NewInstance {
    pub id: String,
    pub info: rustatio_core::TorrentInfo,
    pub config: rustatio_core::FakerConfig,
    pub auto_start: bool,
}

#[async_trait]
pub trait WatchEngine: Send + Sync {
    async fn list_instances(&self) -> Vec<InstanceState>;
    async fn create_instance(&self, instance: NewInstance) -> Result<(), String>;
    async fn start_instance(&self, id: &str) -> Result<(), String>;
    async fn delete_instance_by_info_hash(&self, info_hash: &[u8; 20]) -> Result<(), String>;
    async fn find_instance_by_info_hash(&self, info_hash: &[u8; 20]) -> Option<String>;
    async fn update_instance_source_by_info_hash(
        &self,
        info_hash: &[u8; 20],
        source: InstanceSource,
    ) -> Result<(), String>;
    /// The private flag read in the file of an instance, unknown for those saved by older versions
    async fn learn_private(&self, _info_hash: &[u8; 20], _private: Option<bool>) {}
    async fn default_config(&self) -> Option<rustatio_core::FakerConfig>;
    fn next_instance_id(&self) -> String;
}

pub struct WatchService<E: WatchEngine> {
    config: EngineConfig,
    engine: Arc<E>,
    loaded_hashes: Arc<RwLock<HashSet<[u8; 20]>>>,
    path_to_hash: Arc<RwLock<HashMap<PathBuf, [u8; 20]>>>,
    max_depth: Arc<AtomicU32>,
    auto_start: Arc<AtomicBool>,
    shutdown_tx: Option<mpsc::Sender<()>>,
}

fn resolve_watch_file(watch_dir: &Path, filename: &str) -> Result<(PathBuf, PathBuf), String> {
    let path = watch_dir.join(filename);

    let canonical_watch =
        watch_dir.canonicalize().map_err(|e| format!("Failed to canonicalize watch dir: {e}"))?;
    let canonical_file = path.canonicalize().map_err(|e| format!("File not found: {e}"))?;

    if !canonical_file.starts_with(&canonical_watch) {
        return Err("Invalid file path".to_string());
    }
    // The delete/reload routes only deal with torrents: any other file of the folder (or the
    // folder itself) is left alone
    if !is_torrent_file(&canonical_file) {
        return Err("Not a .torrent file".to_string());
    }

    let relative = relative_watch_path(&canonical_watch, &canonical_file)?;
    Ok((canonical_file, relative))
}

struct HashDetachCtx<'a, E: WatchEngine> {
    engine: &'a Arc<E>,
    loaded_hashes: &'a Arc<RwLock<HashSet<[u8; 20]>>>,
    path_to_hash: &'a Arc<RwLock<HashMap<PathBuf, [u8; 20]>>>,
}

impl<E: WatchEngine> HashDetachCtx<'_, E> {
    async fn detach(
        &self,
        relative: Option<&PathBuf>,
        info_hash: &[u8; 20],
        set_manual_source: bool,
    ) {
        if let Some(path) = relative {
            self.path_to_hash.write().await.remove(path);
        }
        self.loaded_hashes.write().await.remove(info_hash);

        if set_manual_source {
            if let Err(e) = self
                .engine
                .update_instance_source_by_info_hash(info_hash, InstanceSource::Manual)
                .await
            {
                tracing::warn!("Failed to update instance source: {}", e);
            }
        }

        if let Err(e) = self.engine.delete_instance_by_info_hash(info_hash).await {
            tracing::warn!("Failed to delete instance by info hash: {}", e);
        }
    }
}

impl<E: WatchEngine + 'static> WatchService<E> {
    pub fn new(config: EngineConfig, engine: Arc<E>) -> Self {
        let auto_start = config.auto_start;
        let max_depth = config.max_depth;
        Self {
            config,
            engine,
            loaded_hashes: Arc::new(RwLock::new(HashSet::new())),
            path_to_hash: Arc::new(RwLock::new(HashMap::new())),
            max_depth: Arc::new(AtomicU32::new(max_depth)),
            auto_start: Arc::new(AtomicBool::new(auto_start)),
            shutdown_tx: None,
        }
    }

    pub fn config(&self) -> EngineConfig {
        self.config.clone()
    }

    pub fn set_max_depth(&mut self, depth: u32) {
        self.config.max_depth = depth;
        self.max_depth.store(depth, Ordering::Relaxed);
    }

    pub fn set_auto_start(&mut self, enabled: bool) {
        self.config.auto_start = enabled;
        self.auto_start.store(enabled, Ordering::Relaxed);
    }

    /// Registers the instances already loaded, so that their files are not loaded twice.
    ///
    /// Their state is the one the app saved before stopping (running, paused, stopped...) and
    /// the app restores it: it is left as it is here, the auto-start only applies to new
    /// files. This used to start every watch folder instance that was not running, including
    /// the ones paused or stopped on purpose.
    pub async fn init_from_state(&self) {
        let instances = self.engine.list_instances().await;
        self.loaded_hashes
            .write()
            .await
            .extend(instances.iter().map(|instance| instance.info_hash));
    }

    pub async fn start(&mut self) -> Result<(), String> {
        if !self.config.enabled {
            tracing::info!("Watch folder service is disabled");
            return Ok(());
        }

        if !self.config.watch_dir.exists() {
            if let Err(e) = std::fs::create_dir_all(&self.config.watch_dir) {
                return Err(format!("Failed to create watch directory: {e}"));
            }
            tracing::info!("Created watch directory: {:?}", self.config.watch_dir);
        }

        self.init_from_state().await;
        self.scan_directory().await;

        let (shutdown_tx, shutdown_rx) = mpsc::channel(1);
        self.shutdown_tx = Some(shutdown_tx);

        let runner = WatchRunner {
            watch_dir: self.config.watch_dir.clone(),
            auto_start: Arc::clone(&self.auto_start),
            max_depth: Arc::clone(&self.max_depth),
            engine: Arc::clone(&self.engine),
            loaded_hashes: Arc::clone(&self.loaded_hashes),
            path_to_hash: Arc::clone(&self.path_to_hash),
            shutdown_rx,
        };

        tokio::spawn(async move {
            if let Err(e) = runner.run().await {
                tracing::error!("Watch service error: {}", e);
            }
        });

        tracing::info!(
            "Watch folder service started: {:?} (auto_start={})",
            self.config.watch_dir,
            self.config.auto_start
        );

        Ok(())
    }

    pub async fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(()).await;
            tracing::info!("Watch folder service stopped");
        }
    }

    async fn scan_directory(&self) {
        let entries = match scan_torrent_paths(&self.config.watch_dir, self.config.max_depth) {
            Ok(entries) => entries,
            Err(e) => {
                tracing::warn!("Failed to scan watch directory: {}", e);
                return;
            }
        };

        let context = WatchContext {
            auto_start: &self.auto_start,
            engine: &self.engine,
            loaded_hashes: &self.loaded_hashes,
            path_to_hash: &self.path_to_hash,
            watch_dir: &self.config.watch_dir,
        };

        for path in entries {
            if let Err(e) = process_torrent_file(&path, &context).await {
                tracing::warn!("Failed to process {:?}: {}", path, e);
            }
        }
    }

    pub async fn get_status(&self) -> WatchStatus {
        let loaded_count = self.loaded_hashes.read().await.len();
        let file_count = scan_torrent_paths(&self.config.watch_dir, self.config.max_depth)
            .map_or(0, |entries| entries.len());

        WatchStatus {
            enabled: self.config.enabled,
            watch_dir: self.config.watch_dir.to_string_lossy().to_string(),
            auto_start: self.auto_start.load(Ordering::Relaxed),
            file_count,
            loaded_count,
        }
    }

    pub async fn list_files(&self) -> Vec<WatchedFile> {
        let mut files = Vec::new();
        let loaded_hashes = self.loaded_hashes.read().await;

        let Ok(entries) = scan_torrent_paths(&self.config.watch_dir, self.config.max_depth) else {
            return files;
        };

        for path in entries {
            let Ok(relative) = relative_watch_path(&self.config.watch_dir, &path) else {
                continue;
            };

            let filename = relative.to_string_lossy().to_string();
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());

            let (status, info_hash, name) =
                std::fs::read(&path).map_or((WatchedFileStatus::Invalid, None, None), |data| {
                    match TorrentSummary::from_bytes(&data) {
                        Ok(torrent) => {
                            let hash = torrent.info_hash;
                            let hash_hex = hex::encode(hash);

                            let status = if loaded_hashes.contains(&hash) {
                                WatchedFileStatus::Loaded
                            } else {
                                WatchedFileStatus::Pending
                            };

                            (status, Some(hash_hex), Some(torrent.name))
                        }
                        Err(_) => (WatchedFileStatus::Invalid, None, None),
                    }
                });

            files.push(WatchedFile {
                filename,
                path: path.to_string_lossy().to_string(),
                status,
                info_hash,
                name,
                size,
            });
        }

        files.sort_by(|a, b| a.filename.cmp(&b.filename));
        files
    }

    pub async fn reload_file(&self, filename: &str) -> Result<(), String> {
        let (canonical_file, relative) = resolve_watch_file(&self.config.watch_dir, filename)?;
        let detach = HashDetachCtx {
            engine: &self.engine,
            loaded_hashes: &self.loaded_hashes,
            path_to_hash: &self.path_to_hash,
        };

        let info_hash = {
            let path_to_hash = self.path_to_hash.read().await;
            path_to_hash.get(&relative).copied()
        };

        if let Some(hash) = info_hash {
            detach.detach(Some(&relative), &hash, false).await;
        }

        let context = WatchContext {
            auto_start: &self.auto_start,
            engine: &self.engine,
            loaded_hashes: &self.loaded_hashes,
            path_to_hash: &self.path_to_hash,
            watch_dir: &self.config.watch_dir,
        };

        process_torrent_file(&canonical_file, &context).await?;

        tracing::info!("Reloaded torrent file: {}", filename);
        Ok(())
    }

    pub async fn reload_all(&self) -> Result<u32, String> {
        if !self.config.watch_dir.exists() {
            return Err("Watch directory does not exist".to_string());
        }

        let entries = scan_torrent_paths(&self.config.watch_dir, self.config.max_depth)
            .map_err(|e| format!("Failed to read watch directory: {e}"))?;

        let context = WatchContext {
            auto_start: &self.auto_start,
            engine: &self.engine,
            loaded_hashes: &self.loaded_hashes,
            path_to_hash: &self.path_to_hash,
            watch_dir: &self.config.watch_dir,
        };
        let detach = HashDetachCtx {
            engine: &self.engine,
            loaded_hashes: &self.loaded_hashes,
            path_to_hash: &self.path_to_hash,
        };

        let mut count = 0;
        for path in entries {
            let Ok(data) = std::fs::read(&path) else {
                continue;
            };

            let Ok(torrent) = TorrentSummary::from_bytes(&data) else {
                continue;
            };

            let info_hash = torrent.info_hash;
            let already_loaded = self.loaded_hashes.read().await.contains(&info_hash);

            if already_loaded {
                let relative = relative_watch_path(&self.config.watch_dir, &path).ok();
                detach.detach(relative.as_ref(), &info_hash, false).await;
            }

            if let Err(e) = process_torrent_file(&path, &context).await {
                tracing::warn!("Failed to process {:?}: {}", path, e);
            } else {
                count += 1;
            }
        }

        if count > 0 {
            tracing::info!("Reloaded {} torrent(s) from watch folder", count);
        }

        Ok(count)
    }

    pub async fn delete_file(&self, filename: &str) -> Result<(), String> {
        let (canonical_file, relative) = resolve_watch_file(&self.config.watch_dir, filename)?;
        let detach = HashDetachCtx {
            engine: &self.engine,
            loaded_hashes: &self.loaded_hashes,
            path_to_hash: &self.path_to_hash,
        };

        let info_hash = {
            let path_to_hash = self.path_to_hash.read().await;
            path_to_hash.get(&relative).copied()
        };

        std::fs::remove_file(&canonical_file).map_err(|e| format!("Failed to delete file: {e}"))?;

        if let Some(hash) = info_hash {
            detach.detach(Some(&relative), &hash, true).await;
        }

        Ok(())
    }

    /// The archive folder must be valid and outside the watch folder: a torrent archived inside
    /// it would be picked up and loaded again by the watcher.
    fn check_archive_dir(&self, archive_dir: &Path) -> Result<(), String> {
        validate_archive_dir(archive_dir)?;
        if is_inside(archive_dir, &self.config.watch_dir)? {
            return Err("Archive folder must be outside the watch folder".to_string());
        }
        Ok(())
    }

    /// Like [`Self::delete_file`], but moves the torrent file to `archive_dir` instead of
    /// deleting it. The file is left untouched when it cannot be archived.
    pub async fn archive_file(
        &self,
        filename: &str,
        archive_dir: &Path,
    ) -> Result<PathBuf, String> {
        let (canonical_file, relative) = resolve_watch_file(&self.config.watch_dir, filename)?;
        self.check_archive_dir(archive_dir)?;

        let detach = HashDetachCtx {
            engine: &self.engine,
            loaded_hashes: &self.loaded_hashes,
            path_to_hash: &self.path_to_hash,
        };

        let info_hash = {
            let path_to_hash = self.path_to_hash.read().await;
            path_to_hash.get(&relative).copied()
        };

        let destination = archive_torrent_file(&canonical_file, archive_dir)?;

        if let Some(hash) = info_hash {
            detach.detach(Some(&relative), &hash, true).await;
        }

        Ok(destination)
    }

    /// Archives the watch folder file that created the instance with this info hash, when that
    /// file is still on disk. Returns `Ok(None)` when there is no such file. The instance itself
    /// is left to the caller.
    pub async fn archive_by_info_hash(
        &self,
        info_hash: &[u8; 20],
        archive_dir: &Path,
    ) -> Result<Option<PathBuf>, String> {
        let relative = {
            let path_to_hash = self.path_to_hash.read().await;
            path_to_hash.iter().find(|(_, hash)| *hash == info_hash).map(|(path, _)| path.clone())
        };
        let Some(relative) = relative else {
            return Ok(None);
        };

        let file = self.config.watch_dir.join(&relative);
        if !file.is_file() {
            return Ok(None);
        }
        self.check_archive_dir(archive_dir)?;

        let destination = archive_torrent_file(&file, archive_dir)?;

        self.path_to_hash.write().await.remove(&relative);
        self.loaded_hashes.write().await.remove(info_hash);

        Ok(Some(destination))
    }

    async fn files_of(&self, info_hash: &[u8; 20]) -> Vec<PathBuf> {
        let path_to_hash = self.path_to_hash.read().await;
        path_to_hash
            .iter()
            .filter(|(path, hash)| *hash == info_hash && self.config.watch_dir.join(path).is_file())
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// Is a torrent file with this info hash in the watch folder?
    pub async fn has_file(&self, info_hash: &[u8; 20]) -> bool {
        !self.files_of(info_hash).await.is_empty()
    }

    /// Takes every torrent file with this info hash out of the watch folder: moved to
    /// `archive_dir`, or deleted without one. Returns how many there were. The instance itself is
    /// left to the caller.
    pub async fn remove_files_by_info_hash(
        &self,
        info_hash: &[u8; 20],
        archive_dir: Option<&Path>,
    ) -> Result<usize, String> {
        let files = self.files_of(info_hash).await;
        if let (false, Some(dir)) = (files.is_empty(), archive_dir) {
            self.check_archive_dir(dir)?;
        }
        for relative in &files {
            let file = self.config.watch_dir.join(relative);
            match archive_dir {
                Some(dir) => {
                    archive_torrent_file(&file, dir)?;
                }
                None => std::fs::remove_file(&file)
                    .map_err(|e| format!("Failed to delete {}: {e}", file.display()))?,
            }
            self.path_to_hash.write().await.remove(relative);
        }
        self.loaded_hashes.write().await.remove(info_hash);
        Ok(files.len())
    }

    /// Writes the trackers of `torrent` in its files of the watch folder. Returns how many files
    /// have them now.
    pub async fn write_trackers(&self, torrent: &TorrentInfo) -> Result<usize, String> {
        let files = self.files_of(&torrent.info_hash).await;
        for relative in &files {
            let name = relative.to_string_lossy();
            let (file, _) = resolve_watch_file(&self.config.watch_dir, &name)?;
            rewrite_file(&file, |data| torrent.write_trackers(data))
                .map_err(|e| format!("{name}: {e}"))?;
        }
        Ok(files.len())
    }

    pub async fn remove_info_hash(&self, info_hash: &[u8; 20]) {
        let removed = self.loaded_hashes.write().await.remove(info_hash);
        if removed {
            tracing::info!("Removed info_hash {} from watch service", hex::encode(info_hash));
        }
    }
}

struct WatchContext<'a, E: WatchEngine> {
    auto_start: &'a Arc<AtomicBool>,
    engine: &'a Arc<E>,
    loaded_hashes: &'a Arc<RwLock<HashSet<[u8; 20]>>>,
    path_to_hash: &'a Arc<RwLock<HashMap<PathBuf, [u8; 20]>>>,
    watch_dir: &'a Path,
}

/// Largest `.torrent` file read from the watch folder.
const MAX_TORRENT_FILE_BYTES: u64 = 50 * 1024 * 1024;

fn read_torrent_file(path: &Path) -> Result<Vec<u8>, String> {
    // A FIFO or a huge file dropped in the watch folder must not block or exhaust memory
    let meta = std::fs::metadata(path).map_err(|e| format!("Failed to read torrent file: {e}"))?;
    if !meta.is_file() {
        return Err("Not a regular file".to_string());
    }
    if meta.len() > MAX_TORRENT_FILE_BYTES {
        return Err(format!("Torrent file too large ({} bytes)", meta.len()));
    }
    std::fs::read(path).map_err(|e| format!("Failed to read torrent file: {e}"))
}

/// Replaces a file in one step: an interrupted write never leaves a truncated torrent.
fn rewrite_file(
    file: &Path,
    edit: impl Fn(&[u8]) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let data = read_torrent_file(file)?;
    let edited = edit(&data)?;
    if edited == data {
        return Ok(());
    }
    // Not a .torrent name: the watcher ignores it
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let written = std::fs::write(&temporary, edited)
        .and_then(|()| std::fs::set_permissions(&temporary, std::fs::metadata(file)?.permissions()))
        .and_then(|()| std::fs::rename(&temporary, file));
    written.map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        format!("Failed to write torrent file: {e}")
    })
}

async fn process_torrent_file<E: WatchEngine>(
    path: &Path,
    context: &WatchContext<'_, E>,
) -> Result<(), String> {
    let auto_start = context.auto_start.load(Ordering::Relaxed);
    let data = read_torrent_file(path)?;

    let torrent =
        TorrentSummary::from_bytes(&data).map_err(|e| format!("Failed to parse torrent: {e}"))?;

    let info_hash = torrent.info_hash;

    {
        let hashes = context.loaded_hashes.read().await;
        if hashes.contains(&info_hash) {
            if context.engine.find_instance_by_info_hash(&info_hash).await.is_some() {
                if let Err(e) = context
                    .engine
                    .update_instance_source_by_info_hash(&info_hash, InstanceSource::WatchFolder)
                    .await
                {
                    tracing::warn!("Failed to update instance source: {}", e);
                }
            }

            context.engine.learn_private(&info_hash, torrent.private).await;

            let canonical_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            if let Ok(relative) = relative_watch_path(context.watch_dir, &canonical_path) {
                let known = context.path_to_hash.write().await.insert(relative, info_hash);
                // The file of this instance was only written again, such as with other trackers
                if known == Some(info_hash) {
                    return Ok(());
                }
            }

            tracing::warn!(
                "Skipping duplicate torrent '{}' (info_hash: {})",
                torrent.name,
                hex::encode(info_hash)
            );
            return Ok(());
        }
    }

    let new_id = context.engine.next_instance_id();
    let config = context
        .engine
        .default_config()
        .await
        .unwrap_or_else(|| rustatio_core::FakerConfig::default().with_default_client());
    let instance = NewInstance { id: new_id.clone(), info: torrent.to_info(), config, auto_start };

    context.engine.create_instance(instance).await?;

    context.loaded_hashes.write().await.insert(info_hash);

    let canonical_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let relative = relative_watch_path(context.watch_dir, &canonical_path)?;
    context.path_to_hash.write().await.insert(relative, info_hash);

    tracing::info!("Loaded torrent '{}' from watch folder as instance", torrent.name);

    if auto_start {
        if let Err(e) = context.engine.start_instance(&new_id).await {
            tracing::warn!("Failed to auto-start instance {}: {}", new_id, e);
        }
    }

    Ok(())
}

pub struct WatchRunner<E: WatchEngine> {
    watch_dir: PathBuf,
    auto_start: Arc<AtomicBool>,
    max_depth: Arc<AtomicU32>,
    engine: Arc<E>,
    loaded_hashes: Arc<RwLock<HashSet<[u8; 20]>>>,
    path_to_hash: Arc<RwLock<HashMap<PathBuf, [u8; 20]>>>,
    shutdown_rx: mpsc::Receiver<()>,
}

/// A file is read when nothing was written to it for this long: one copy sends several events,
/// and files dropped together wait together instead of one after the other.
const SETTLE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

impl<E: WatchEngine> WatchRunner<E> {
    /// Loads the files of `pending` that are complete.
    async fn load_settled(&self, pending: &mut HashMap<PathBuf, Instant>) {
        let now = Instant::now();
        let mut ready: Vec<PathBuf> =
            pending.iter().filter(|(_, due)| **due <= now).map(|(path, _)| path.clone()).collect();
        ready.sort();

        let context = WatchContext {
            auto_start: &self.auto_start,
            engine: &self.engine,
            loaded_hashes: &self.loaded_hashes,
            path_to_hash: &self.path_to_hash,
            watch_dir: &self.watch_dir,
        };
        for path in ready {
            pending.remove(&path);
            if let Err(e) = process_torrent_file(&path, &context).await {
                tracing::warn!("Failed to process {:?}: {}", path, e);
            }
        }
    }

    async fn run(mut self) -> Result<(), String> {
        let (tx, mut rx) = mpsc::channel(100);

        let mut watcher = RecommendedWatcher::new(
            move |res: Result<Event, notify::Error>| {
                if let Ok(event) = res {
                    let _ = tx.blocking_send(event);
                }
            },
            Config::default(),
        )
        .map_err(|e| format!("Failed to create watcher: {e}"))?;

        watcher
            .watch(&self.watch_dir, RecursiveMode::Recursive)
            .map_err(|e| format!("Failed to watch directory: {e}"))?;

        // Files to load, with the time from which they are considered complete
        let mut pending: HashMap<PathBuf, Instant> = HashMap::new();

        loop {
            let next = pending.values().min().copied();
            tokio::select! {
                _ = self.shutdown_rx.recv() => {
                    break;
                }
                () = async { tokio::time::sleep_until(next.unwrap_or_else(Instant::now)).await },
                    if next.is_some() =>
                {
                    self.load_settled(&mut pending).await;
                }
                Some(event) = rx.recv() => {
                    if matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_)) {
                        for path in event.paths {
                            let max_depth = self.max_depth.load(Ordering::Relaxed);
                            if is_torrent_file(&path)
                                && crate::paths::is_within_depth(&self.watch_dir, &path, max_depth, false)
                            {
                                pending.insert(path, Instant::now() + SETTLE_DELAY);
                            }
                        }
                    } else if matches!(event.kind, EventKind::Remove(_)) {
                        let detach = HashDetachCtx {
                            engine: &self.engine,
                            loaded_hashes: &self.loaded_hashes,
                            path_to_hash: &self.path_to_hash,
                        };

                        for path in event.paths {
                            pending.remove(&path);
                            let (info_hash, matched_path) = {
                                let mapping = self.path_to_hash.read().await;
                                let relative = relative_watch_path(&self.watch_dir, &path).ok();

                                relative.map_or((None, None), |relative| {
                                    mapping.get(&relative).map_or((None, None), |&hash| {
                                        (Some(hash), Some(relative.clone()))
                                    })
                                })
                            };

                            if let Some(hash) = info_hash {
                                detach.detach(matched_path.as_ref(), &hash, true).await;
                            }
                        }
                    }
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[derive(Clone, Default)]
    struct MockEngine {
        instances: Arc<RwLock<Vec<InstanceState>>>,
        started: Arc<RwLock<Vec<String>>>,
    }

    impl MockEngine {
        fn with_instances(instances: Vec<InstanceState>) -> Self {
            Self {
                instances: Arc::new(RwLock::new(instances)),
                started: Arc::new(RwLock::new(Vec::new())),
            }
        }

        async fn started_ids(&self) -> Vec<String> {
            self.started.read().await.clone()
        }
    }

    #[async_trait]
    impl WatchEngine for MockEngine {
        async fn list_instances(&self) -> Vec<InstanceState> {
            self.instances.read().await.clone()
        }

        async fn create_instance(&self, _instance: NewInstance) -> Result<(), String> {
            Ok(())
        }

        async fn start_instance(&self, id: &str) -> Result<(), String> {
            self.started.write().await.push(id.to_string());
            Ok(())
        }

        async fn delete_instance_by_info_hash(&self, _info_hash: &[u8; 20]) -> Result<(), String> {
            Ok(())
        }

        async fn find_instance_by_info_hash(&self, info_hash: &[u8; 20]) -> Option<String> {
            self.instances
                .read()
                .await
                .iter()
                .find(|inst| inst.info_hash == *info_hash)
                .map(|inst| inst.id.clone())
        }

        async fn update_instance_source_by_info_hash(
            &self,
            info_hash: &[u8; 20],
            source: InstanceSource,
        ) -> Result<(), String> {
            let mut instances = self.instances.write().await;
            for inst in instances.iter_mut() {
                if inst.info_hash == *info_hash {
                    inst.source = source;
                }
            }
            Ok(())
        }

        async fn default_config(&self) -> Option<rustatio_core::FakerConfig> {
            None
        }

        fn next_instance_id(&self) -> String {
            "1".to_string()
        }
    }

    fn watch_instance(id: &str, state: &str) -> InstanceState {
        InstanceState {
            id: id.to_string(),
            info_hash: [1; 20],
            source: InstanceSource::WatchFolder,
            state: state.to_string(),
            name: "watch".to_string(),
        }
    }

    #[tokio::test]
    async fn init_from_state_keeps_the_saved_state_of_watch_instances(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let engine = MockEngine::with_instances(vec![
            watch_instance("w1", "stopped"),
            watch_instance("w2", "paused"),
        ]);
        let config = EngineConfig {
            watch_dir: temp.path().to_path_buf(),
            auto_start: true,
            enabled: true,
            max_depth: 1,
        };

        let service = WatchService::new(config, Arc::new(engine.clone()));
        service.init_from_state().await;

        // Paused or stopped before the shutdown: they stay that way
        let started = engine.started_ids().await;
        assert_eq!(started, Vec::<String>::new());
        // Their files are known: not loaded a second time
        assert!(service.loaded_hashes.read().await.contains(&[1; 20]));
        Ok(())
    }

    #[tokio::test]
    async fn init_from_state_does_not_restart_running_watch_instances(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let engine = MockEngine::with_instances(vec![watch_instance("w1", "running")]);
        let config = EngineConfig {
            watch_dir: temp.path().to_path_buf(),
            auto_start: true,
            enabled: true,
            max_depth: 1,
        };

        let service = WatchService::new(config, Arc::new(engine.clone()));
        service.init_from_state().await;

        let started = engine.started_ids().await;
        assert_eq!(started, Vec::<String>::new());
        Ok(())
    }

    #[tokio::test]
    async fn init_from_state_does_not_start_when_auto_start_is_disabled(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let engine = MockEngine::with_instances(vec![watch_instance("w1", "stopped")]);
        let config = EngineConfig {
            watch_dir: temp.path().to_path_buf(),
            auto_start: false,
            enabled: true,
            max_depth: 1,
        };

        let service = WatchService::new(config, Arc::new(engine.clone()));
        service.init_from_state().await;

        let started = engine.started_ids().await;
        assert_eq!(started, Vec::<String>::new());
        Ok(())
    }

    #[tokio::test]
    async fn remove_files_by_info_hash_takes_every_copy() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp = TempDir::new()?;
        let watch_dir = temp.path().join("watch");
        std::fs::create_dir_all(&watch_dir)?;
        let archive = temp.path().join("archive");
        let config = EngineConfig {
            watch_dir: watch_dir.clone(),
            auto_start: false,
            enabled: true,
            max_depth: 1,
        };
        let service = WatchService::new(config, Arc::new(MockEngine::with_instances(vec![])));
        let hash = [7_u8; 20];
        let put = || async {
            for name in ["one.torrent", "copy.torrent", "other.torrent"] {
                std::fs::write(watch_dir.join(name), name)?;
                let hash = if name == "other.torrent" { [8; 20] } else { hash };
                service.path_to_hash.write().await.insert(PathBuf::from(name), hash);
                service.loaded_hashes.write().await.insert(hash);
            }
            Ok::<(), std::io::Error>(())
        };

        put().await?;
        assert_eq!(service.remove_files_by_info_hash(&hash, None).await?, 2);
        assert!(!service.has_file(&hash).await && service.has_file(&[8; 20]).await);
        assert!(!service.loaded_hashes.read().await.contains(&hash));

        put().await?;
        let inside = watch_dir.join("archive");
        assert!(service.remove_files_by_info_hash(&hash, Some(&inside)).await.is_err());
        assert!(service.has_file(&hash).await);
        assert_eq!(service.remove_files_by_info_hash(&hash, Some(&archive)).await?, 2);
        assert!(archive.join("one.torrent").is_file() && archive.join("copy.torrent").is_file());
        assert!(!service.has_file(&hash).await && service.has_file(&[8; 20]).await);
        // Nothing left: not an error
        assert_eq!(service.remove_files_by_info_hash(&hash, Some(&archive)).await?, 0);
        Ok(())
    }

    #[test]
    fn resolve_watch_file_only_accepts_torrents_of_the_folder(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let watch_dir = temp.path().join("watch");
        std::fs::create_dir_all(watch_dir.join("tracker"))?;
        std::fs::write(watch_dir.join("tracker").join("one.torrent"), b"d4:infod4:name1:aee")?;
        std::fs::write(watch_dir.join("notes.txt"), b"keep me")?;
        std::fs::write(temp.path().join("outside.torrent"), b"x")?;

        let (_, relative) = resolve_watch_file(&watch_dir, "tracker/one.torrent")?;
        assert_eq!(relative, PathBuf::from("tracker/one.torrent"));

        assert!(resolve_watch_file(&watch_dir, "notes.txt").is_err());
        assert!(resolve_watch_file(&watch_dir, "tracker").is_err());
        assert!(resolve_watch_file(&watch_dir, "").is_err());
        assert!(resolve_watch_file(&watch_dir, "../outside.torrent").is_err());
        Ok(())
    }

    #[tokio::test]
    async fn archive_file_moves_the_torrent_out_of_the_watch_folder(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let watch_dir = temp.path().join("watch");
        std::fs::create_dir_all(&watch_dir)?;
        std::fs::write(watch_dir.join("one.torrent"), b"torrent")?;
        let archive = temp.path().join("archive");
        let config = EngineConfig { watch_dir, auto_start: false, enabled: true, max_depth: 1 };
        let service = WatchService::new(config.clone(), Arc::new(MockEngine::default()));

        let moved = service.archive_file("one.torrent", &archive).await?;

        assert_eq!(moved, archive.join("one.torrent"));
        assert!(!config.watch_dir.join("one.torrent").exists());
        assert_eq!(std::fs::read(&moved)?, b"torrent");
        Ok(())
    }

    #[tokio::test]
    async fn archive_file_refuses_a_folder_inside_the_watch_folder(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let watch_dir = temp.path().join("watch");
        std::fs::create_dir_all(&watch_dir)?;
        std::fs::write(watch_dir.join("one.torrent"), b"torrent")?;
        let config = EngineConfig {
            watch_dir: watch_dir.clone(),
            auto_start: false,
            enabled: true,
            max_depth: 1,
        };
        let service = WatchService::new(config, Arc::new(MockEngine::default()));

        let result = service.archive_file("one.torrent", &watch_dir.join("archive")).await;

        assert!(result.is_err());
        assert!(watch_dir.join("one.torrent").exists());
        Ok(())
    }

    #[tokio::test]
    async fn archive_by_info_hash_finds_the_file_of_a_watch_instance(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let watch_dir = temp.path().join("watch");
        std::fs::create_dir_all(watch_dir.join("tracker"))?;
        std::fs::write(watch_dir.join("tracker").join("one.torrent"), b"torrent")?;
        let archive = temp.path().join("archive");
        let config = EngineConfig {
            watch_dir: watch_dir.clone(),
            auto_start: false,
            enabled: true,
            max_depth: 2,
        };
        let service = WatchService::new(config, Arc::new(MockEngine::default()));
        service.path_to_hash.write().await.insert(PathBuf::from("tracker/one.torrent"), [7; 20]);
        service.loaded_hashes.write().await.insert([7; 20]);

        // Unknown hash: nothing to archive
        assert_eq!(service.archive_by_info_hash(&[9; 20], &archive).await?, None);

        let moved = service.archive_by_info_hash(&[7; 20], &archive).await?;

        assert_eq!(moved, Some(archive.join("one.torrent")));
        assert!(!watch_dir.join("tracker").join("one.torrent").exists());
        assert!(service.path_to_hash.read().await.is_empty());
        assert!(!service.loaded_hashes.read().await.contains(&[7; 20]));
        // File already gone: no error, nothing archived
        assert_eq!(service.archive_by_info_hash(&[7; 20], &archive).await?, None);
        Ok(())
    }

    fn torrent_bytes(name: &str) -> Vec<u8> {
        let mut data = format!(
            "d8:announce21:http://127.0.0.1:1/an4:infod6:lengthi1e4:name{}:{name}\
             12:piece lengthi16384e6:pieces20:",
            name.len()
        )
        .into_bytes();
        data.extend_from_slice(&[7; 20]);
        data.extend_from_slice(b"ee");
        data
    }

    #[tokio::test]
    async fn files_dropped_together_are_loaded_together() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp = TempDir::new()?;
        let config = EngineConfig {
            watch_dir: temp.path().to_path_buf(),
            auto_start: false,
            enabled: true,
            max_depth: 1,
        };
        let mut service = WatchService::new(config, Arc::new(MockEngine::default()));
        service.start().await?;
        // Let the watcher start
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;

        for i in 0..40 {
            let name = format!("t{i:02}");
            std::fs::write(temp.path().join(format!("{name}.torrent")), torrent_bytes(&name))?;
        }
        std::fs::remove_file(temp.path().join("t00.torrent"))?;

        // One after the other, they took at least 20 s
        let mut loaded = 0;
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            loaded = service.loaded_hashes.read().await.len();
            if loaded == 39 {
                break;
            }
        }
        assert_eq!(loaded, 39, "all the files but the removed one are loaded within 5 s");
        service.stop().await;
        Ok(())
    }
}
