//! Background work: a tokio task that polls due sources every minute and on
//! demand (`PollTrigger`), and one that indexes the headers of new packages
//! after each poll and every minute (`IndexTrigger`).

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use shelf_persistence::SeaOrmRepository;
use shelf_sync::{Indexer, Poller, PublishOutcome, Publisher};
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

/// Runs one round in its own task: a panic is logged and the loop goes on,
/// instead of stopping polling, indexing or publication for good.
async fn round<F>(name: &'static str, work: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    if let Err(e) = tokio::spawn(work).await {
        log::error!("{name} round panicked, retrying at the next tick: {e}");
    }
}

/// Run the polling loop until the process exits. Each poll wakes the
/// indexer up.
pub fn spawn(poller: Arc<Poller>, mut requests: mpsc::Receiver<Uuid>, index: IndexTrigger) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let (poller, index) = (poller.clone(), index.clone());
            tokio::select! {
                _ = tick.tick() => round("polling", async move {
                    match poller.poll_due(Utc::now()).await {
                        Ok(summary) if summary != Default::default() => {
                            log::info!("polling: {summary:?}");
                            index.request();
                        }
                        Ok(_) => {}
                        Err(e) => log::error!("polling failed: {e}"),
                    }
                }).await,
                Some(id) = requests.recv() => round("polling", async move {
                    match poller.poll_now(id, Utc::now()).await {
                        Ok(_) => index.request(),
                        Err(e) => log::warn!("poll of {id} skipped: {e}"),
                    }
                }).await,
            }
        }
    });
}

/// Run the indexing and publication loop until the process exits: every
/// `TICK` (failed headers come due for a retry, sources may have changed)
/// and whenever `trigger` fires. Each round indexes what is pending, then
/// republishes the shelf channels whose content changed.
///
/// The janitor runs in the same loop, at most every `JANITOR_EVERY`: never
/// alongside a publication, which may reuse a blob it would delete.
pub fn spawn_indexer(
    indexer: Arc<Indexer>,
    publisher: Arc<Publisher<SeaOrmRepository>>,
    janitor: Arc<crate::janitor::Janitor>,
    trigger: IndexTrigger,
) {
    tokio::spawn(async move {
        let mut janitor_due = tokio::time::Instant::now();
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = trigger.0.notified() => {}
            }
            let indexer = indexer.clone();
            round("indexing", async move {
                match indexer.index_all(Utc::now()).await {
                    Ok(summary) if summary.total() > 0 => log::info!("indexing: {summary:?}"),
                    Ok(_) => {}
                    Err(e) => log::error!("indexing failed: {e}"),
                }
            })
            .await;
            let publisher = publisher.clone();
            round(
                "publication",
                async move { publish_round(&publisher).await },
            )
            .await;
            if tokio::time::Instant::now() >= janitor_due {
                janitor_due = tokio::time::Instant::now() + JANITOR_EVERY;
                let janitor = janitor.clone();
                round("janitor", async move {
                    match janitor.run(Utc::now()).await {
                        Ok(summary) if summary != Default::default() => {
                            log::info!("janitor: {summary:?}");
                        }
                        Ok(_) => {}
                        Err(e) => log::error!("janitor failed: {e}"),
                    }
                })
                .await;
            }
        }
    });
}

/// How often the janitor runs (and once at startup).
pub const JANITOR_EVERY: Duration = Duration::from_secs(3600);

async fn publish_round(publisher: &Publisher<SeaOrmRepository>) {
    let outcomes = match publisher.publish_all(Utc::now()).await {
        Ok(outcomes) => outcomes,
        Err(e) => return log::error!("publication failed: {e}"),
    };
    for (shelf, channel, outcome) in outcomes {
        let name = format!(
            "{}/{} {}",
            shelf.format.as_str(),
            shelf.slug,
            channel.as_str()
        );
        match outcome {
            Ok(PublishOutcome::Published { packages }) => {
                log::info!("published {name}: {packages} packages");
            }
            Ok(PublishOutcome::Waiting { pending }) => {
                log::debug!("{name} waits for {pending} headers");
            }
            Ok(PublishOutcome::Unchanged | PublishOutcome::Unsupported) => {}
            Err(e) => log::error!("publishing {name} failed: {e}"),
        }
    }
}
