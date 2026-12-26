//! Announces the running torrents to every tracker of their list, not only to the first one, so
//! that the peer exchange brings the peers of all of them together. The first tracker, its
//! statistics and its errors stay with the faker: nothing here changes them.

use crate::peer_listener::PeerLookup;
use crate::peer_sharing::PeerSharing;
use crate::protocol::{AnnounceResponse, TrackerEvent};
use crate::{log_debug, log_info, RatioFakerHandle};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinSet;

const TICK: Duration = Duration::from_secs(5);
/// The first announces of the torrents are spread over this time
const START_SPREAD_MS: u64 = 15_000;
const MIN_INTERVAL: Duration = Duration::from_mins(5);
const MAX_INTERVAL: Duration = Duration::from_hours(2);
const RETRY: Duration = Duration::from_mins(5);
const MAX_RETRY: Duration = Duration::from_hours(1);
/// Time left to the trackers for the last "stopped", when the app exits
const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);

/// A torrent and one of its trackers
type Key = ([u8; 20], String);

struct Extra {
    faker: Arc<RatioFakerHandle>,
    next: Instant,
    failures: u32,
    /// The tracker knows this session
    started: bool,
    busy: bool,
}

struct Done {
    key: Key,
    faker: Arc<RatioFakerHandle>,
    stopping: bool,
    result: Result<AnnounceResponse, String>,
}

#[derive(Default)]
struct Extras {
    trackers: HashMap<Key, Extra>,
    running: JoinSet<Done>,
}

impl Extras {
    fn send(&mut self, key: Key, faker: Arc<RatioFakerHandle>, event: TrackerEvent) {
        let stopping = matches!(event, TrackerEvent::Stopped);
        self.running.spawn(async move {
            let result = faker.announce_to(&key.1, event).await.map_err(|e| e.to_string());
            Done { key, faker, stopping, result }
        });
    }

    /// Follows the torrents that run and their lists of trackers
    fn follow(&mut self, wanted: HashMap<Key, Arc<RatioFakerHandle>>, now: Instant) {
        let gone: Vec<Key> = self
            .trackers
            .iter()
            .filter(|(key, extra)| {
                !wanted.get(*key).is_some_and(|faker| Arc::ptr_eq(faker, &extra.faker))
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in gone {
            if let Some(extra) = self.trackers.remove(&key) {
                // An announce on its way is ended when it comes back
                if extra.started && !extra.busy {
                    self.send(key, extra.faker, TrackerEvent::Stopped);
                }
            }
        }
        for (key, faker) in wanted {
            let wait = Duration::from_millis(rand::random::<u64>() % START_SPREAD_MS);
            self.trackers.entry(key).or_insert_with(|| Extra {
                faker,
                next: now + wait,
                failures: 0,
                started: false,
                busy: false,
            });
        }
    }

    fn announce_due(&mut self, now: Instant) {
        let mut due = Vec::new();
        for (key, extra) in &mut self.trackers {
            if !extra.busy && now >= extra.next {
                extra.busy = true;
                let event = if extra.started { TrackerEvent::None } else { TrackerEvent::Started };
                due.push((key.clone(), Arc::clone(&extra.faker), event));
            }
        }
        for (key, faker, event) in due {
            self.send(key, faker, event);
        }
    }

    async fn finish(&mut self, done: Done, now: Instant) {
        let host = crate::primary_tracker_host(&done.key.1).unwrap_or_default();
        if done.stopping {
            return;
        }
        let Some(extra) =
            self.trackers.get_mut(&done.key).filter(|extra| Arc::ptr_eq(&extra.faker, &done.faker))
        else {
            // The torrent stopped meanwhile
            self.send(done.key, done.faker, TrackerEvent::Stopped);
            return;
        };
        extra.busy = false;
        match done.result {
            Ok(response) => {
                log_debug!("Extra tracker {}: {} peers", host, response.peers.len());
                extra.failures = 0;
                extra.started = true;
                let interval = Duration::from_secs(u64::try_from(response.interval).unwrap_or(0));
                extra.next = now + interval.clamp(MIN_INTERVAL, MAX_INTERVAL);
                done.faker.set_extra_peers(&done.key.1, response.peers).await;
            }
            Err(e) => {
                log_debug!("Extra tracker {}: {}", host, e);
                extra.next = now + (RETRY * 2u32.pow(extra.failures.min(4))).min(MAX_RETRY);
                extra.failures += 1;
            }
        }
    }
}

async fn wanted(lookup: &dyn PeerLookup) -> HashMap<Key, Arc<RatioFakerHandle>> {
    let mut out = HashMap::new();
    for (hash, faker) in lookup.snapshot().await {
        let Ok(faker) = faker else { continue };
        let urls = faker.extra_trackers().await;
        faker.keep_extra_peers(&urls).await;
        out.extend(urls.into_iter().map(|url| ((hash, url), Arc::clone(&faker))));
    }
    out
}

/// Runs until `closing` becomes true, then tells the trackers that the session ends.
pub async fn run(
    lookup: Arc<dyn PeerLookup>,
    mut sharing: watch::Receiver<PeerSharing>,
    mut closing: watch::Receiver<bool>,
) {
    let mut extras = Extras::default();
    let mut timer = tokio::time::interval(TICK);
    let mut enabled = false;
    sharing.mark_changed();
    loop {
        tokio::select! {
            // Nothing at all runs while it is disabled
            _ = timer.tick(), if enabled || !extras.trackers.is_empty() => {}
            changed = sharing.changed() => if changed.is_err() { break },
            // Also when the service is dropped
            () = async { let _ = closing.wait_for(|closing| *closing).await; } => break,
            Some(done) = extras.running.join_next() => {
                if let Ok(done) = done {
                    extras.finish(done, Instant::now()).await;
                }
                continue;
            }
        }
        let wanted_now = sharing.borrow().announces_to_all();
        if wanted_now != enabled {
            enabled = wanted_now;
            log_info!(
                "Announces to every tracker {}",
                if enabled { "enabled" } else { "disabled" }
            );
            if !enabled {
                for faker in lookup.snapshot().await.into_values().flatten() {
                    faker.keep_extra_peers(&[]).await;
                }
            }
        }
        if enabled || !extras.trackers.is_empty() {
            let now = Instant::now();
            let wanted = if enabled { wanted(lookup.as_ref()).await } else { HashMap::new() };
            extras.follow(wanted, now);
            extras.announce_due(now);
        }
    }
    extras.follow(HashMap::new(), Instant::now());
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, async {
        while extras.running.join_next().await.is_some() {}
    })
    .await;
}
