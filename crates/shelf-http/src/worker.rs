//! Background work: a tokio task that polls due sources every minute and on
//! demand (`PollTrigger`), and one that indexes the headers of new packages
//! after each poll and every minute (`IndexTrigger`).

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use shelf_sync::{Indexer, Poller};
use tokio::sync::{Notify, mpsc};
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

/// Handle to wake the indexer up, e.g. after new releases were stored.
#[derive(Clone, Default)]
pub struct IndexTrigger(Arc<Notify>);

impl IndexTrigger {
    pub fn request(&self) {
        self.0.notify_one();
    }
}

/// Run the polling loop until the process exits. Each poll wakes the
/// indexer up.
pub fn spawn(poller: Arc<Poller>, mut requests: mpsc::Receiver<Uuid>, index: IndexTrigger) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => match poller.poll_due(Utc::now()).await {
                    Ok(summary) if summary != Default::default() => {
                        log::info!("polling: {summary:?}");
                        index.request();
                    }
                    Ok(_) => {}
                    Err(e) => log::error!("polling failed: {e}"),
                },
                Some(id) = requests.recv() => {
                    match poller.poll_now(id, Utc::now()).await {
                        Ok(_) => index.request(),
                        Err(e) => log::warn!("poll of {id} skipped: {e}"),
                    }
                }
            }
        }
    });
}

/// Run the indexing loop until the process exits: every `TICK` (failed
/// headers come due for a retry) and whenever `trigger` fires.
pub fn spawn_indexer(indexer: Arc<Indexer>, trigger: IndexTrigger) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = trigger.0.notified() => {}
            }
            match indexer.index_all(Utc::now()).await {
                Ok(summary) if summary.total() > 0 => log::info!("indexing: {summary:?}"),
                Ok(_) => {}
                Err(e) => log::error!("indexing failed: {e}"),
            }
        }
    });
}
