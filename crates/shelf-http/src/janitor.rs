//! The janitor: keeps the binary cache within its limits, drops the
//! snapshots (and their blobs) clients no longer need, then the packages
//! built from recipes that no source publishes and the assets of releases
//! gone from the forge, once no kept snapshot lists them (in the index of
//! any format). It also bounds the history: old tasks and events, and the
//! parsed headers nothing needs any more.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, Utc};
use shelf_core::cache::CachePolicy;
use shelf_core::repository::{
    EventRepository, PackageMetaRepository, ReleaseRepository, SnapshotRepository, TaskRepository,
};
use shelf_core::snapshot::{KEPT_SNAPSHOTS, PruneSummary};
use shelf_sync::Builder;

use crate::cache::{CacheError, PackageCache};

/// What one round removed, and what it could not do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JanitorSummary {
    pub evicted_files: u64,
    pub evicted_bytes: u64,
    /// Blobs of downloads cut short, deleted.
    pub orphans: u64,
    pub snapshots: PruneSummary,
    /// Finished tasks older than `TASK_RETENTION_DAYS`, deleted.
    pub tasks: u64,
    /// Built packages deleted.
    pub built: u64,
    /// Assets of releases gone from the forge deleted.
    pub removed_assets: u64,
    /// Events older than `EVENT_RETENTION_DAYS`, deleted.
    pub events: u64,
    /// Parsed headers of an old parser version or of bytes no asset has,
    /// deleted.
    pub package_meta: u64,
    /// Steps skipped, for the task's log.
    pub warnings: Vec<String>,
}

/// A blob no cache entry names is an orphan once this old: a download in
/// flight in another process sharing the store is younger.
pub const ORPHAN_AGE_HOURS: i64 = 24;

/// A release gone from the forge keeps its assets at least this long: a
/// publication that started while it was there may still list them.
pub const REMOVED_GRACE_HOURS: i64 = 24;

/// Days the task history is kept.
pub const TASK_RETENTION_DAYS: i64 = 7;

/// Days events are kept: the longest period the activity summary covers.
pub const EVENT_RETENTION_DAYS: i64 = 365;

/// A parsed header nothing needs is kept this long after its last write:
/// the asset a build or an indexing round is recording may not be stored
/// yet.
pub const META_GRACE_HOURS: i64 = 24;

/// The repositories the janitor prunes the history of.
pub struct History {
    pub events: Arc<dyn EventRepository>,
    pub package_meta: Arc<dyn PackageMetaRepository>,
}

pub struct Janitor {
    cache: Arc<PackageCache>,
    snapshots: Arc<dyn SnapshotRepository>,
    releases: Arc<dyn ReleaseRepository>,
    tasks: Arc<dyn TaskRepository>,
    policy: CachePolicy,
    builder: Option<Arc<Builder>>,
    history: Option<History>,
    /// A store that cannot list fails the sweep every round: reported once.
    sweep_reported: AtomicBool,
}

impl Janitor {
    /// The SHA-256 of every package a kept snapshot or environment lists,
    /// in any format's index, read one blob at a time; the index that
    /// cannot be read otherwise.
    async fn listed(&self) -> Result<Result<HashSet<String>, String>, CacheError> {
        let suffixes = shelf_formats::index_suffixes();
        let suffixes: Vec<&str> = suffixes.iter().map(String::as_str).collect();
        let mut listed = HashSet::new();
        for (path, sha) in self.snapshots.listed_files(None, &suffixes).await? {
            let hashes = self
                .snapshots
                .blob(&sha)
                .await?
                .and_then(|bytes| shelf_formats::listed_hashes(&path, &bytes));
            match hashes {
                Some(hashes) => listed.extend(hashes),
                None => return Ok(Err(format!("index {path} (blob {sha}) cannot be read"))),
            }
        }
        Ok(Ok(listed))
    }

    pub fn new(
        cache: Arc<PackageCache>,
        snapshots: Arc<dyn SnapshotRepository>,
        releases: Arc<dyn ReleaseRepository>,
        tasks: Arc<dyn TaskRepository>,
        policy: CachePolicy,
    ) -> Self {
        Self {
            cache,
            snapshots,
            releases,
            tasks,
            policy,
            builder: None,
            history: None,
            sweep_reported: AtomicBool::new(false),
        }
    }

    /// Also delete old events and the parsed headers nothing needs.
    pub fn with_history(mut self, history: History) -> Self {
        self.history = Some(history);
        self
    }

    /// Also delete the built packages nothing serves any more.
    pub fn with_builder(mut self, builder: Arc<Builder>) -> Self {
        self.builder = Some(builder);
        self
    }

    /// One round. Pruning snapshots waits for publications in flight (a lock
    /// they share), so a blob one reuses never goes.
    pub async fn run(&self, now: DateTime<Utc>) -> Result<JanitorSummary, CacheError> {
        let mut warnings = Vec::new();
        let (evicted_files, evicted_bytes) = self.cache.evict(&self.policy, now).await?;
        // A store that cannot list (an S3 policy without s3:ListBucket)
        // must not stop the rest of the round.
        let orphans = match self
            .cache
            .sweep(now - chrono::Duration::hours(ORPHAN_AGE_HOURS))
            .await
        {
            Ok(orphans) => {
                self.sweep_reported.store(false, Ordering::Relaxed);
                orphans
            }
            Err(e) => {
                let warning = format!("sweeping unfinished downloads skipped: {e}");
                if self.sweep_reported.swap(true, Ordering::Relaxed) {
                    log::warn!("janitor: {warning}");
                } else {
                    warnings.push(warning);
                }
                0
            }
        };
        let snapshots = self.snapshots.prune_snapshots(KEPT_SNAPSHOTS).await?;
        // After the snapshots: those just pruned no longer hold anything.
        let (built, removed_assets) = match self.listed().await? {
            Ok(listed) => {
                let built = match &self.builder {
                    Some(builder) => {
                        let pruned = builder.prune(&listed).await.map_err(CacheError::Build)?;
                        for name in &pruned.deleted {
                            log::info!("deleted built package {name}: nothing serves it any more");
                        }
                        pruned.deleted.len() as u64
                    }
                    None => 0,
                };
                let removed_before = now - chrono::Duration::hours(REMOVED_GRACE_HOURS);
                let removed = self
                    .releases
                    .prune_removed_assets(&listed, removed_before)
                    .await?;
                (built, removed)
            }
            Err(unreadable) => {
                warnings.push(format!(
                    "{unreadable}: no built package or asset of a removed release deleted"
                ));
                (0, 0)
            }
        };
        let tasks = self
            .tasks
            .prune_tasks(now - chrono::Duration::days(TASK_RETENTION_DAYS))
            .await?;
        let (events, package_meta) = match &self.history {
            Some(history) => (
                history
                    .events
                    .prune_events(now - chrono::Duration::days(EVENT_RETENTION_DAYS))
                    .await?,
                history
                    .package_meta
                    .prune_package_meta(
                        &shelf_formats::parser_versions(),
                        now - chrono::Duration::hours(META_GRACE_HOURS),
                    )
                    .await?,
            ),
            None => (0, 0),
        };
        Ok(JanitorSummary {
            evicted_files,
            evicted_bytes,
            orphans,
            snapshots,
            tasks,
            built,
            removed_assets,
            events,
            package_meta,
            warnings,
        })
    }
}
