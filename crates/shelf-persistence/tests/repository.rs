use shelf_core::access::{Object, Subject};
use shelf_core::model::{GrantLevel, Role, Visibility};
use shelf_core::repository::{AccessRepository, PersistenceError, UserRepository};
use shelf_core::user::NewUser;
use shelf_persistence::{SeaOrmRepository, connect, run_migrations};

/// In-memory SQLite, or the PostgreSQL database of
/// `FORGESHELF_TEST_POSTGRES_URL` (wiped) when `FORGESHELF_TEST_REPO_PG` is set.
async fn repo() -> SeaOrmRepository {
    if std::env::var("FORGESHELF_TEST_REPO_PG").is_ok() {
        use sea_orm_migration::MigratorTrait;
        let url = std::env::var("FORGESHELF_TEST_POSTGRES_URL").unwrap();
        let conn = connect(&url).await.unwrap();
        shelf_persistence::Migrator::fresh(&conn).await.unwrap();
        return SeaOrmRepository::new(conn);
    }
    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    SeaOrmRepository::new(conn)
}

fn admin() -> NewUser {
    NewUser {
        username: "admin".into(),
        display_name: "Admin".into(),
        password_hash: "$argon2id$placeholder".into(),
        role: Role::Admin,
    }
}

#[tokio::test]
async fn users_are_created_and_found() {
    let repo = repo().await;
    assert_eq!(repo.count_users().await.unwrap(), 0);

    let created = repo.create_user(admin()).await.unwrap();
    assert_eq!(created.role, Role::Admin);
    assert_eq!(repo.count_users().await.unwrap(), 1);
    assert_eq!(
        repo.find_user(created.id).await.unwrap(),
        Some(created.clone())
    );
    assert_eq!(
        repo.find_user_by_username("admin").await.unwrap(),
        Some(created)
    );
    assert_eq!(repo.find_user_by_username("nobody").await.unwrap(), None);
}

#[tokio::test]
async fn usernames_are_unique() {
    let repo = repo().await;
    repo.create_user(admin()).await.unwrap();
    assert_eq!(
        repo.create_user(admin()).await.unwrap_err(),
        PersistenceError::UniqueViolation("this username is already taken".into())
    );
}

#[tokio::test]
async fn seeded_shelves_are_public_and_have_no_stored_grant() {
    let repo = repo().await;
    let shelves = repo.list_shelf_access().await.unwrap();
    assert_eq!(shelves.len(), 3);
    assert!(shelves.iter().all(|s| s.visibility == Visibility::Public));
    let implicit: Vec<_> = shelves.iter().filter_map(|s| s.implicit_grant()).collect();
    assert_eq!(implicit.len(), 3);
    assert!(implicit.iter().all(|g| g.subject == Subject::Anonymous
        && matches!(g.object, Object::Shelf(_))
        && g.level == GrantLevel::Read));
    assert!(repo.list_grants().await.unwrap().is_empty());
}

mod sources {
    use shelf_core::model::{ForgeKind, PackageFormat};
    use shelf_core::repository::{PersistenceError, SourceRepository};
    use shelf_core::source::{SelectionRules, SourceInput};
    use uuid::Uuid;

    use super::repo;

    fn input(repo: &str) -> SourceInput {
        SourceInput {
            owner: "neovim".into(),
            repo: repo.into(),
            enabled: true,
            rules: SelectionRules {
                formats: vec![PackageFormat::Deb, PackageFormat::Rpm],
                architectures: vec!["amd64".into()],
                include_pattern: Some("linux".into()),
                exclude_pattern: None,
                keep_releases: Some(5),
                include_prereleases: false,
            },
            poll_interval_secs: 3600,
        }
        .validated()
        .unwrap()
    }

    #[tokio::test]
    async fn create_read_update_delete() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();

        let created = repo.create_source(github, input("neovim")).await.unwrap();
        assert_eq!(
            created.rules.formats,
            [PackageFormat::Deb, PackageFormat::Rpm]
        );
        assert_eq!(created.rules.keep_releases, Some(5));
        assert_eq!(
            repo.find_source(created.id).await.unwrap(),
            Some(created.clone())
        );

        let mut changed = input("neovim");
        changed.enabled = false;
        changed.rules.formats = vec![PackageFormat::Apk];
        changed.rules.keep_releases = None;
        let updated = repo.update_source(created.id, changed).await.unwrap();
        assert!(!updated.enabled);
        assert_eq!(updated.rules.formats, [PackageFormat::Apk]);
        assert_eq!(updated.rules.keep_releases, None);
        assert_eq!(updated.created_at, created.created_at);

        repo.delete_source(created.id).await.unwrap();
        assert!(repo.list_sources().await.unwrap().is_empty());
        assert_eq!(
            repo.delete_source(created.id).await,
            Err(PersistenceError::NotFound)
        );
        assert_eq!(
            repo.update_source(Uuid::now_v7(), input("x")).await,
            Err(PersistenceError::NotFound)
        );
    }

    #[tokio::test]
    async fn a_repository_is_watched_once() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        repo.create_source(github, input("neovim")).await.unwrap();
        assert_eq!(
            repo.create_source(github, input("neovim"))
                .await
                .unwrap_err(),
            PersistenceError::UniqueViolation("this repository is already watched".into())
        );
    }

    #[tokio::test]
    async fn sources_are_listed_by_name() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        for name in ["zed", "alpha", "mid"] {
            repo.create_source(github, input(name)).await.unwrap();
        }
        let names: Vec<_> = repo
            .list_sources()
            .await
            .unwrap()
            .into_iter()
            .map(|s| s.repo)
            .collect();
        assert_eq!(names, ["alpha", "mid", "zed"]);
    }
}

mod polls {
    use chrono::Utc;
    use shelf_core::model::{ForgeKind, PackageFormat};
    use shelf_core::repository::{ForgeRepository, SourceRepository};
    use shelf_core::source::{PollRecord, SelectionRules, SourceInput};

    use super::repo;

    #[tokio::test]
    async fn poll_outcomes_update_etag_and_error() {
        let repo = repo().await;
        let github = repo.find_forge(ForgeKind::Github).await.unwrap();
        assert_eq!(github.base_url, "https://api.github.com");
        let input = SourceInput {
            owner: "o".into(),
            repo: "r".into(),
            enabled: true,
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
        let id = repo.create_source(github.id, input).await.unwrap().id;
        let at = Utc::now();

        repo.record_poll(
            id,
            at,
            PollRecord::Changed {
                etag: Some("e1".into()),
            },
        )
        .await
        .unwrap();
        let s = repo.find_source(id).await.unwrap().unwrap();
        assert_eq!(
            (s.etag.as_deref(), s.last_error.as_deref()),
            (Some("e1"), None)
        );
        assert_eq!(
            s.last_polled_at.map(|t| t.timestamp()),
            Some(at.timestamp())
        );

        repo.record_poll(
            id,
            at,
            PollRecord::Failed {
                message: "boom".into(),
            },
        )
        .await
        .unwrap();
        let s = repo.find_source(id).await.unwrap().unwrap();
        assert_eq!(
            (s.etag.as_deref(), s.last_error.as_deref()),
            (Some("e1"), Some("boom"))
        );

        repo.record_poll(id, at, PollRecord::Unchanged)
            .await
            .unwrap();
        let s = repo.find_source(id).await.unwrap().unwrap();
        assert_eq!(
            (s.etag.as_deref(), s.last_error.as_deref()),
            (Some("e1"), None)
        );
    }
}

mod releases {
    use chrono::{Duration, Utc};
    use shelf_core::model::{ForgeKind, PackageFormat};
    use shelf_core::release::{AssetData, ReleaseData, SyncReport};
    use shelf_core::repository::{ForgeRepository, ReleaseRepository, SourceRepository};
    use shelf_core::source::{SelectionRules, SourceInput};
    use uuid::Uuid;

    use super::repo;

    fn asset(id: &str, sha: char) -> AssetData {
        AssetData {
            forge_asset_id: id.into(),
            name: format!("tool-{id}_amd64.deb"),
            size: 5_000_000_000,
            sha256: sha.to_string().repeat(64),
            download_url: format!("https://example.test/{id}.deb"),
            content_type: None,
            format: PackageFormat::Deb,
        }
    }

    fn release(id: &str, age_days: i64, assets: Vec<AssetData>) -> ReleaseData {
        ReleaseData {
            forge_release_id: id.into(),
            tag: format!("v{id}"),
            name: None,
            prerelease: false,
            published_at: Utc::now() - Duration::days(age_days),
            assets,
        }
    }

    async fn source(repo: &shelf_persistence::SeaOrmRepository) -> Uuid {
        let github = repo.find_forge(ForgeKind::Github).await.unwrap();
        repo.create_source(
            github.id,
            SourceInput {
                owner: "o".into(),
                repo: "r".into(),
                enabled: true,
                rules: SelectionRules {
                    formats: vec![PackageFormat::Deb],
                    architectures: vec![],
                    include_pattern: None,
                    exclude_pattern: None,
                    keep_releases: None,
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
    async fn sync_inserts_updates_and_removes() {
        let repo = repo().await;
        let src = source(&repo).await;
        let v1 = release("1", 10, vec![asset("a1", 'a')]);
        let v2 = release("2", 5, vec![asset("a2", 'b'), asset("a3", 'c')]);

        let report = repo
            .sync_releases(src, vec![v2.clone(), v1.clone()])
            .await
            .unwrap();
        assert_eq!(report.added, ["v2", "v1"]);
        assert!(report.initial, "first import of the source");
        let stored = repo.list_releases(src).await.unwrap();
        assert_eq!(
            stored.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(),
            ["v2", "v1"]
        );
        assert_eq!(stored[0].assets.len(), 2);
        assert_eq!(stored[0].assets[0].size, 5_000_000_000);

        // Same list again: nothing to do.
        let report = repo
            .sync_releases(src, vec![v2.clone(), v1.clone()])
            .await
            .unwrap();
        assert_eq!(report, SyncReport::default());

        // v3 published, v1 deleted upstream, an asset of v2 re-uploaded and
        // another removed.
        let mut v2b = v2.clone();
        v2b.assets = vec![asset("a2", 'd')];
        let v3 = release("3", 1, vec![]);
        let report = repo.sync_releases(src, vec![v3, v2b]).await.unwrap();
        assert_eq!(
            report,
            SyncReport {
                added: vec!["v3".into()],
                updated: 1,
                removed: 1,
                initial: false,
            }
        );

        let stored = repo.list_releases(src).await.unwrap();
        assert_eq!(
            stored.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(),
            ["v3", "v2"]
        );
        assert_eq!(stored[1].assets.len(), 1);
        assert_eq!(stored[1].assets[0].sha256, "d".repeat(64));
    }

    #[tokio::test]
    async fn releases_belong_to_their_source() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.sync_releases(src, vec![release("1", 1, vec![asset("a", 'a')])])
            .await
            .unwrap();
        assert!(repo.list_releases(Uuid::now_v7()).await.unwrap().is_empty());

        repo.delete_source(src).await.unwrap();
        assert!(repo.list_releases(src).await.unwrap().is_empty());
    }
}

mod events {
    use chrono::Utc;
    use shelf_core::event::{EventPayload, NewEvent, ReleasePublished};
    use shelf_core::repository::EventRepository;

    use super::repo;

    fn published(tag: &str) -> NewEvent {
        NewEvent {
            source_id: None,
            payload: EventPayload::ReleasePublished(ReleasePublished {
                owner: "sharkdp".into(),
                repo: "bat".into(),
                tag: tag.into(),
                name: Some(format!("bat {tag}")),
                prerelease: false,
                published_at: Utc::now(),
                packages: 8,
            }),
        }
    }

    fn tag(payload: &EventPayload) -> &str {
        match payload {
            EventPayload::ReleasePublished(r) => r.tag.as_str(),
        }
    }

    #[tokio::test]
    async fn events_are_stored_and_listed_newest_first() {
        let repo = repo().await;
        let stored = repo
            .record_events(vec![published("v1"), published("v2"), published("v3")])
            .await
            .unwrap();
        assert_eq!(stored.len(), 3);
        let EventPayload::ReleasePublished(first) = &stored[0].payload;
        assert_eq!((first.repo.as_str(), first.packages), ("bat", 8));
        assert_eq!(first.name.as_deref(), Some("bat v1"));

        let listed = repo.list_events(2).await.unwrap();
        let tags: Vec<_> = listed.iter().map(|e| tag(&e.payload)).collect();
        assert_eq!(tags, ["v3", "v2"]);

        // Counted over the period, not limited to a page of events.
        let hour_ago = chrono::Utc::now() - chrono::Duration::hours(1);
        assert_eq!(
            repo.count_events_since("release_published", hour_ago)
                .await
                .unwrap(),
            3
        );
        let later = chrono::Utc::now() + chrono::Duration::hours(1);
        assert_eq!(
            repo.count_events_since("release_published", later)
                .await
                .unwrap(),
            0
        );
        assert_eq!(repo.count_events_since("other", hour_ago).await.unwrap(), 0);
    }
}
