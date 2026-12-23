//! The janitor: keeps the binary cache within its limits, drops the
//! snapshots (and their blobs) clients no longer need, then the packages
//! built from recipes that no source publishes and no kept snapshot lists
//! (in the index of any format).

use std::collections::HashSet;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use shelf_core::cache::CachePolicy;
use shelf_core::repository::{SnapshotRepository, TaskRepository};
use shelf_core::snapshot::{KEPT_SNAPSHOTS, PruneSummary};
use shelf_sync::Builder;

use crate::cache::{CacheError, PackageCache};

/// What one round removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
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
}

/// A blob no cache entry names is an orphan once this old: a download in
/// flight in another process sharing the store is younger.
pub const ORPHAN_AGE_HOURS: i64 = 24;

/// Days the task history is kept.
pub const TASK_RETENTION_DAYS: i64 = 7;

pub struct Janitor {
    cache: Arc<PackageCache>,
    snapshots: Arc<dyn SnapshotRepository>,
    tasks: Arc<dyn TaskRepository>,
    policy: CachePolicy,
    builder: Option<Arc<Builder>>,
}

/// A file suffix of each format's index, and how to read the SHA-256 of
/// the packages it lists.
type Index = (String, fn(&[u8]) -> Option<Vec<String>>);

impl Janitor {
    /// The SHA-256 of every package a kept snapshot or environment lists,
    /// in any format; None when an index cannot be read.
    async fn listed(&self) -> Result<Option<HashSet<String>>, CacheError> {
        let indexes: [Index; 4] = [
            ("/Packages".into(), |file| {
                Some(
                    shelf_formats::apt::listed_hashes(file)
                        .map(str::to_owned)
                        .collect(),
                )
            }),
            (
                "-primary.xml.gz".into(),
                shelf_formats::rpm_repo::listed_hashes,
            ),
            (
                format!("/{}.db", shelf_formats::arch::REPO),
                shelf_formats::arch::listed_hashes,
            ),
            (
                "/packages.json".into(),
                shelf_formats::alpine::listed_hashes,
            ),
        ];
        let mut listed = HashSet::new();
        for (suffix, read) in indexes {
            for file in self.snapshots.listed_files(&suffix).await? {
                match read(&file) {
                    Some(hashes) => listed.extend(hashes),
                    None => return Ok(None),
                }
            }
        }
        Ok(Some(listed))
    }

    pub fn new(
        cache: Arc<PackageCache>,
        snapshots: Arc<dyn SnapshotRepository>,
        tasks: Arc<dyn TaskRepository>,
        policy: CachePolicy,
    ) -> Self {
        Self {
            cache,
            snapshots,
            tasks,
            policy,
            builder: None,
        }
    }

    /// Also delete the built packages nothing serves any more.
    pub fn with_builder(mut self, builder: Arc<Builder>) -> Self {
        self.builder = Some(builder);
        self
    }

    /// One round. Run it where snapshots are published, never alongside a
    /// publication: a blob an ongoing publication reuses must not go.
    pub async fn run(&self, now: DateTime<Utc>) -> Result<JanitorSummary, CacheError> {
        let (evicted_files, evicted_bytes) = self.cache.evict(&self.policy, now).await?;
        // A store that cannot list (an S3 policy without s3:ListBucket)
        // must not stop the rest of the round.
        let orphans = match self
            .cache
            .sweep(now - chrono::Duration::hours(ORPHAN_AGE_HOURS))
            .await
        {
            Ok(orphans) => orphans,
            Err(e) => {
                log::warn!("sweeping unfinished downloads skipped: {e}");
                0
            }
        };
        let snapshots = self.snapshots.prune_snapshots(KEPT_SNAPSHOTS).await?;
        // After the snapshots: those just pruned no longer hold anything.
        let built = match &self.builder {
            Some(builder) => match self.listed().await? {
                Some(listed) => {
                    let pruned = builder.prune(&listed).await.map_err(CacheError::Build)?;
                    for name in &pruned.deleted {
                        log::info!("deleted built package {name}: nothing serves it any more");
                    }
                    pruned.deleted.len() as u64
                }
                None => {
                    log::warn!("a snapshot index cannot be read: no built package deleted");
                    0
                }
            },
            None => 0,
        };
        let tasks = self
            .tasks
            .prune_tasks(now - chrono::Duration::days(TASK_RETENTION_DAYS))
            .await?;
        Ok(JanitorSummary {
            evicted_files,
            evicted_bytes,
            orphans,
            snapshots,
            tasks,
            built,
        })
    }
}
