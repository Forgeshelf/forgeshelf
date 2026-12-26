use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use shelf_core::repository::SourceRepository;
use shelf_core::source::{PollRecord, Source};
use shelf_forge::{Changed, Forge, ForgeError, ForgeRelease, ForgeSet, RepoRef};
use tokio::sync::Mutex;
use uuid::Uuid;

/// The longest a forge's reset time can pause its polling: forge quotas
/// reset within the hour, and a bogus far-future value must not stop
/// polling until a restart.
pub const MAX_PAUSE: chrono::Duration = chrono::Duration::hours(1);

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

/// Polls the sources of the configured forges, each source on its own.
pub struct Poller {
    repo: Arc<dyn SourceRepository>,
    forges: Arc<ForgeSet>,
    sink: Arc<dyn ReleaseSink>,
    /// Stop polling a forge when its remaining quota drops to this, until
    /// it resets.
    quota_reserve: u32,
    /// Per forge: polling paused until then (quota).
    paused_until: Mutex<HashMap<Uuid, DateTime<Utc>>>,
}

impl Poller {
    /// The sources of one forge.
    pub fn new(
        repo: Arc<dyn SourceRepository>,
        forge: Arc<dyn Forge>,
        forge_id: Uuid,
        sink: Arc<dyn ReleaseSink>,
    ) -> Self {
        Self::with_forges(
            repo,
            Arc::new(ForgeSet::single(forge_id, "forge", forge)),
            sink,
        )
    }

    /// The sources of every forge of `forges`.
    pub fn with_forges(
        repo: Arc<dyn SourceRepository>,
        forges: Arc<ForgeSet>,
        sink: Arc<dyn ReleaseSink>,
    ) -> Self {
        Self {
            repo,
            forges,
            sink,
            quota_reserve: 5,
            paused_until: Mutex::new(HashMap::new()),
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
            .filter(|s| self.forges.get(s.forge_id).is_some() && s.is_due(now))
            .collect();
        due.sort_by_key(|s| s.last_polled_at);

        // A forge out of quota defers its own sources, not the others'.
        let mut summary = PollSummary::default();
        for source in &due {
            match self.poll(source, now).await {
                PollOutcome::Unchanged => summary.unchanged += 1,
                PollOutcome::Changed { .. } => summary.changed += 1,
                PollOutcome::Failed { .. } => summary.failed += 1,
                PollOutcome::RateLimited { .. } => summary.deferred += 1,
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
        if !source.enabled || self.forges.get(source.forge_id).is_none() {
            return Err(format!(
                "source {id} is disabled or on a forge not configured"
            ));
        }
        Ok(self.poll(&source, now).await)
    }

    async fn poll(&self, source: &Source, now: DateTime<Utc>) -> PollOutcome {
        if let Some(until) = self
            .paused_until
            .lock()
            .await
            .get(&source.forge_id)
            .copied()
            && until > now
        {
            return PollOutcome::RateLimited { until };
        }
        let Some(forge) = self.forges.get(source.forge_id) else {
            return PollOutcome::Failed {
                message: "the source's forge is not configured".into(),
            };
        };

        let repo_ref = RepoRef::new(&source.owner, &source.repo);
        let result = forge
            .client
            .list_releases(&repo_ref, source.etag.as_deref(), source.release_limit())
            .await;

        let (outcome, record) = match result {
            Ok(list) => {
                if let Some(rate) = list.rate_limit
                    && rate.remaining <= self.quota_reserve
                {
                    let until = rate.reset_at.min(now + MAX_PAUSE);
                    log::warn!(
                        "{} quota low ({} left): polling paused until {until}",
                        forge.name,
                        rate.remaining,
                    );
                    self.paused_until
                        .lock()
                        .await
                        .insert(source.forge_id, until);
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
                let until = reset_at.min(now + MAX_PAUSE);
                log::warn!(
                    "{} rate limit hit: polling paused until {until}",
                    forge.name
                );
                self.paused_until
                    .lock()
                    .await
                    .insert(source.forge_id, until);
                // Not the source's fault: leave it due for after the reset.
                return PollOutcome::RateLimited { until };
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
