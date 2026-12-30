//! Background work: a tokio task that polls due sources every minute and on
//! demand (`PollTrigger`), one that indexes the headers of new packages
//! after each poll and every minute (`IndexTrigger`), then publishes, and
//! one that builds the packages recipes ask for.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use shelf_persistence::SeaOrmRepository;
use shelf_sync::{Builder, Indexer, PollOutcome, PollSummary, Poller, PublishOutcome, Publisher};
use tokio::sync::{Notify, mpsc};
use uuid::Uuid;

use crate::task_hub::{TaskHandle, TaskHub};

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
/// indexer up. Every round is a task of `hub`.
pub fn spawn(
    poller: Arc<Poller>,
    mut requests: mpsc::Receiver<Uuid>,
    index: IndexTrigger,
    hub: TaskHub,
) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let (poller, index, hub) = (poller.clone(), index.clone(), hub.clone());
            tokio::select! {
                _ = tick.tick() => round("polling", async move {
                    let task = hub.begin("poll", None);
                    let outcome = match poller.poll_due(Utc::now()).await {
                        Ok(summary) if summary != Default::default() => {
                            index.request();
                            Ok(Some(poll_summary(&summary)))
                        }
                        Ok(_) => Ok(None),
                        Err(e) => Err(format!("polling failed: {e}")),
                    };
                    task.finish(outcome).await;
                }).await,
                Some(id) = requests.recv() => round("polling", async move {
                    let task = hub.begin("poll", Some(id));
                    let outcome = match poller.poll_now(id, Utc::now()).await {
                        Ok(outcome) => {
                            index.request();
                            Ok(Some(poll_outcome(&outcome)))
                        }
                        Err(e) => Err(format!("poll skipped: {e}")),
                    };
                    task.finish(outcome).await;
                }).await,
            }
        }
    });
}

/// Build rounds start at least this far apart, however often they are
/// woken up.
pub const BUILD_GAP: Duration = Duration::from_secs(10);

/// Run the build loop until the process exits: every `TICK` and whenever
/// `wake` fires, `BUILD_GAP` apart at least. A round that built something
/// fires `publish`.
fn spawn_builds(builder: Arc<Builder>, wake: Arc<Notify>, publish: IndexTrigger, hub: TaskHub) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut next = tokio::time::Instant::now();
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = wake.notified() => {}
            }
            tokio::time::sleep_until(next).await;
            next = tokio::time::Instant::now() + BUILD_GAP;
            let (builder, task_hub, publish) = (builder.clone(), hub.clone(), publish.clone());
            round("build", async move {
                let task = task_hub.begin("build", None);
                let outcome = match builder.build_pending(Utc::now()).await {
                    Ok(summary) => {
                        if !summary.built.is_empty() {
                            publish.request();
                        }
                        for name in &summary.built {
                            task.info(format!("built {name}"));
                        }
                        for failure in &summary.failed {
                            task.error(failure.clone());
                        }
                        for note in &summary.notes {
                            task.info(note.clone());
                        }
                        let left = match summary.deferred {
                            0 => String::new(),
                            n => format!(", {n} left for the next rounds"),
                        };
                        match (summary.built.len(), summary.failed.len()) {
                            (0, 0) if summary.deferred == 0 && summary.notes.is_empty() => Ok(None),
                            (built, 0) => Ok(Some(format!("{built} packages built{left}"))),
                            (built, failed) => {
                                Err(format!("{built} packages built, {failed} failed{left}"))
                            }
                        }
                    }
                    Err(e) => Err(format!("building packages failed: {e}")),
                };
                task.finish(outcome).await;
            })
            .await;
        }
    });
}

fn poll_summary(s: &PollSummary) -> String {
    format!(
        "{} changed, {} unchanged, {} failed, {} deferred (quota)",
        s.changed, s.unchanged, s.failed, s.deferred
    )
}

fn poll_outcome(outcome: &PollOutcome) -> String {
    match outcome {
        PollOutcome::Unchanged => "no new release".to_owned(),
        PollOutcome::Changed { releases } => format!("{releases} releases stored"),
        PollOutcome::Failed { message } => format!("failed: {message}"),
        PollOutcome::RateLimited { .. } => "deferred: forge quota exhausted".to_owned(),
    }
}

/// Run the indexing and publication loop until the process exits: every
/// `TICK` (failed headers come due for a retry, sources may have changed)
/// and whenever `trigger` fires. Each round indexes what is pending, then
/// republishes the shelf channels whose content changed.
///
/// Packages are built in a loop of their own, woken up with each round: a
/// long build never holds up the publication of other sources. A round
/// that built something fires `trigger`, to publish it.
///
/// The janitor runs in the indexing loop, at most every `JANITOR_EVERY`:
/// never alongside a publication, which may reuse a blob it would delete.
pub fn spawn_indexer(
    builder: Arc<Builder>,
    indexer: Arc<Indexer>,
    publisher: Arc<Publisher<SeaOrmRepository>>,
    janitor: Arc<crate::janitor::Janitor>,
    trigger: IndexTrigger,
    hub: TaskHub,
) {
    let wake_builds = Arc::new(Notify::new());
    spawn_builds(builder, wake_builds.clone(), trigger.clone(), hub.clone());
    tokio::spawn(async move {
        let mut janitor_due = tokio::time::Instant::now();
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = trigger.0.notified() => {}
            }
            wake_builds.notify_one();
            let (indexer, task_hub) = (indexer.clone(), hub.clone());
            round("indexing", async move {
                let task = task_hub.begin("index", None);
                let outcome = match indexer.index_all(Utc::now()).await {
                    Ok(summary) if summary.total() > 0 => Ok(Some(format!(
                        "{} headers indexed, {} failed",
                        summary.indexed, summary.failed
                    ))),
                    Ok(_) => Ok(None),
                    Err(e) => Err(format!("indexing failed: {e}")),
                };
                task.finish(outcome).await;
            })
            .await;
            let (publisher, task_hub) = (publisher.clone(), hub.clone());
            round("publication", async move {
                let task = task_hub.begin("publish", None);
                let outcome = publish_round(&publisher, &task).await;
                task.finish(outcome).await;
            })
            .await;
            if tokio::time::Instant::now() >= janitor_due {
                janitor_due = tokio::time::Instant::now() + JANITOR_EVERY;
                let (janitor, task_hub) = (janitor.clone(), hub.clone());
                round("janitor", async move {
                    let task = task_hub.begin("janitor", None);
                    let outcome = match janitor.run(Utc::now()).await {
                        Ok(s) if !s.warnings.is_empty() => {
                            for warning in &s.warnings {
                                task.warn(warning);
                            }
                            Ok(Some(janitor_summary(&s)))
                        }
                        Ok(s) if s != Default::default() => Ok(Some(janitor_summary(&s))),
                        Ok(_) => Ok(None),
                        Err(e) => Err(format!("janitor failed: {e}")),
                    };
                    task.finish(outcome).await;
                })
                .await;
            }
        }
    });
}

fn janitor_summary(s: &crate::janitor::JanitorSummary) -> String {
    let mut summary = format!(
        "{} cached files evicted ({} bytes), {} unfinished downloads removed, {} snapshots and {} blobs pruned, {} built packages, {} assets of removed releases, {} old tasks, {} old events and {} unneeded package headers deleted",
        s.evicted_files,
        s.evicted_bytes,
        s.orphans,
        s.snapshots.snapshots,
        s.snapshots.blobs,
        s.built,
        s.removed_assets,
        s.tasks,
        s.events,
        s.package_meta
    );
    if !s.warnings.is_empty() {
        summary.push_str(&format!(", {} warnings", s.warnings.len()));
    }
    summary
}

/// How often the janitor runs (and once at startup).
pub const JANITOR_EVERY: Duration = Duration::from_secs(3600);

/// How often the Sigstore trust root is refreshed with TUF (and once at
/// startup).
pub const TRUST_ROOT_EVERY: Duration = Duration::from_secs(24 * 3600);

/// Refresh the Sigstore trust root now, then every `TRUST_ROOT_EVERY`:
/// from TUF, else its verified cache, else the current root is kept.
pub fn spawn_trust_root_refresh(trust_root: Arc<shelf_signing::sigstore::TrustRoot>) {
    use shelf_signing::sigstore::RootSource;
    tokio::spawn(async move {
        let mut every = tokio::time::interval(TRUST_ROOT_EVERY);
        loop {
            every.tick().await;
            match trust_root.refresh().await {
                RootSource::Tuf => log::info!("Sigstore trust root refreshed with TUF"),
                RootSource::TufCache => log::info!("Sigstore trust root read from the TUF cache"),
                RootSource::Embedded => {}
            }
        }
    });
}

/// One publication round, as the worker runs it.
pub async fn publish_round(
    publisher: &Publisher<SeaOrmRepository>,
    task: &TaskHandle,
) -> Result<Option<String>, String> {
    // Read before publishing: a source made private meanwhile waits for
    // the next round.
    let private = publisher
        .repo()
        .sources_pending_republish()
        .await
        .unwrap_or_else(|e| {
            log::error!("looking for sources made private: {e}");
            Vec::new()
        });
    let outcomes = publisher
        .publish_all(Utc::now())
        .await
        .map_err(|e| format!("publication failed: {e}"))?;
    if !private.is_empty() {
        crate::visibility::settle_private_sources(publisher.repo(), &private, &outcomes).await;
    }
    let (mut published, mut resigned, mut failed) = (0, 0, 0);
    for (shelf, channel, outcome) in outcomes {
        let name = format!(
            "{}/{} {}",
            shelf.format.as_str(),
            shelf.slug,
            channel.as_str()
        );
        match outcome {
            Ok(PublishOutcome::Published {
                packages,
                duplicates,
            }) => {
                published += 1;
                task.info(format!("published {name}: {packages} packages"));
                for d in duplicates {
                    task.warn(format!(
                        "{name}: {} is published by {}: clients get only one of them",
                        d.package,
                        d.sources.join(", ")
                    ));
                }
            }
            Ok(PublishOutcome::Waiting {
                pending,
                resigned: again,
            }) => {
                log::debug!("{name} waits for {pending} headers");
                if again {
                    resigned += 1;
                    task.info(format!(
                        "signed {name} again, waiting for {pending} headers"
                    ));
                }
            }
            Ok(PublishOutcome::Resigned) => {
                resigned += 1;
                task.info(format!("signed {name} again"));
            }
            Ok(PublishOutcome::Unchanged | PublishOutcome::Unsupported) => {}
            Err(e) => {
                failed += 1;
                task.error(format!("publishing {name} failed: {e}"));
            }
        }
    }
    match publisher.refresh_environments(Utc::now()).await {
        Ok(outcomes) => {
            for (shelf, env, outcome) in outcomes {
                let name = format!("{}/{} {}", shelf.format.as_str(), shelf.slug, env.name);
                match outcome {
                    Ok(true) => {
                        resigned += 1;
                        task.info(format!("signed {name} again"));
                    }
                    Ok(false) => {}
                    Err(e) => {
                        failed += 1;
                        task.error(format!("signing {name} again failed: {e}"));
                    }
                }
            }
        }
        Err(e) => {
            failed += 1;
            task.error(format!("signing the environments again failed: {e}"));
        }
    }
    Ok((published + resigned + failed > 0).then(|| {
        if resigned == 0 {
            format!("{published} channels published, {failed} failed")
        } else {
            format!("{published} channels published, {resigned} signed again, {failed} failed")
        }
    }))
}
