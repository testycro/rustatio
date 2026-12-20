use super::instance::FakerInstance;
use super::state::AppState;
use async_trait::async_trait;
use rustatio_core::{FakerState, FakerStats, RatioFakerHandle};
use std::collections::HashMap;
use std::sync::Arc;

/// Name shown in the logs for an instance: its torrent name, or its id when it has none.
pub fn instance_label(instances: &HashMap<String, FakerInstance>, id: &str) -> String {
    instances
        .get(id)
        .map(|instance| instance.summary.name.as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(id)
        .to_string()
}

#[async_trait]
pub trait InstanceLifecycle {
    async fn start_instance(&self, id: &str) -> Result<(), String>;
    async fn recover_tracker_instance(&self, id: &str) -> Result<FakerStats, String>;
    async fn stop_instance(&self, id: &str) -> Result<FakerStats, String>;
    async fn pause_instance(&self, id: &str) -> Result<(), String>;
    async fn resume_instance(&self, id: &str) -> Result<(), String>;
    async fn update_instance(&self, id: &str) -> Result<FakerStats, String>;
    async fn update_stats_only(&self, id: &str) -> Result<FakerStats, String>;
}

impl AppState {
    /// Run `action` on the faker of instance `id`, inside the instance's log context.
    async fn with_faker<T, F, Fut>(&self, id: &str, action: F) -> Result<T, String>
    where
        F: FnOnce(Arc<RatioFakerHandle>) -> Fut + Send,
        Fut: std::future::Future<Output = Result<T, String>> + Send,
    {
        let (label, faker) = {
            let instances = self.instances.read().await;
            let instance = instances.get(id).ok_or("Instance not found")?;
            (instance_label(&instances, id), Arc::clone(&instance.faker))
        };
        rustatio_core::logger::with_instance_context(label, action(faker)).await
    }

    /// Copy the totals of the latest stats into the instance (used by the saves).
    async fn sync_instance_totals(&self, id: &str, stats: &FakerStats) {
        if let Some(instance) = self.instances.write().await.get_mut(id) {
            instance.cumulative_uploaded = stats.uploaded;
            instance.cumulative_downloaded = stats.downloaded;
            instance.config.completion_percent = stats.torrent_completion;
        }
    }

    /// Save, update the peer listener port and notify the clients after a state change.
    async fn after_state_change(&self, id: &str, action: &str) {
        if let Err(e) = self.save_state().await {
            tracing::warn!("Failed to save state after {}: {}", action, e);
        }
        self.refresh_peer_listener_port().await;
        self.emit_instance_summaries(&[id.to_string()]).await;
    }

    /// Run a periodic update and sync the totals (no save: the scheduler saves on its own).
    async fn run_update(&self, id: &str, stats_only: bool) -> Result<FakerStats, String> {
        self.with_faker(id, |faker| async move {
            let result =
                if stats_only { faker.update_stats_only().await } else { faker.update().await };
            result.map_err(|e| e.to_string())?;
            let stats = faker.stats_snapshot();
            self.sync_instance_totals(id, &stats).await;
            Ok(stats)
        })
        .await
    }
}

#[async_trait]
impl InstanceLifecycle for AppState {
    async fn start_instance(&self, id: &str) -> Result<(), String> {
        self.with_faker(id, |faker| async move {
            let restore = faker.with_stats(|stats| {
                matches!(stats.state, FakerState::Running | FakerState::Starting)
                    && stats.elapsed_time.as_secs() > 0
            });
            if restore { faker.restore_running().await } else { faker.start().await }
                .map_err(|e| e.to_string())?;
            self.after_state_change(id, "starting instance").await;
            Ok(())
        })
        .await
    }

    async fn recover_tracker_instance(&self, id: &str) -> Result<FakerStats, String> {
        self.with_faker(id, |faker| async move {
            let stats = faker.recover_tracker().await.map_err(|e| e.to_string())?;
            self.sync_instance_totals(id, &stats).await;
            self.after_state_change(id, "tracker recovery attempt").await;
            Ok(stats)
        })
        .await
    }

    async fn stop_instance(&self, id: &str) -> Result<FakerStats, String> {
        self.with_faker(id, |faker| async move {
            faker.stop().await.map_err(|e| e.to_string())?;
            let stats = faker.stats_snapshot();
            self.sync_instance_totals(id, &stats).await;
            self.after_state_change(id, "stopping instance").await;
            Ok(stats)
        })
        .await
    }

    async fn pause_instance(&self, id: &str) -> Result<(), String> {
        self.with_faker(id, |faker| async move {
            faker.pause().await.map_err(|e| e.to_string())?;
            self.after_state_change(id, "pausing instance").await;
            Ok(())
        })
        .await
    }

    async fn resume_instance(&self, id: &str) -> Result<(), String> {
        self.with_faker(id, |faker| async move {
            faker.resume().await.map_err(|e| e.to_string())?;
            self.after_state_change(id, "resuming instance").await;
            Ok(())
        })
        .await
    }

    async fn update_instance(&self, id: &str) -> Result<FakerStats, String> {
        self.run_update(id, false).await
    }

    async fn update_stats_only(&self, id: &str) -> Result<FakerStats, String> {
        self.run_update(id, true).await
    }
}
