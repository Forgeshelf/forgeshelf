//! Background polling: a tokio task that polls due sources every minute and
//! on demand (`PollTrigger`).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use shelf_core::source::Source;
use shelf_forge::ForgeRelease;
use shelf_sync::{Poller, ReleaseSink};
use tokio::sync::mpsc;
use uuid::Uuid;

/// How often due sources are looked for.
pub const TICK: Duration = Duration::from_secs(60);

/// Handle to queue an immediate poll of a source.
#[derive(Clone)]
pub struct PollTrigger(mpsc::Sender<Uuid>);

impl PollTrigger {
    /// A trigger and its receiving end, for tests or a custom worker.
    pub fn channel() -> (Self, mpsc::Receiver<Uuid>) {
        let (tx, rx) = mpsc::channel(64);
        (Self(tx), rx)
    }

    /// Queue a poll. Dropped (and logged) if the queue is full: the regular
    /// tick polls the source later anyway.
    pub fn request(&self, id: Uuid) {
        if let Err(e) = self.0.try_send(id) {
            log::warn!("poll request for {id} dropped: {e}");
        }
    }
}

/// Run the polling loop until the process exits.
pub fn spawn(poller: Arc<Poller>, mut requests: mpsc::Receiver<Uuid>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => match poller.poll_due(Utc::now()).await {
                    Ok(summary) if summary != Default::default() => {
                        log::info!("polling: {summary:?}");
                    }
                    Ok(_) => {}
                    Err(e) => log::error!("polling failed: {e}"),
                },
                Some(id) = requests.recv() => {
                    if let Err(e) = poller.poll_now(id, Utc::now()).await {
                        log::warn!("poll of {id} skipped: {e}");
                    }
                }
            }
        }
    });
}

/// Placeholder until releases are stored (task 1.4): logs the list.
pub struct LoggingSink;

#[async_trait]
impl ReleaseSink for LoggingSink {
    async fn store(&self, source: &Source, releases: Vec<ForgeRelease>) -> Result<(), String> {
        let assets: usize = releases.iter().map(|r| r.assets.len()).sum();
        log::info!(
            "{}/{}: {} releases, {assets} assets (not stored yet)",
            source.owner,
            source.repo,
            releases.len()
        );
        Ok(())
    }
}
