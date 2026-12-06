//! The janitor: keeps the binary cache within its limits and drops the
//! snapshots (and their blobs) clients no longer need.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use shelf_core::cache::CachePolicy;
use shelf_core::repository::{SnapshotRepository, TaskRepository};
use shelf_core::snapshot::{KEPT_SNAPSHOTS, PruneSummary};

use crate::cache::{CacheError, PackageCache};

/// What one round removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JanitorSummary {
    pub evicted_files: u64,
    pub evicted_bytes: u64,
    pub snapshots: PruneSummary,
    /// Finished tasks older than `TASK_RETENTION_DAYS`, deleted.
    pub tasks: u64,
}

/// Days the task history is kept.
pub const TASK_RETENTION_DAYS: i64 = 7;

pub struct Janitor {
    cache: Arc<PackageCache>,
    snapshots: Arc<dyn SnapshotRepository>,
    tasks: Arc<dyn TaskRepository>,
    policy: CachePolicy,
}

impl Janitor {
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
        }
    }

    /// One round. Run it where snapshots are published, never alongside a
    /// publication: a blob an ongoing publication reuses must not go.
    pub async fn run(&self, now: DateTime<Utc>) -> Result<JanitorSummary, CacheError> {
        let (evicted_files, evicted_bytes) = self.cache.evict(&self.policy, now).await?;
        let snapshots = self.snapshots.prune_snapshots(KEPT_SNAPSHOTS).await?;
        let tasks = self
            .tasks
            .prune_tasks(now - chrono::Duration::days(TASK_RETENTION_DAYS))
            .await?;
        Ok(JanitorSummary {
            evicted_files,
            evicted_bytes,
            snapshots,
            tasks,
        })
    }
}
