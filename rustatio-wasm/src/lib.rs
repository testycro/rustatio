use futures::future::join_all;
use futures::lock::Mutex;
use rustatio_core::FakerError;
use rustatio_core::{
    primary_tracker_host, ClientType, FakerConfig, FakerState, FakerStats, GridImportSettings,
    InstanceSummary, PresetSettings, RatioFaker, TorrentInfo, TorrentSummary,
};
use serde::Serialize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write;
use std::rc::Rc;
use std::sync::Arc;
use wasm_bindgen::prelude::*;

// Re-export the set_log_callback function from rustatio_core (WASM only)
#[cfg(target_arch = "wasm32")]
pub use rustatio_core::logger::set_log_callback;

/// Serialize to `JsValue` with maps as plain JS objects (not Map instances).
/// `serde_wasm_bindgen`'s default serializes `serde_json::Value::Object` as JS Map,
/// which breaks property access like `result.imported` in JavaScript.
fn to_js<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    value
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|e| JsValue::from_str(&e.to_string()))
}

/// One faker shared by the async operations. They take turns on `faker`; `stats` is the last
/// published snapshot, readable while an operation waits for its tracker.
struct SharedFaker {
    faker: Mutex<RatioFaker>,
    stats: RefCell<FakerStats>,
}

impl SharedFaker {
    fn new(faker: RatioFaker) -> Rc<Self> {
        let stats = RefCell::new(faker.get_stats());
        Rc::new(Self { faker: Mutex::new(faker), stats })
    }

    fn publish(&self, faker: &RatioFaker) {
        *self.stats.borrow_mut() = faker.get_stats();
    }

    fn snapshot(&self) -> FakerStats {
        self.stats.borrow().clone()
    }

    async fn start(&self) -> Result<(), FakerError> {
        let mut faker = self.faker.lock().await;
        let result = faker.start().await;
        self.publish(&faker);
        result
    }

    async fn stop(&self) -> Result<FakerStats, FakerError> {
        let mut faker = self.faker.lock().await;
        let final_stats = faker.get_stats();
        let result = faker.stop().await;
        self.publish(&faker);
        result.map(|()| final_stats)
    }

    async fn pause(&self) -> Result<(), FakerError> {
        let mut faker = self.faker.lock().await;
        let result = faker.pause_active();
        self.publish(&faker);
        result
    }

    async fn resume(&self) -> Result<(), FakerError> {
        let mut faker = self.faker.lock().await;
        let result = faker.resume_paused();
        self.publish(&faker);
        result
    }
}

struct WasmFakerInstance {
    faker: Rc<SharedFaker>,
    torrent: Arc<TorrentInfo>,
    summary: Arc<TorrentSummary>,
    config: FakerConfig,
    torrent_info_hash: [u8; 20],
    cumulative_uploaded: u64,
    cumulative_downloaded: u64,
    tags: Vec<String>,
    created_at: u64,
}

thread_local! {
    #[allow(clippy::missing_const_for_thread_local)]
    static INSTANCES: RefCell<HashMap<u32, WasmFakerInstance>> = RefCell::new(HashMap::new());
    static NEXT_ID: RefCell<u32> = const { RefCell::new(1) };
}

fn not_found(id: u32) -> JsValue {
    JsValue::from_str(&format!("Instance {id} not found"))
}

fn js_error(error: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&error.to_string())
}

fn shared_faker(id: u32) -> Result<Rc<SharedFaker>, JsValue> {
    INSTANCES.with(|instances| {
        instances
            .borrow()
            .get(&id)
            .map(|instance| Rc::clone(&instance.faker))
            .ok_or_else(|| not_found(id))
    })
}

async fn stop_instance(id: u32) -> Result<(), JsValue> {
    let final_stats = shared_faker(id)?.stop().await.map_err(js_error)?;

    INSTANCES.with(|instances| {
        if let Some(instance) = instances.borrow_mut().get_mut(&id) {
            instance.cumulative_uploaded = final_stats.uploaded;
            instance.cumulative_downloaded = final_stats.downloaded;
        }
    });

    rustatio_core::log_info!(
        "Faker stopped - Cumulative: uploaded={} bytes, downloaded={} bytes",
        final_stats.uploaded,
        final_stats.downloaded
    );
    Ok(())
}

async fn apply_config(id: u32, config: FakerConfig) -> Result<(), JsValue> {
    let shared = shared_faker(id)?;
    let mut faker = shared.faker.lock().await;
    faker
        .update_config(config.clone(), None)
        .map_err(|e| JsValue::from_str(&format!("Failed to update faker config: {e}")))?;
    shared.publish(&faker);

    INSTANCES.with(|instances| {
        if let Some(instance) = instances.borrow_mut().get_mut(&id) {
            instance.config = config;
        }
    });
    Ok(())
}

fn now_millis() -> u64 {
    js_sys::Date::now() as u64
}

fn allocate_id() -> u32 {
    NEXT_ID.with(|next_id| {
        let mut id_ref = next_id.borrow_mut();
        let id = *id_ref;
        *id_ref += 1;
        id
    })
}

#[wasm_bindgen(start)]
pub fn init() {
    console_error_panic_hook::set_once();
}

#[wasm_bindgen]
pub fn create_instance() -> u32 {
    allocate_id()
}

#[wasm_bindgen]
pub fn delete_instance(id: u32) -> Result<(), JsValue> {
    INSTANCES.with(|instances| {
        instances.borrow_mut().remove(&id);
        Ok(())
    })
}

#[wasm_bindgen]
pub fn load_torrent(file_bytes: &[u8]) -> Result<JsValue, JsValue> {
    rustatio_core::log_info!("Loading torrent file ({} bytes)", file_bytes.len());

    let torrent = TorrentInfo::from_bytes_summary(file_bytes).map_err(|e| {
        let error_msg = format!("Failed to load torrent: {e}");
        rustatio_core::log_error!("{}", error_msg);
        JsValue::from_str(&error_msg)
    })?;

    rustatio_core::log_info!("Torrent loaded: {} ({} bytes)", torrent.name, torrent.total_size);

    to_js(&torrent)
}

#[wasm_bindgen]
pub fn load_instance_torrent(id: u32, file_bytes: &[u8]) -> Result<JsValue, JsValue> {
    rustatio_core::logger::set_instance_context(Some(id));
    rustatio_core::log_info!("Loading torrent for instance {} ({} bytes)", id, file_bytes.len());

    let torrent = TorrentInfo::from_bytes_summary(file_bytes).map_err(|e| {
        let error_msg = format!("Failed to load torrent: {e}");
        rustatio_core::log_error!("{}", error_msg);
        JsValue::from_str(&error_msg)
    })?;

    let torrent_info_hash = torrent.info_hash;
    let config = FakerConfig::default();
    let response_torrent = torrent.clone();

    let duplicate = INSTANCES.with(|instances| {
        instances.borrow().iter().any(|(existing_id, instance)| {
            *existing_id != id && instance.torrent_info_hash == torrent_info_hash
        })
    });
    if duplicate {
        return Err(JsValue::from_str("Duplicate torrent skipped: already imported"));
    }

    let torrent = Arc::new(torrent.without_files());
    let summary = Arc::new(torrent.summary());

    let faker = RatioFaker::new(Arc::clone(&torrent), config.clone(), None)
        .map_err(|e| JsValue::from_str(&e.to_string()))?;

    INSTANCES.with(|instances| {
        instances.borrow_mut().insert(
            id,
            WasmFakerInstance {
                faker: SharedFaker::new(faker),
                torrent: Arc::clone(&torrent),
                summary,
                config,
                torrent_info_hash,
                cumulative_uploaded: 0,
                cumulative_downloaded: 0,
                tags: Vec::new(),
                created_at: now_millis(),
            },
        );
    });

    rustatio_core::log_info!(
        "Torrent loaded for instance {}: {} ({} bytes)",
        id,
        torrent.name,
        torrent.total_size
    );

    to_js(&response_torrent)
}

#[wasm_bindgen]
pub async fn update_instance_config(id: u32, config_json: JsValue) -> Result<(), JsValue> {
    // Only the given settings change, the others are kept
    let changes: serde_json::Value =
        serde_wasm_bindgen::from_value(config_json).map_err(js_error)?;
    let completion = shared_faker(id)?.snapshot().torrent_completion;
    let mut current = INSTANCES
        .with(|instances| instances.borrow().get(&id).map(|instance| instance.config.clone()))
        .ok_or_else(|| not_found(id))?;
    current.completion_percent = completion;
    apply_config(id, current.with_changes(&changes).map_err(js_error)?).await
}

#[wasm_bindgen]
pub async fn start_faker(
    id: u32,
    torrent_json: JsValue,
    config_json: JsValue,
) -> Result<(), JsValue> {
    rustatio_core::logger::with_instance_context(id, async move {

        let torrent: TorrentInfo = serde_wasm_bindgen::from_value(torrent_json)
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        let mut config: FakerConfig = serde_wasm_bindgen::from_value(config_json)
            .map_err(|e| JsValue::from_str(&e.to_string()))?;

        let torrent_info_hash = torrent.info_hash;

        // Preserve cumulative stats if same torrent
        let (cumulative_uploaded, cumulative_downloaded, cumulative_elapsed_secs, tags, created_at) =
            INSTANCES.with(|instances| {
                let instances_ref = instances.borrow();
                if let Some(existing) = instances_ref.get(&id) {
                    if existing.torrent_info_hash == torrent_info_hash {
                        let elapsed_secs = existing
                            .faker
                            .snapshot()
                            .elapsed_time
                            .as_secs()
                            .max(config.initial_elapsed_secs);
                        rustatio_core::log_info!(
                            "Same torrent detected - continuing with cumulative stats: uploaded={} bytes, downloaded={} bytes, seed_time={}s",
                            existing.cumulative_uploaded,
                            existing.cumulative_downloaded,
                            elapsed_secs
                        );
                        (
                            existing.cumulative_uploaded,
                            existing.cumulative_downloaded,
                            elapsed_secs,
                            existing.tags.clone(),
                            existing.created_at,
                        )
                    } else {
                        rustatio_core::log_info!(
                            "Different torrent detected - resetting cumulative stats (was: {}, now: {})",
                            existing.torrent.name,
                            torrent.name
                        );
                        (0u64, 0u64, 0u64, Vec::new(), now_millis())
                    }
                } else {
                    // No instance in memory (e.g. after a page reload): use the saved seed time
                    (0u64, 0u64, config.initial_elapsed_secs, Vec::new(), now_millis())
                }
            });

        config.initial_uploaded = cumulative_uploaded;
        config.initial_downloaded = cumulative_downloaded;
        config.initial_elapsed_secs = cumulative_elapsed_secs;

        let stored_config = config.clone();
        let torrent = Arc::new(torrent.without_files());
        let summary = Arc::new(torrent.summary());
        let faker = RatioFaker::new(Arc::clone(&torrent), config, None)
            .map_err(|e| JsValue::from_str(&e.to_string()))?;
        let faker = SharedFaker::new(faker);

        // Registered before the announce: a stop or delete received while it is pending must
        // reach this session (the stop waits for its turn)
        INSTANCES.with(|instances| {
            instances.borrow_mut().insert(
                id,
                WasmFakerInstance {
                    faker: Rc::clone(&faker),
                    torrent,
                    summary,
                    config: stored_config,
                    torrent_info_hash,
                    cumulative_uploaded,
                    cumulative_downloaded,
                    tags,
                    created_at,
                },
            );
        });

        faker.start().await.map_err(js_error)
    })
    .await
}

#[wasm_bindgen]
pub async fn update_faker(id: u32) -> Result<JsValue, JsValue> {
    rustatio_core::logger::with_instance_context(id, async move {
        let shared = shared_faker(id)?;
        let mut faker = shared.faker.lock().await;
        // Stopped or paused while this update waited for its turn: nothing to announce
        if faker.state() == FakerState::Running {
            let result = faker.update().await;
            shared.publish(&faker);
            result.map_err(js_error)?;
        }
        to_js(faker.stats())
    })
    .await
}

#[wasm_bindgen]
pub async fn update_stats_only(id: u32) -> Result<JsValue, JsValue> {
    rustatio_core::logger::with_instance_context(id, async move {
        let shared = shared_faker(id)?;
        let mut faker = shared.faker.lock().await;
        if faker.state() == FakerState::Running {
            let result = faker.update_stats_only().await;
            shared.publish(&faker);
            result.map_err(js_error)?;
        }
        to_js(faker.stats())
    })
    .await
}

#[wasm_bindgen]
#[allow(clippy::unused_async)] // stays a Promise for the JS side
pub async fn get_stats(id: u32) -> Result<JsValue, JsValue> {
    to_js(&shared_faker(id)?.snapshot())
}

#[wasm_bindgen]
pub async fn stop_faker(id: u32) -> Result<(), JsValue> {
    rustatio_core::logger::with_instance_context(id, stop_instance(id)).await
}

#[wasm_bindgen]
pub async fn pause_faker(id: u32) -> Result<(), JsValue> {
    rustatio_core::logger::with_instance_context(id, async move {
        shared_faker(id)?.pause().await.map_err(js_error)
    })
    .await
}

#[wasm_bindgen]
pub async fn resume_faker(id: u32) -> Result<(), JsValue> {
    rustatio_core::logger::with_instance_context(id, async move {
        shared_faker(id)?.resume().await.map_err(js_error)
    })
    .await
}

#[wasm_bindgen]
pub async fn recover_tracker_faker(id: u32) -> Result<JsValue, JsValue> {
    rustatio_core::logger::with_instance_context(id, async move {
        let shared = shared_faker(id)?;
        let mut faker = shared.faker.lock().await;
        let result = faker.recover_tracker_and_announce().await;
        shared.publish(&faker);
        to_js(&result.map_err(js_error)?)
    })
    .await
}

#[wasm_bindgen]
pub async fn scrape_tracker(id: u32) -> Result<JsValue, JsValue> {
    rustatio_core::logger::with_instance_context(id, async move {
        let shared = shared_faker(id)?;
        let faker = shared.faker.lock().await;
        let response = faker.scrape().await.map_err(js_error)?;
        to_js(&response)
    })
    .await
}

#[wasm_bindgen]
pub fn get_client_types() -> JsValue {
    let types = ClientType::all_ids();
    to_js(&types).expect("serializing client types to JsValue")
}

#[wasm_bindgen]
pub fn get_instance_torrent(id: u32) -> Result<JsValue, JsValue> {
    INSTANCES.with(|instances| {
        let instances_ref = instances.borrow();
        let instance = instances_ref
            .get(&id)
            .ok_or_else(|| JsValue::from_str(&format!("Instance {id} not found")))?;
        to_js(&*instance.torrent)
    })
}

#[wasm_bindgen]
pub fn get_instance_summary(id: u32) -> Result<JsValue, JsValue> {
    INSTANCES.with(|instances| {
        let instances_ref = instances.borrow();
        let instance = instances_ref
            .get(&id)
            .ok_or_else(|| JsValue::from_str(&format!("Instance {id} not found")))?;
        to_js(&*instance.summary)
    })
}

/// Applies `edit` to the torrent of an instance. Returns whether it changed.
async fn edit_trackers(
    id: u32,
    edit: impl Fn(&TorrentInfo) -> Result<Option<TorrentInfo>, String>,
) -> Result<bool, String> {
    let edited = INSTANCES.with(|instances| {
        let mut instances = instances.borrow_mut();
        let instance = instances.get_mut(&id).ok_or_else(|| format!("Instance {id} not found"))?;
        let Some(torrent) = edit(&instance.torrent)? else {
            return Ok::<_, String>(None);
        };
        instance.summary = Arc::new(instance.summary.with_trackers_of(&torrent));
        instance.torrent = Arc::new(torrent);
        Ok(Some((Rc::clone(&instance.faker), Arc::clone(&instance.torrent))))
    })?;
    let Some((shared, torrent)) = edited else {
        return Ok(false);
    };
    let mut faker = shared.faker.lock().await;
    faker.set_torrent(torrent);
    shared.publish(&faker);
    Ok(true)
}

#[wasm_bindgen]
pub async fn set_instance_trackers(id: u32, trackers: Vec<String>) -> Result<(), JsValue> {
    edit_trackers(id, |torrent| torrent.with_trackers(&trackers).map(Some))
        .await
        .map_err(js_error)?;
    Ok(())
}

#[wasm_bindgen]
pub async fn grid_replace_tracker(
    ids: Vec<u32>,
    find: String,
    replace: String,
) -> Result<JsValue, JsValue> {
    let mut succeeded = Vec::new();
    let mut failed = Vec::new();
    for id in ids {
        match edit_trackers(id, |t| t.with_tracker_replaced(&find, &replace)).await {
            Ok(true) => succeeded.push(id),
            Ok(false) => {}
            Err(error) => failed.push(serde_json::json!({ "id": id, "error": error })),
        }
    }
    to_js(&serde_json::json!({ "succeeded": succeeded, "failed": failed }))
}

#[wasm_bindgen]
pub fn get_client_infos() -> JsValue {
    let infos = ClientType::all_infos();
    to_js(&infos).expect("serializing client infos to JsValue")
}

// --- Client definitions (add / edit / delete emulated clients) ---
//
// The registry lives in rustatio-core. Without a backend state file, persisting it is up to
// the JS side (localStorage): it reads the list back after every change and restores it at
// startup with `set_client_definitions`.

#[wasm_bindgen]
pub fn get_client_definitions() -> Result<JsValue, JsValue> {
    to_js(&rustatio_core::client_definitions())
}

#[wasm_bindgen]
pub fn upsert_client_definition(definition: JsValue) -> Result<(), JsValue> {
    let definition: rustatio_core::ClientDefinition = serde_wasm_bindgen::from_value(definition)
        .map_err(|e| JsValue::from_str(&format!("Invalid client definition: {e}")))?;

    rustatio_core::upsert_client_definition(definition).map_err(|e| JsValue::from_str(&e))
}

#[wasm_bindgen]
pub fn delete_client_definition(id: &str) -> Result<(), JsValue> {
    rustatio_core::remove_client_definition(id).map_err(|e| JsValue::from_str(&e))
}

/// Replaces the whole list (restore from localStorage). Invalid entries are skipped; if none
/// is valid the built-in clients are used. Returns the number of accepted definitions.
#[wasm_bindgen]
pub fn set_client_definitions(definitions: JsValue) -> Result<u32, JsValue> {
    let definitions: Vec<rustatio_core::ClientDefinition> =
        serde_wasm_bindgen::from_value(definitions)
            .map_err(|e| JsValue::from_str(&format!("Invalid client definitions: {e}")))?;

    let accepted = rustatio_core::set_client_definitions(definitions);
    Ok(u32::try_from(accepted).unwrap_or(u32::MAX))
}

// --- Grid Operations ---

#[wasm_bindgen]
pub async fn grid_import(torrent_files: JsValue, config_json: JsValue) -> Result<JsValue, JsValue> {
    let files: Vec<Vec<u8>> = serde_wasm_bindgen::from_value(torrent_files)
        .map_err(|e| JsValue::from_str(&e.to_string()))?;

    let settings: GridImportSettings = serde_wasm_bindgen::from_value(config_json)
        .map_err(|e| JsValue::from_str(&e.to_string()))?;

    let mut imported: Vec<serde_json::Value> = Vec::new();
    let mut duplicates: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut seen_hashes = std::collections::HashSet::new();

    for file_bytes in &files {
        let torrent = match TorrentInfo::from_bytes_summary(file_bytes) {
            Ok(t) => t,
            Err(e) => {
                errors.push(format!("Failed to parse torrent: {e}"));
                continue;
            }
        };

        let preset = settings.resolve_for_instance();
        let mut config: FakerConfig = preset.into();
        config.initial_uploaded = 0;
        config.initial_downloaded = 0;

        let name = torrent.name.clone();
        let info_hash_hex = torrent.info_hash.iter().fold(String::new(), |mut acc, b| {
            let _ = write!(acc, "{b:02x}");
            acc
        });
        let torrent_info_hash = torrent.info_hash;
        let total_size = torrent.total_size;

        if !seen_hashes.insert(torrent_info_hash) {
            duplicates.push(format!("{name}: duplicate in import batch"));
            continue;
        }

        let already_imported = INSTANCES.with(|instances| {
            instances
                .borrow()
                .values()
                .any(|instance| instance.torrent_info_hash == torrent_info_hash)
        });
        if already_imported {
            duplicates.push(format!("{name}: already imported"));
            continue;
        }

        let id = allocate_id();

        let torrent = Arc::new(torrent.without_files());
        let summary = Arc::new(torrent.summary());

        match RatioFaker::new(Arc::clone(&torrent), config.clone(), None) {
            Ok(mut faker) => {
                if settings.auto_start {
                    if let Err(e) = faker.start().await {
                        errors.push(format!("{name}: {e}"));
                        continue;
                    }
                }

                INSTANCES.with(|instances| {
                    instances.borrow_mut().insert(
                        id,
                        WasmFakerInstance {
                            faker: SharedFaker::new(faker),
                            torrent,
                            summary,
                            config,
                            torrent_info_hash,
                            cumulative_uploaded: 0,
                            cumulative_downloaded: 0,
                            tags: settings.tags.clone(),
                            created_at: now_millis(),
                        },
                    );
                });

                imported.push(serde_json::json!({
                    "id": id.to_string(),
                    "name": name,
                    "infoHash": info_hash_hex,
                    "totalSize": total_size,
                }));
            }
            Err(e) => {
                errors.push(format!("{name}: {e}"));
            }
        }
    }

    let result =
        serde_json::json!({ "imported": imported, "duplicates": duplicates, "errors": errors });
    to_js(&result)
}

fn grid_response(results: Vec<(u32, Result<(), String>)>) -> Result<JsValue, JsValue> {
    let mut succeeded: Vec<String> = Vec::new();
    let mut failed: Vec<serde_json::Value> = Vec::new();

    for (id, result) in results {
        match result {
            Ok(()) => succeeded.push(id.to_string()),
            Err(error) => {
                failed.push(serde_json::json!({ "id": id.to_string(), "error": error }));
            }
        }
    }

    to_js(&serde_json::json!({ "succeeded": succeeded, "failed": failed }))
}

fn grid_ids(ids_json: JsValue) -> Result<Vec<u32>, JsValue> {
    serde_wasm_bindgen::from_value(ids_json).map_err(js_error)
}

#[allow(clippy::needless_pass_by_value)] // used with map_err
fn describe(error: JsValue) -> String {
    error.as_string().unwrap_or_else(|| "Unknown error".to_string())
}

#[wasm_bindgen]
pub async fn grid_start(ids_json: JsValue) -> Result<JsValue, JsValue> {
    let results = join_all(grid_ids(ids_json)?.into_iter().map(|id| async move {
        let result = match shared_faker(id) {
            Ok(faker) => faker.start().await.map_err(|e| e.to_string()),
            Err(e) => Err(describe(e)),
        };
        (id, result)
    }))
    .await;
    grid_response(results)
}

#[wasm_bindgen]
pub async fn grid_stop(ids_json: JsValue) -> Result<JsValue, JsValue> {
    let results = join_all(
        grid_ids(ids_json)?
            .into_iter()
            .map(|id| async move { (id, stop_instance(id).await.map_err(describe)) }),
    )
    .await;
    grid_response(results)
}

#[wasm_bindgen]
pub async fn grid_pause(ids_json: JsValue) -> Result<JsValue, JsValue> {
    let results = join_all(grid_ids(ids_json)?.into_iter().map(|id| async move {
        let result = match shared_faker(id) {
            Ok(faker) => faker.pause().await.map_err(|e| e.to_string()),
            Err(e) => Err(describe(e)),
        };
        (id, result)
    }))
    .await;
    grid_response(results)
}

#[wasm_bindgen]
pub async fn grid_resume(ids_json: JsValue) -> Result<JsValue, JsValue> {
    let results = join_all(grid_ids(ids_json)?.into_iter().map(|id| async move {
        let result = match shared_faker(id) {
            Ok(faker) => faker.resume().await.map_err(|e| e.to_string()),
            Err(e) => Err(describe(e)),
        };
        (id, result)
    }))
    .await;
    grid_response(results)
}

#[wasm_bindgen]
pub fn grid_delete(ids_json: JsValue) -> Result<JsValue, JsValue> {
    let ids: Vec<u32> =
        serde_wasm_bindgen::from_value(ids_json).map_err(|e| JsValue::from_str(&e.to_string()))?;

    let mut succeeded: Vec<String> = Vec::new();
    let mut failed: Vec<serde_json::Value> = Vec::new();

    INSTANCES.with(|instances| {
        let mut instances_ref = instances.borrow_mut();
        for id in ids {
            if instances_ref.remove(&id).is_some() {
                succeeded.push(id.to_string());
            } else {
                failed.push(serde_json::json!({ "id": id.to_string(), "error": format!("Instance {} not found", id) }));
            }
        }
    });

    let result = serde_json::json!({ "succeeded": succeeded, "failed": failed });
    to_js(&result)
}

#[wasm_bindgen]
pub async fn grid_update_config(
    ids_json: JsValue,
    config_json: JsValue,
) -> Result<JsValue, JsValue> {
    let preset: PresetSettings = serde_wasm_bindgen::from_value(config_json).map_err(js_error)?;
    let faker_config: FakerConfig = preset.into();

    let results = join_all(grid_ids(ids_json)?.into_iter().map(|id| {
        let faker_config = faker_config.clone();
        async move { (id, update_grid_config(id, faker_config).await.map_err(describe)) }
    }))
    .await;
    grid_response(results)
}

async fn update_grid_config(id: u32, config: FakerConfig) -> Result<(), JsValue> {
    let shared = shared_faker(id)?;
    let mut faker = shared.faker.lock().await;

    let mut new_config = config.clone();
    INSTANCES.with(|instances| {
        if let Some(instance) = instances.borrow().get(&id) {
            new_config.initial_uploaded = instance.cumulative_uploaded;
            new_config.initial_downloaded = instance.cumulative_downloaded;
        }
    });
    faker.update_config(new_config, None).map_err(js_error)?;
    shared.publish(&faker);

    INSTANCES.with(|instances| {
        if let Some(instance) = instances.borrow_mut().get_mut(&id) {
            instance.config = config;
        }
    });
    Ok(())
}

#[wasm_bindgen]
pub fn grid_tag(
    ids_json: JsValue,
    add_tags: JsValue,
    remove_tags: JsValue,
) -> Result<JsValue, JsValue> {
    let ids: Vec<u32> =
        serde_wasm_bindgen::from_value(ids_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let add: Vec<String> =
        serde_wasm_bindgen::from_value(add_tags).map_err(|e| JsValue::from_str(&e.to_string()))?;
    let remove: Vec<String> = serde_wasm_bindgen::from_value(remove_tags)
        .map_err(|e| JsValue::from_str(&e.to_string()))?;

    let mut updated = 0u32;

    INSTANCES.with(|instances| {
        let mut instances_ref = instances.borrow_mut();
        for id in ids {
            if let Some(instance) = instances_ref.get_mut(&id) {
                for tag in &remove {
                    instance.tags.retain(|t| t != tag);
                }
                for tag in &add {
                    if !instance.tags.contains(tag) {
                        instance.tags.push(tag.clone());
                    }
                }
                updated += 1;
            }
        }
    });

    let result = serde_json::json!({ "updated": updated });
    to_js(&result)
}

#[wasm_bindgen]
pub fn set_instance_tags(id: u32, tags_json: JsValue) -> Result<(), JsValue> {
    let tags: Vec<String> =
        serde_wasm_bindgen::from_value(tags_json).map_err(|e| JsValue::from_str(&e.to_string()))?;

    INSTANCES.with(|instances| {
        let mut instances_ref = instances.borrow_mut();
        match instances_ref.get_mut(&id) {
            Some(instance) => {
                instance.tags = tags;
                Ok(())
            }
            None => Err(JsValue::from_str(&format!("Instance {id} not found"))),
        }
    })
}

#[wasm_bindgen]
pub fn list_summaries() -> Result<JsValue, JsValue> {
    let mut summaries: Vec<InstanceSummary> = Vec::new();

    INSTANCES.with(|instances| {
        for (id, instance) in instances.borrow().iter() {
            let stats = instance.faker.snapshot();
            let info_hash_hex =
                instance.torrent_info_hash.iter().fold(String::new(), |mut acc, b| {
                    let _ = write!(acc, "{b:02x}");
                    acc
                });

            summaries.push(InstanceSummary {
                id: id.to_string(),
                name: instance.torrent.name.clone(),
                info_hash: info_hash_hex,
                primary_tracker_host: primary_tracker_host(&instance.torrent.announce),
                state: match stats.state {
                    FakerState::Paused => "paused".to_string(),
                    _ if stats.is_idling => "idle".to_string(),
                    _ => format!("{:?}", stats.state).to_lowercase(),
                },
                is_tracker_invalid: stats.tracker_error.is_some(),
                tracker_error: stats.tracker_error.clone(),
                tracker_retry_attempt: stats.tracker_retry_attempt,
                tracker_retry_at_ms: stats.tracker_retry_at_ms,
                tags: instance.tags.clone(),
                total_size: instance.torrent.total_size,
                uploaded: stats.uploaded,
                downloaded: stats.downloaded,
                ratio: stats.ratio,
                current_upload_rate: stats.current_upload_rate,
                current_download_rate: stats.current_download_rate,
                seeders: stats.seeders,
                leechers: stats.leechers,
                left: stats.left,
                torrent_completion: stats.torrent_completion,
                overall_progress: stats.overall_progress(&instance.config),
                source: "manual".to_string(),
                created_at: instance.created_at,
                is_idling: stats.is_idling,
                idling_reason: stats.idling_reason.clone(),
                stop_condition_met: stats.stop_condition_met,
                post_stop_action: stats.post_stop_action,
                effective_stop_at_ratio: stats.effective_stop_at_ratio,
            });
        }
    });

    to_js(&summaries)
}
