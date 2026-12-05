use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use shelf_core::repository::SourceRepository;
use shelf_core::source::{PollRecord, Source};
use shelf_forge::{Changed, Forge, ForgeError, ForgeRelease, RepoRef};
use tokio::sync::Mutex;
use uuid::Uuid;

/// Stores a new release list of a source (task 1.4).
#[async_trait]
pub trait ReleaseSink: Send + Sync {
    /// Called with every published release returned by the forge, newest
    /// first. An error keeps the previous ETag, so the next poll fetches the
    /// list again.
    async fn store(&self, source: &Source, releases: Vec<ForgeRelease>) -> Result<(), String>;
}

/// What a single poll did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollOutcome {
    Unchanged,
    Changed {
        releases: usize,
    },
    Failed {
        message: String,
    },
    /// The forge quota is exhausted: nothing was requested.
    RateLimited {
        until: DateTime<Utc>,
    },
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PollSummary {
    pub unchanged: usize,
    pub changed: usize,
    pub failed: usize,
    /// Due sources left for later because of the forge quota.
    pub deferred: usize,
}

/// Polls the sources of one forge.
pub struct Poller {
    repo: Arc<dyn SourceRepository>,
    forge: Arc<dyn Forge>,
    forge_id: Uuid,
    sink: Arc<dyn ReleaseSink>,
    /// Stop polling when the remaining quota drops to this, until it resets.
    quota_reserve: u32,
    paused_until: Mutex<Option<DateTime<Utc>>>,
}

impl Poller {
    pub fn new(
        repo: Arc<dyn SourceRepository>,
        forge: Arc<dyn Forge>,
        forge_id: Uuid,
        sink: Arc<dyn ReleaseSink>,
    ) -> Self {
        Self {
            repo,
            forge,
            forge_id,
            sink,
            quota_reserve: 5,
            paused_until: Mutex::new(None),
        }
    }

    /// Keep this many requests of the forge quota unused (default 5).
    pub fn with_quota_reserve(mut self, reserve: u32) -> Self {
        self.quota_reserve = reserve;
        self
    }

    /// Poll every enabled source of this forge that is due at `now`, the
    /// least recently polled first.
    pub async fn poll_due(&self, now: DateTime<Utc>) -> Result<PollSummary, String> {
        let mut due: Vec<Source> = self
            .repo
            .list_sources()
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|s| s.forge_id == self.forge_id && s.is_due(now))
            .collect();
        due.sort_by_key(|s| s.last_polled_at);

        let mut summary = PollSummary::default();
        for (index, source) in due.iter().enumerate() {
            match self.poll(source, now).await {
                PollOutcome::Unchanged => summary.unchanged += 1,
                PollOutcome::Changed { .. } => summary.changed += 1,
                PollOutcome::Failed { .. } => summary.failed += 1,
                PollOutcome::RateLimited { .. } => {
                    summary.deferred += due.len() - index;
                    break;
                }
            }
        }
        Ok(summary)
    }

    /// Poll one source now, due or not (e.g. right after it was created).
    pub async fn poll_now(&self, id: Uuid, now: DateTime<Utc>) -> Result<PollOutcome, String> {
        let source = self
            .repo
            .find_source(id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("source {id} not found"))?;
        if !source.enabled || source.forge_id != self.forge_id {
            return Err(format!("source {id} is disabled or on another forge"));
        }
        Ok(self.poll(&source, now).await)
    }

    async fn poll(&self, source: &Source, now: DateTime<Utc>) -> PollOutcome {
        if let Some(until) = *self.paused_until.lock().await
            && until > now
        {
            return PollOutcome::RateLimited { until };
        }

        let repo_ref = RepoRef::new(&source.owner, &source.repo);
        let result = self
            .forge
            .list_releases(&repo_ref, source.etag.as_deref(), source.release_limit())
            .await;

        let (outcome, record) = match result {
            Ok(list) => {
                if let Some(rate) = list.rate_limit
                    && rate.remaining <= self.quota_reserve
                {
                    log::warn!(
                        "forge quota low ({} left): polling paused until {}",
                        rate.remaining,
                        rate.reset_at
                    );
                    *self.paused_until.lock().await = Some(rate.reset_at);
                }
                match list.releases {
                    Changed::NotModified => (PollOutcome::Unchanged, PollRecord::Unchanged),
                    Changed::Modified { value, etag } => {
                        let count = value.len();
                        match self.sink.store(source, value).await {
                            Ok(()) => (
                                PollOutcome::Changed { releases: count },
                                PollRecord::Changed { etag },
                            ),
                            Err(message) => failed(format!("storing releases failed: {message}")),
                        }
                    }
                }
            }
            Err(ForgeError::RateLimited { reset_at }) => {
                log::warn!("forge rate limit hit: polling paused until {reset_at}");
                *self.paused_until.lock().await = Some(reset_at);
                // Not the source's fault: leave it due for after the reset.
                return PollOutcome::RateLimited { until: reset_at };
            }
            Err(err) => failed(err.to_string()),
        };

        if let Err(e) = self.repo.record_poll(source.id, now, record).await {
            log::error!("recording the poll of {repo_ref} failed: {e}");
        }
        match &outcome {
            PollOutcome::Failed { message } => log::warn!("poll of {repo_ref} failed: {message}"),
            PollOutcome::Changed { releases } => {
                log::info!("poll of {repo_ref}: {releases} releases");
            }
            _ => log::debug!("poll of {repo_ref}: unchanged"),
        }
        outcome
    }
}

fn failed(message: String) -> (PollOutcome, PollRecord) {
    (
        PollOutcome::Failed {
            message: message.clone(),
        },
        PollRecord::Failed { message },
    )
}
