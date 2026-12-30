//! Header indexing: parses the packages of new releases by ranged reads
//! and stores the result in `package_meta`, a few at a time.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use shelf_core::package::{IndexJob, ParserVersions};
use shelf_core::repository::{PackageMetaRepository, PersistenceError};
use shelf_forge::{Forge, RepoRef, SourceOrigin};
use tokio::task::JoinSet;

/// Headers parsed at the same time.
pub const DEFAULT_CONCURRENCY: usize = 4;
/// Jobs fetched per round.
pub const DEFAULT_BATCH: u64 = 32;

/// What one round did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexSummary {
    pub indexed: usize,
    pub failed: usize,
}

impl IndexSummary {
    pub fn total(&self) -> usize {
        self.indexed + self.failed
    }
}

pub struct Indexer {
    repo: Arc<dyn PackageMetaRepository>,
    forge: Arc<dyn Forge>,
    versions: ParserVersions,
    concurrency: usize,
    batch: u64,
}

impl Indexer {
    pub fn new(repo: Arc<dyn PackageMetaRepository>, forge: Arc<dyn Forge>) -> Self {
        Self {
            repo,
            forge,
            versions: shelf_formats::parser_versions(),
            concurrency: DEFAULT_CONCURRENCY,
            batch: DEFAULT_BATCH,
        }
    }

    pub fn with_limits(mut self, concurrency: usize, batch: u64) -> Self {
        self.concurrency = concurrency.max(1);
        self.batch = batch.max(1);
        self
    }

    /// One round: parse up to one batch of pending headers. Returns the
    /// summary; a full batch means more may be pending.
    pub async fn index_pending(
        &self,
        now: DateTime<Utc>,
    ) -> Result<IndexSummary, PersistenceError> {
        let jobs = self
            .repo
            .pending_index_jobs(&self.versions, now, self.batch)
            .await?;
        let mut summary = IndexSummary::default();
        let mut running = JoinSet::new();
        for job in jobs {
            while running.len() >= self.concurrency {
                count(&mut summary, running.join_next().await);
            }
            running.spawn(index_one(self.repo.clone(), self.forge.clone(), job));
        }
        while let Some(done) = running.join_next().await {
            count(&mut summary, Some(done));
        }
        Ok(summary)
    }

    /// Rounds until nothing is pending, or a round makes no progress.
    pub async fn index_all(&self, now: DateTime<Utc>) -> Result<IndexSummary, PersistenceError> {
        let mut total = IndexSummary::default();
        loop {
            let round = self.index_pending(now).await?;
            total.indexed += round.indexed;
            total.failed += round.failed;
            // A round without any success would only repeat itself (the
            // store is failing): leave it to the next tick.
            if (round.total() as u64) < self.batch || round.indexed == 0 {
                return Ok(total);
            }
        }
    }
}

fn count(summary: &mut IndexSummary, done: Option<Result<bool, tokio::task::JoinError>>) {
    match done {
        Some(Ok(true)) => summary.indexed += 1,
        Some(Ok(false)) => summary.failed += 1,
        Some(Err(e)) => {
            log::error!("indexing task failed: {e}");
            summary.failed += 1;
        }
        None => {}
    }
}

/// Parses one header and records the outcome. Returns whether it parsed.
async fn index_one(
    repo: Arc<dyn PackageMetaRepository>,
    forge: Arc<dyn Forge>,
    job: IndexJob,
) -> bool {
    let origin = SourceOrigin {
        forge_id: job.forge_id,
        repo: RepoRef::new(&job.owner, &job.repo),
    };
    let (outcome, requests) = shelf_formats::parse_package(
        job.key.format,
        forge.range_reader(&origin, &job.download_url),
        job.size,
    )
    .await;
    let stored = match outcome {
        Ok(meta) => {
            log::debug!(
                "indexed {} ({} {} {}) in {} request(s)",
                job.key,
                meta.summary.name,
                meta.summary.version,
                meta.summary.arch,
                requests
            );
            match repo.store_indexed_meta(&job, meta).await {
                Ok(true) => Ok(true),
                Ok(false) => {
                    log::debug!("{} dropped: its source points elsewhere now", job.key);
                    Ok(false)
                }
                // Record why instead of leaving the header pending for ever
                // (retried later, like a network error).
                Err(e) => {
                    log::error!("storing the header of {} failed: {e}", job.key);
                    repo.record_index_failure(
                        &job.key,
                        &format!("storing the header failed: {e}"),
                        true,
                        Utc::now(),
                    )
                    .await
                    .map(|()| false)
                }
            }
        }
        Err(e) => {
            log::warn!("indexing {} failed: {e}", job.key);
            repo.record_index_failure(&job.key, &e.to_string(), e.is_transient(), Utc::now())
                .await
                .map(|()| false)
        }
    };
    stored.unwrap_or_else(|e| {
        log::error!("storing the index of {} failed: {e}", job.key);
        false
    })
}
