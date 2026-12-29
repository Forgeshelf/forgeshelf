//! Poller against a scripted forge and a real (in-memory SQLite) repository.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{Duration, TimeZone, Utc};
use shelf_core::model::{ForgeKind, PackageFormat};
use shelf_core::range::RangeReader;
use shelf_core::repository::{ForgeRepository, SourceRepository};
use shelf_core::source::{SelectionRules, Source, SourceInput};
use shelf_forge::{Changed, Forge, ForgeError, ForgeRelease, RateLimit, ReleaseList, RepoRef};
use shelf_persistence::{SeaOrmRepository, connect, run_migrations};
use shelf_sync::{PollOutcome, PollSummary, Poller, ReleaseSink};
use uuid::Uuid;

#[derive(Default)]
struct ScriptedForge {
    responses: Mutex<VecDeque<Result<ReleaseList, ForgeError>>>,
    /// (repo, etag, limit) of every call.
    calls: Mutex<Vec<(String, Option<String>, usize)>>,
}

impl ScriptedForge {
    fn push(&self, r: Result<ReleaseList, ForgeError>) {
        self.responses.lock().unwrap().push_back(r);
    }
    fn calls(&self) -> Vec<(String, Option<String>, usize)> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl Forge for ScriptedForge {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Github
    }
    async fn list_releases(
        &self,
        repo: &RepoRef,
        etag: Option<&str>,
        max: usize,
    ) -> Result<ReleaseList, ForgeError> {
        self.calls
            .lock()
            .unwrap()
            .push((repo.to_string(), etag.map(str::to_owned), max));
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected forge call")
    }
    async fn download(
        &self,
        _: &shelf_forge::SourceOrigin,
        _url: &str,
    ) -> Result<shelf_forge::Download, ForgeError> {
        unimplemented!("not downloaded in these tests")
    }
    fn range_reader(
        &self,
        _: &shelf_forge::SourceOrigin,
        _download_url: &str,
    ) -> Box<dyn RangeReader> {
        unimplemented!("the poller never reads assets")
    }
}

#[derive(Default)]
struct RecordingSink {
    stored: Mutex<Vec<(String, usize)>>,
    fail: bool,
}

#[async_trait]
impl ReleaseSink for RecordingSink {
    async fn store(&self, source: &Source, releases: Vec<ForgeRelease>) -> Result<(), String> {
        if self.fail {
            return Err("disk full".into());
        }
        self.stored
            .lock()
            .unwrap()
            .push((source.repo.clone(), releases.len()));
        Ok(())
    }
}

fn release(id: &str) -> ForgeRelease {
    ForgeRelease {
        id: id.into(),
        tag: format!("v{id}"),
        name: None,
        prerelease: false,
        published_at: Utc::now(),
        assets: vec![],
        url: None,
    }
}

fn modified(n: usize, etag: &str, remaining: u32) -> Result<ReleaseList, ForgeError> {
    Ok(ReleaseList {
        releases: Changed::Modified {
            value: (0..n).map(|i| release(&i.to_string())).collect(),
            etag: Some(etag.into()),
        },
        rate_limit: Some(RateLimit {
            remaining,
            reset_at: Utc.timestamp_opt(1_900_000_000, 0).unwrap(),
        }),
    })
}

fn not_modified() -> Result<ReleaseList, ForgeError> {
    Ok(ReleaseList {
        releases: Changed::NotModified,
        rate_limit: None,
    })
}

struct Fixture {
    repo: SeaOrmRepository,
    forge: Arc<ScriptedForge>,
    sink: Arc<RecordingSink>,
    poller: Poller,
}

async fn fixture(failing_sink: bool) -> Fixture {
    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    let repo = SeaOrmRepository::new(conn);
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let forge = Arc::new(ScriptedForge::default());
    let sink = Arc::new(RecordingSink {
        fail: failing_sink,
        ..Default::default()
    });
    let poller = Poller::new(
        Arc::new(repo.clone()),
        forge.clone(),
        github.id,
        sink.clone(),
    );
    Fixture {
        repo,
        forge,
        sink,
        poller,
    }
}

async fn add_source(f: &Fixture, repo: &str, enabled: bool) -> Uuid {
    let github = f.repo.find_forge(ForgeKind::Github).await.unwrap();
    f.repo
        .create_source(
            github.id,
            SourceInput {
                owner: "o".into(),
                repo: repo.into(),
                enabled,
                private: false,
                rules: SelectionRules {
                    formats: vec![PackageFormat::Deb],
                    architectures: vec![],
                    include_pattern: None,
                    exclude_pattern: None,
                    keep_releases: Some(10),
                    include_prereleases: false,
                },
                poll_interval_secs: 3600,
            },
        )
        .await
        .unwrap()
        .id
}

#[tokio::test]
async fn polls_due_sources_then_reuses_the_etag() {
    let f = fixture(false).await;
    let id = add_source(&f, "a", true).await;
    add_source(&f, "off", false).await;
    let now = Utc::now();

    f.forge.push(modified(3, "e1", 4000));
    let summary = f.poller.poll_due(now).await.unwrap();
    assert_eq!(
        summary,
        PollSummary {
            changed: 1,
            ..Default::default()
        }
    );
    assert_eq!(f.sink.stored.lock().unwrap().clone(), [("a".to_owned(), 3)]);
    assert_eq!(f.forge.calls(), [("o/a".to_owned(), None, 10)]);

    // Not due again within the interval: no forge call.
    let summary = f
        .poller
        .poll_due(now + Duration::minutes(30))
        .await
        .unwrap();
    assert_eq!(summary, PollSummary::default());

    // Due again: the stored ETag is sent, the forge answers 304.
    f.forge.push(not_modified());
    let later = now + Duration::hours(1);
    let summary = f.poller.poll_due(later).await.unwrap();
    assert_eq!(summary.unchanged, 1);
    assert_eq!(f.forge.calls()[1].1.as_deref(), Some("e1"));
    let source = f.repo.find_source(id).await.unwrap().unwrap();
    assert_eq!(
        source.last_polled_at.map(|t| t.timestamp()),
        Some(later.timestamp())
    );
}

#[tokio::test]
async fn failures_are_recorded_and_cleared() {
    let f = fixture(false).await;
    let id = add_source(&f, "gone", true).await;
    let now = Utc::now();

    f.forge.push(Err(ForgeError::NotFound));
    assert_eq!(f.poller.poll_due(now).await.unwrap().failed, 1);
    let source = f.repo.find_source(id).await.unwrap().unwrap();
    assert_eq!(
        source.last_error.as_deref(),
        Some("repository not found or not accessible")
    );

    f.forge.push(modified(1, "e1", 4000));
    let outcome = f.poller.poll_now(id, now).await.unwrap();
    assert_eq!(outcome, PollOutcome::Changed { releases: 1 });
    let source = f.repo.find_source(id).await.unwrap().unwrap();
    assert_eq!(source.last_error, None);
    assert_eq!(source.etag.as_deref(), Some("e1"));
}

#[tokio::test]
async fn a_failing_sink_keeps_the_previous_etag() {
    let f = fixture(true).await;
    let id = add_source(&f, "a", true).await;
    f.forge.push(modified(2, "new-etag", 4000));

    let outcome = f.poller.poll_now(id, Utc::now()).await.unwrap();
    assert!(
        matches!(outcome, PollOutcome::Failed { ref message } if message.contains("disk full"))
    );
    let source = f.repo.find_source(id).await.unwrap().unwrap();
    assert_eq!(source.etag, None, "the list will be fetched again");
}

#[tokio::test]
async fn an_exhausted_quota_pauses_polling_until_reset() {
    let f = fixture(false).await;
    let a = add_source(&f, "a", true).await;
    add_source(&f, "b", true).await;
    add_source(&f, "c", true).await;
    let now = Utc::now();

    // First poll succeeds but leaves only 2 requests: below the reserve.
    f.forge.push(modified(1, "e1", 2));
    let summary = f.poller.poll_due(now).await.unwrap();
    assert_eq!(summary.changed, 1);
    assert_eq!(summary.deferred, 2);
    assert_eq!(f.forge.calls().len(), 1, "no request past the reserve");

    // Still paused for another source.
    let outcome = f.poller.poll_now(a, now).await.unwrap();
    assert!(matches!(outcome, PollOutcome::RateLimited { .. }));
}

#[tokio::test]
async fn a_rate_limit_error_leaves_the_source_due() {
    let f = fixture(false).await;
    let id = add_source(&f, "a", true).await;
    let reset_at = Utc::now() + Duration::minutes(10);
    f.forge.push(Err(ForgeError::RateLimited { reset_at }));

    let outcome = f.poller.poll_now(id, Utc::now()).await.unwrap();
    assert_eq!(outcome, PollOutcome::RateLimited { until: reset_at });
    let source = f.repo.find_source(id).await.unwrap().unwrap();
    assert_eq!(source.last_polled_at, None);
    assert_eq!(source.last_error, None);

    // After the reset, polling resumes.
    f.forge.push(not_modified());
    let summary = f
        .poller
        .poll_due(reset_at + Duration::seconds(1))
        .await
        .unwrap();
    assert_eq!(summary.unchanged, 1);
}

#[tokio::test]
async fn a_far_future_reset_pauses_polling_an_hour_at_most() {
    let f = fixture(false).await;
    let id = add_source(&f, "a", true).await;
    let now = Utc::now();
    f.forge.push(Err(ForgeError::RateLimited {
        reset_at: now + Duration::days(3650),
    }));

    let outcome = f.poller.poll_now(id, now).await.unwrap();
    assert_eq!(
        outcome,
        PollOutcome::RateLimited {
            until: now + shelf_sync::MAX_PAUSE
        }
    );
    f.forge.push(not_modified());
    let summary = f
        .poller
        .poll_due(now + shelf_sync::MAX_PAUSE + Duration::seconds(1))
        .await
        .unwrap();
    assert_eq!(summary.unchanged, 1);
}

#[tokio::test]
async fn the_database_sink_stores_package_assets() {
    use shelf_core::repository::ReleaseRepository;
    use shelf_forge::ForgeAsset;
    use shelf_sync::DbReleaseSink;

    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    let repo = SeaOrmRepository::new(conn);
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let forge = Arc::new(ScriptedForge::default());
    let poller = Poller::new(
        Arc::new(repo.clone()),
        forge.clone(),
        github.id,
        Arc::new(DbReleaseSink::new(
            Arc::new(repo.clone()),
            Arc::new(repo.clone()),
            Arc::new(repo.clone()),
            shelf_sync::EventBus::default(),
        )),
    );
    let f = Fixture {
        repo: repo.clone(),
        forge: forge.clone(),
        sink: Arc::default(),
        poller,
    };
    let id = add_source(&f, "bat", true).await;

    let mut r = release("1");
    r.assets = vec![
        ForgeAsset {
            id: "10".into(),
            name: "bat_0.25.0_amd64.deb".into(),
            size: 42,
            sha256: Some("f".repeat(64)),
            sha256_claimed: false,
            download_url: "https://github.com/sharkdp/bat/releases/download/v0.25.0/bat.deb".into(),
            content_type: None,
        },
        ForgeAsset {
            id: "11".into(),
            name: "bat-v0.25.0-x86_64.tar.gz".into(),
            size: 42,
            sha256: Some("e".repeat(64)),
            sha256_claimed: false,
            download_url: "https://x/bat.tar.gz".into(),
            content_type: None,
        },
    ];
    forge.push(Ok(ReleaseList {
        releases: Changed::Modified {
            value: vec![r],
            etag: Some("e".into()),
        },
        rate_limit: None,
    }));

    f.poller.poll_now(id, Utc::now()).await.unwrap();
    let stored = repo.list_releases(id).await.unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].assets.len(), 1);
    assert_eq!(stored[0].assets[0].name, "bat_0.25.0_amd64.deb");
}

/// A list fetched before the source moved is dropped: its releases never
/// reach the repository it watches now.
#[tokio::test]
async fn the_database_sink_drops_a_list_of_the_former_repository() {
    use shelf_core::repository::ReleaseRepository;
    use shelf_sync::DbReleaseSink;

    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    let repo = SeaOrmRepository::new(conn);
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let sink = DbReleaseSink::new(
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        shelf_sync::EventBus::default(),
    );
    let input = |name: &str| SourceInput {
        owner: "o".into(),
        repo: name.into(),
        enabled: true,
        private: false,
        rules: SelectionRules {
            formats: vec![PackageFormat::Deb],
            architectures: vec![],
            include_pattern: None,
            exclude_pattern: None,
            keep_releases: None,
            include_prereleases: false,
        },
        poll_interval_secs: 3600,
    };
    let polled = repo.create_source(github.id, input("old")).await.unwrap();
    repo.update_source(polled.id, input("new")).await.unwrap();

    let refused = sink.store(&polled, vec![release("1")]).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(repo.list_releases(polled.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn only_releases_after_the_first_import_become_events() {
    use shelf_core::event::EventPayload;
    use shelf_core::repository::EventRepository;
    use shelf_sync::{DbReleaseSink, EventBus};

    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    let repo = SeaOrmRepository::new(conn);
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let forge = Arc::new(ScriptedForge::default());
    let bus = EventBus::default();
    let mut live = bus.subscribe();
    let poller = Poller::new(
        Arc::new(repo.clone()),
        forge.clone(),
        github.id,
        Arc::new(DbReleaseSink::new(
            Arc::new(repo.clone()),
            Arc::new(repo.clone()),
            Arc::new(repo.clone()),
            bus,
        )),
    );
    let f = Fixture {
        repo: repo.clone(),
        forge: forge.clone(),
        sink: Arc::default(),
        poller,
    };
    let id = add_source(&f, "bat", true).await;
    let list = |ids: &[&str]| {
        Ok(ReleaseList {
            releases: Changed::Modified {
                value: ids.iter().map(|i| release(i)).collect(),
                etag: None,
            },
            rate_limit: None,
        })
    };

    // First import: two historical releases, no event.
    forge.push(list(&["2", "1"]));
    f.poller.poll_now(id, Utc::now()).await.unwrap();
    assert!(repo.list_events(10, None).await.unwrap().is_empty());
    assert!(live.try_recv().is_err());

    // Then v3 appears: one event, stored and broadcast.
    forge.push(list(&["3", "2", "1"]));
    f.poller.poll_now(id, Utc::now()).await.unwrap();
    let events = repo.list_events(10, None).await.unwrap();
    assert_eq!(events.len(), 1);
    let EventPayload::ReleasePublished(news) = &events[0].payload;
    assert_eq!((news.repo.as_str(), news.tag.as_str()), ("bat", "v3"));
    assert_eq!(events[0].source_id, Some(id));
    assert_eq!(live.try_recv().unwrap().id, events[0].id);
}
