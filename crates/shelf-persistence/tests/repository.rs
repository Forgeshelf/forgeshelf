use shelf_core::access::{Object, Subject};
use shelf_core::model::{GrantLevel, Role, ShelfFormat, Visibility};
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

/// Rolls the schema back to just before migration `name`.
async fn down_to_before(conn: &sea_orm::DatabaseConnection, name: &str) {
    use sea_orm_migration::MigratorTrait;
    let names: Vec<String> = shelf_persistence::Migrator::migrations()
        .iter()
        .map(|m| m.name().to_owned())
        .collect();
    let at = names
        .iter()
        .position(|n| n == name)
        .expect("known migration");
    shelf_persistence::Migrator::down(conn, Some((names.len() - at) as u32))
        .await
        .unwrap();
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
async fn password_changes_disabling_and_logouts_bump_the_session_epoch() {
    use shelf_core::user::UserUpdate;
    let repo = repo().await;
    let user = repo
        .create_user(NewUser {
            role: Role::User,
            ..admin()
        })
        .await
        .unwrap();
    assert_eq!(user.session_epoch, 0);
    let update = |disabled: bool, password: Option<&str>| UserUpdate {
        display_name: "Renamed".into(),
        role: Role::User,
        disabled,
        password_hash: password.map(Into::into),
        role_pinned: None,
        local_password_only: false,
    };
    let at = chrono::Utc::now();
    let epoch = |u: shelf_core::user::User| u.session_epoch;
    assert_eq!(
        epoch(
            repo.update_user(user.id, update(false, None), at)
                .await
                .unwrap()
        ),
        0
    );
    assert_eq!(
        epoch(
            repo.update_user(user.id, update(false, Some("h")), at)
                .await
                .unwrap()
        ),
        1
    );
    assert_eq!(
        epoch(
            repo.update_user(user.id, update(true, None), at)
                .await
                .unwrap()
        ),
        2
    );
    assert_eq!(
        epoch(
            repo.update_user(user.id, update(true, None), at)
                .await
                .unwrap()
        ),
        2
    );
    assert_eq!(
        epoch(
            repo.update_user(user.id, update(false, None), at)
                .await
                .unwrap()
        ),
        3
    );
    repo.end_sessions(user.id).await.unwrap();
    assert_eq!(
        repo.find_user(user.id)
            .await
            .unwrap()
            .unwrap()
            .session_epoch,
        4
    );
    assert_eq!(
        repo.end_sessions(uuid::Uuid::now_v7()).await.unwrap_err(),
        PersistenceError::NotFound
    );
}

#[tokio::test]
async fn the_last_active_administrator_stays_even_under_concurrent_demotions() {
    use shelf_core::user::UserUpdate;
    let repo = repo().await;
    let first = repo.create_user(admin()).await.unwrap();
    let second = repo
        .create_user(NewUser {
            username: "second".into(),
            ..admin()
        })
        .await
        .unwrap();
    let demote = |name: &str| UserUpdate {
        display_name: name.into(),
        role: Role::User,
        disabled: false,
        password_hash: None,
        role_pinned: None,
        local_password_only: false,
    };
    let at = chrono::Utc::now();
    let (a, b) = tokio::join!(
        repo.update_user(first.id, demote("a"), at),
        repo.update_user(second.id, demote("b"), at),
    );
    let refused = [&a, &b]
        .iter()
        .filter(|r| matches!(r, Err(PersistenceError::LastAdmin)))
        .count();
    assert_eq!(refused, 1, "{a:?} {b:?}");
    let admins = repo
        .list_users()
        .await
        .unwrap()
        .into_iter()
        .filter(|u| u.is_admin())
        .count();
    assert_eq!(admins, 1);

    let last = if a.is_err() { first.id } else { second.id };
    let disable = UserUpdate {
        disabled: true,
        role: Role::Admin,
        ..demote("c")
    };
    assert_eq!(
        repo.update_user(last, disable, at).await.unwrap_err(),
        PersistenceError::LastAdmin
    );
}

#[tokio::test]
async fn provider_rules_never_demote_the_last_active_administrator() {
    use shelf_core::group_rule::ProviderAccess;
    let repo = repo().await;
    let only = repo.create_user(admin()).await.unwrap();
    let kept = repo
        .apply_provider_access(only.id, "oidc", &ProviderAccess::default())
        .await
        .unwrap();
    assert_eq!(kept.role, Role::Admin);
    let other = repo
        .create_user(NewUser {
            username: "other".into(),
            ..admin()
        })
        .await
        .unwrap();
    let demoted = repo
        .apply_provider_access(other.id, "oidc", &ProviderAccess::default())
        .await
        .unwrap();
    assert_eq!(demoted.role, Role::User);
}

#[tokio::test]
async fn a_link_clears_the_password_and_a_later_local_one_is_refused() {
    use shelf_core::user::{ExternalIdentity, UserUpdate};
    let repo = repo().await;
    let user = repo
        .create_user(NewUser {
            role: Role::User,
            ..admin()
        })
        .await
        .unwrap();
    let identity = |s: &str| ExternalIdentity {
        provider: "oidc".into(),
        subject: s.into(),
    };
    let kept = repo
        .link_external_identity(user.id, Some(identity("own")), false)
        .await
        .unwrap();
    assert!(kept.has_password(), "one's own link keeps it");
    let cleared = repo
        .link_external_identity(user.id, Some(identity("other")), true)
        .await
        .unwrap();
    assert!(!cleared.has_password());
    let set = |local_password_only| UserUpdate {
        display_name: "x".into(),
        role: Role::User,
        disabled: false,
        password_hash: Some("$argon2id$new".into()),
        role_pinned: None,
        local_password_only,
    };
    assert!(matches!(
        repo.update_user(user.id, set(true), chrono::Utc::now())
            .await,
        Err(PersistenceError::Conflict(_))
    ));
    assert!(
        repo.update_user(user.id, set(false), chrono::Utc::now())
            .await
            .unwrap()
            .has_password()
    );
    let unlinked = repo
        .link_external_identity(user.id, None, true)
        .await
        .unwrap();
    assert!(unlinked.has_password(), "unlinking keeps it");
}

#[tokio::test]
async fn seeded_shelves_have_no_stored_grant() {
    let repo = repo().await;
    let shelves = repo.list_shelf_access().await.unwrap();
    assert_eq!(shelves.len(), ShelfFormat::ALL.len());
    // apt, rpm and F-Droid public; the formats added later private.
    let public = shelves
        .iter()
        .filter(|s| s.visibility == Visibility::Public)
        .count();
    assert_eq!(public, 3);
    let implicit: Vec<_> = shelves.iter().filter_map(|s| s.implicit_grant()).collect();
    assert_eq!(implicit.len(), 3);
    assert!(implicit.iter().all(|g| g.subject == Subject::Anonymous
        && matches!(g.object, Object::Shelf(_))
        && g.level == GrantLevel::Read));
    assert!(repo.list_grants().await.unwrap().is_empty());
}

mod sources {
    use shelf_core::cache::CacheOrigin;
    use shelf_core::model::{ForgeKind, PackageFormat};
    use shelf_core::repository::{CacheRepository, PersistenceError, SourceRepository};
    use shelf_core::source::{SelectionRules, SourceInput};
    use shelf_persistence::{ExpectedSource, PrivacySwitch, SeaOrmRepository};
    use uuid::Uuid;

    use super::repo;

    fn input(repo: &str) -> SourceInput {
        SourceInput {
            owner: "neovim".into(),
            repo: repo.into(),
            enabled: true,
            private: false,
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

        assert!(!created.private);

        let mut changed = input("neovim");
        changed.enabled = false;
        changed.private = true;
        changed.rules.formats = vec![PackageFormat::Apk];
        changed.rules.keep_releases = None;
        let updated = repo.update_source(created.id, changed).await.unwrap();
        assert!(!updated.enabled);
        assert!(!updated.private, "only set_source_private changes it");
        repo.set_source_private(created.id, true).await.unwrap();
        assert!(repo.find_source(created.id).await.unwrap().unwrap().private);
        let mut public = input("neovim");
        public.private = false;
        let kept = repo.update_source(created.id, public).await.unwrap();
        assert!(kept.private, "an update leaves a concurrent switch alone");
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

    fn switch(expected: bool, private: bool) -> Option<PrivacySwitch> {
        Some(PrivacySwitch { expected, private })
    }

    async fn republish(repo: &SeaOrmRepository, id: Uuid) -> (bool, i64) {
        use sea_orm::EntityTrait;
        use shelf_persistence::entity::source;
        let row = source::Entity::find_by_id(id)
            .one(repo.connection())
            .await
            .unwrap()
            .unwrap();
        (row.republish_pending, row.republish_generation)
    }

    /// A move refused (onto a repository already watched) is not made
    /// private either; an accepted one is, marked for republication, and
    /// forgets the old origin's proofs.
    #[tokio::test]
    async fn a_refused_move_is_not_made_private() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        let moving = repo.create_source(github, input("moving")).await.unwrap();
        repo.create_source(github, input("taken")).await.unwrap();

        let refused = repo
            .update_source_with_privacy(moving.id, input("taken"), switch(false, true), None)
            .await;
        assert!(matches!(refused, Err(PersistenceError::UniqueViolation(_))));
        let kept = repo.find_source(moving.id).await.unwrap().unwrap();
        assert_eq!((kept.repo.as_str(), kept.private), ("moving", false));
        assert!(!republish(&repo, moving.id).await.0);

        let old = CacheOrigin {
            forge_id: github,
            owner: "neovim".into(),
            repo: "moving".into(),
        };
        repo.commit_cache_entry(
            &"a".repeat(64),
            1,
            "packages/aa/a",
            &old,
            chrono::Utc::now(),
        )
        .await
        .unwrap();
        let (moved, switched) = repo
            .update_source_with_privacy(moving.id, input("moved"), switch(false, true), None)
            .await
            .unwrap();
        assert_eq!((moved.repo.as_str(), moved.private), ("moved", true));
        assert_eq!(switched, Some(true));
        assert!(repo.find_source(moving.id).await.unwrap().unwrap().private);
        assert!(
            republish(&repo, moving.id).await.0,
            "its shelves are republished"
        );
        assert!(
            repo.find_proven_cache_entry(&"a".repeat(64), &old)
                .await
                .unwrap()
                .is_none(),
            "the old origin's proofs are forgotten"
        );
    }

    /// A source switched since the caller read it: a conflict, and nothing
    /// changes, neither the move, nor its privacy, nor the proofs.
    #[tokio::test]
    async fn a_stale_privacy_decision_is_a_conflict() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        let source = repo.create_source(github, input("moving")).await.unwrap();
        let old = CacheOrigin {
            forge_id: github,
            owner: "neovim".into(),
            repo: "moving".into(),
        };
        repo.commit_cache_entry(
            &"a".repeat(64),
            1,
            "packages/aa/a",
            &old,
            chrono::Utc::now(),
        )
        .await
        .unwrap();
        // Read private, made public meanwhile.
        let stale = repo
            .update_source_with_privacy(source.id, input("moved"), switch(true, true), None)
            .await;
        assert!(
            matches!(stale, Err(PersistenceError::Conflict(_))),
            "{stale:?}"
        );
        let kept = repo.find_source(source.id).await.unwrap().unwrap();
        assert_eq!((kept.repo.as_str(), kept.private), ("moving", false));
        assert!(
            repo.find_proven_cache_entry(&"a".repeat(64), &old)
                .await
                .unwrap()
                .is_some()
        );
    }

    /// Switched meanwhile to what the caller asks: no conflict, and no
    /// switch of its own. Switched to the other value: still a conflict.
    #[tokio::test]
    async fn a_privacy_already_reached_is_no_conflict() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        let source = repo.create_source(github, input("neovim")).await.unwrap();
        // Read public, made private meanwhile.
        repo.set_source_private(source.id, true).await.unwrap();
        let before = republish(&repo, source.id).await;
        let (kept, switched) = repo
            .update_source_with_privacy(source.id, input("moved"), switch(false, true), None)
            .await
            .unwrap();
        assert_eq!((kept.repo.as_str(), kept.private), ("moved", true));
        assert_eq!(switched, None);
        assert_eq!(republish(&repo, source.id).await, before);

        let stale = repo
            .update_source_with_privacy(source.id, input("neovim"), switch(false, false), None)
            .await;
        assert!(
            matches!(stale, Err(PersistenceError::Conflict(_))),
            "{stale:?}"
        );
        assert!(repo.find_source(source.id).await.unwrap().unwrap().private);
    }

    /// An update decided from an older read: a source pointed elsewhere
    /// since, or of another version than the one the client edited, is a
    /// conflict and keeps what it holds.
    #[tokio::test]
    async fn a_stale_update_is_a_conflict() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        let read = repo.create_source(github, input("neovim")).await.unwrap();
        let expected = |r: &shelf_core::source::Source, versioned: bool| ExpectedSource {
            owner: r.owner.clone(),
            repo: r.repo.clone(),
            updated_at: versioned.then_some(r.updated_at),
        };
        let moved = repo
            .update_source_with_privacy(read.id, input("moved"), None, Some(&expected(&read, true)))
            .await
            .unwrap()
            .0;

        for versioned in [false, true] {
            let stale = repo
                .update_source_with_privacy(
                    read.id,
                    input("neovim"),
                    None,
                    Some(&expected(&read, versioned)),
                )
                .await;
            assert!(
                matches!(stale, Err(PersistenceError::Conflict(_))),
                "{stale:?}"
            );
        }
        assert_eq!(
            repo.find_source(read.id).await.unwrap().unwrap().repo,
            "moved"
        );

        let mut disabled = input("moved");
        disabled.enabled = false;
        let current = repo
            .update_source_with_privacy(read.id, disabled, None, Some(&expected(&moved, true)))
            .await
            .unwrap()
            .0;
        assert!(!current.enabled);
        let stale = repo
            .update_source_with_privacy(
                read.id,
                input("moved"),
                None,
                Some(&expected(&moved, true)),
            )
            .await;
        assert!(
            matches!(stale, Err(PersistenceError::Conflict(_))),
            "{stale:?}"
        );
        let stored = repo.find_source(read.id).await.unwrap().unwrap();
        assert!(!stored.enabled);
        assert_eq!(stored.updated_at, current.updated_at);
    }

    /// Already private: no switch, and no new republication generation.
    #[tokio::test]
    async fn keeping_a_source_private_is_no_switch() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        let source = repo.create_source(github, input("neovim")).await.unwrap();
        repo.set_source_private(source.id, true).await.unwrap();
        let before = republish(&repo, source.id).await;
        let (kept, switched) = repo
            .update_source_with_privacy(source.id, input("neovim"), switch(true, true), None)
            .await
            .unwrap();
        assert!(kept.private);
        assert_eq!(switched, None);
        assert_eq!(republish(&repo, source.id).await, before);
    }

    /// Made public: switched, without a new republication mark.
    #[tokio::test]
    async fn making_a_source_public_sets_no_republication_mark() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        let source = repo.create_source(github, input("neovim")).await.unwrap();
        repo.set_source_private(source.id, true).await.unwrap();
        let before = republish(&repo, source.id).await;
        let (public, switched) = repo
            .update_source_with_privacy(source.id, input("neovim"), switch(true, false), None)
            .await
            .unwrap();
        assert_eq!(switched, Some(false));
        assert!(!public.private);
        let stored = repo.find_source(source.id).await.unwrap().unwrap();
        assert!(!stored.private);
        assert_eq!(
            stored.updated_at.timestamp_micros(),
            public.updated_at.timestamp_micros()
        );
        assert_eq!(republish(&repo, source.id).await, before);
    }

    /// Not moved: the origin's proofs stay.
    #[tokio::test]
    async fn an_update_in_place_keeps_the_proofs() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        let source = repo.create_source(github, input("neovim")).await.unwrap();
        let origin = CacheOrigin {
            forge_id: github,
            owner: "neovim".into(),
            repo: "neovim".into(),
        };
        repo.commit_cache_entry(
            &"a".repeat(64),
            1,
            "packages/aa/a",
            &origin,
            chrono::Utc::now(),
        )
        .await
        .unwrap();
        let mut changed = input("neovim");
        changed.enabled = false;
        repo.update_source_with_privacy(source.id, changed, switch(false, true), None)
            .await
            .unwrap();
        assert!(
            repo.find_proven_cache_entry(&"a".repeat(64), &origin)
                .await
                .unwrap()
                .is_some()
        );
    }

    /// A new case names the same repository: its history and proofs stay.
    /// A move afterwards forgets the proofs, whatever case they were
    /// recorded with.
    #[tokio::test]
    async fn a_new_case_is_no_move() {
        use shelf_core::event::{EventPayload, NewEvent, ReleasePublished};
        use shelf_core::repository::EventRepository;

        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        let source = repo.create_source(github, input("neovim")).await.unwrap();
        let origin = CacheOrigin {
            forge_id: github,
            owner: "neovim".into(),
            repo: "neovim".into(),
        };
        repo.commit_cache_entry(
            &"a".repeat(64),
            1,
            "packages/aa/a",
            &origin,
            chrono::Utc::now(),
        )
        .await
        .unwrap();
        repo.record_events(vec![NewEvent {
            source_id: Some(source.id),
            payload: EventPayload::ReleasePublished(ReleasePublished {
                owner: "neovim".into(),
                repo: "neovim".into(),
                tag: "v1".into(),
                name: None,
                prerelease: false,
                published_at: chrono::Utc::now(),
                packages: 0,
                url: None,
            }),
        }])
        .await
        .unwrap();

        let mut renamed = input("NeoVim");
        renamed.owner = "NeoVim".into();
        let expected = ExpectedSource {
            owner: "neovim".into(),
            repo: "neovim".into(),
            updated_at: None,
        };
        let (updated, _) = repo
            .update_source_with_privacy(source.id, renamed, None, Some(&expected))
            .await
            .unwrap();
        assert_eq!(
            (updated.owner.as_str(), updated.repo.as_str()),
            ("NeoVim", "NeoVim")
        );
        assert!(
            repo.find_proven_cache_entry(&"a".repeat(64), &origin)
                .await
                .unwrap()
                .is_some()
        );
        let renamed_origin = CacheOrigin::from(&updated);
        assert_eq!(repo.prune_cache_proofs().await.unwrap(), 0);
        assert!(
            repo.find_proven_cache_entry(&"a".repeat(64), &renamed_origin)
                .await
                .unwrap()
                .is_some(),
            "proven for the source in its new case, and kept by the janitor"
        );
        for (forge_id, owner, name) in [
            (github, "NeoVim", "other"),
            (github, "other", "NeoVim"),
            (Uuid::now_v7(), "neovim", "neovim"),
        ] {
            let other = CacheOrigin {
                forge_id,
                owner: owner.into(),
                repo: name.into(),
            };
            assert!(
                repo.find_proven_cache_entry(&"a".repeat(64), &other)
                    .await
                    .unwrap()
                    .is_none(),
                "{forge_id} {owner}/{name}"
            );
        }
        assert_eq!(
            repo.list_events(10, Some(&[source.id]))
                .await
                .unwrap()
                .len(),
            1
        );

        repo.update_source(source.id, input("moved")).await.unwrap();
        assert!(
            repo.find_proven_cache_entry(&"a".repeat(64), &origin)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            repo.list_events(10, Some(&[source.id]))
                .await
                .unwrap()
                .is_empty()
        );
    }

    /// An update not asking to change privacy leaves it as stored.
    #[tokio::test]
    async fn an_update_without_privacy_leaves_it_as_stored() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        let source = repo.create_source(github, input("neovim")).await.unwrap();
        repo.set_source_private(source.id, true).await.unwrap();
        let (updated, switched) = repo
            .update_source_with_privacy(source.id, input("neovim"), None, None)
            .await
            .unwrap();
        assert!(updated.private);
        assert_eq!(switched, None);
        assert!(repo.find_source(source.id).await.unwrap().unwrap().private);
    }

    #[tokio::test]
    async fn a_repository_is_watched_once() {
        let repo = repo().await;
        let github = repo.forge_id(ForgeKind::Github).await.unwrap();
        repo.create_source(github, input("neovim")).await.unwrap();
        let taken = PersistenceError::UniqueViolation("this repository is already watched".into());
        assert_eq!(
            repo.create_source(github, input("neovim"))
                .await
                .unwrap_err(),
            taken
        );
        // The same repository on every forge, whatever the case.
        let mut other_case = input("NeoVim");
        other_case.owner = "NEOVIM".into();
        assert_eq!(
            repo.create_source(github, other_case.clone())
                .await
                .unwrap_err(),
            taken
        );
        let other = repo.create_source(github, input("other")).await.unwrap();
        assert_eq!(
            repo.update_source(other.id, other_case).await.unwrap_err(),
            taken
        );
        assert_eq!(
            repo.find_source(other.id).await.unwrap().unwrap().repo,
            "other"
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
        let source = repo.create_source(github.id, input.clone()).await.unwrap();
        let id = source.id;
        let at = Utc::now();

        repo.record_poll(
            &source,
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
            &source,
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

        repo.record_poll(&source, at, PollRecord::Unchanged)
            .await
            .unwrap();
        let s = repo.find_source(id).await.unwrap().unwrap();
        assert_eq!(
            (s.etag.as_deref(), s.last_error.as_deref()),
            (Some("e1"), None)
        );

        // Edited during the poll: its ETag is not kept, the edit cleared it.
        let read = repo.find_source(id).await.unwrap().unwrap();
        let mut rules = input.clone();
        rules.rules.keep_releases = Some(3);
        repo.update_source(id, rules).await.unwrap();
        repo.record_poll(
            &read,
            at,
            PollRecord::Changed {
                etag: Some("e2".into()),
            },
        )
        .await
        .unwrap();
        let s = repo.find_source(id).await.unwrap().unwrap();
        assert_eq!((s.etag.as_deref(), s.last_error.as_deref()), (None, None));
        repo.record_poll(
            &s,
            at,
            PollRecord::Changed {
                etag: Some("e3".into()),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            repo.find_source(id).await.unwrap().unwrap().etag.as_deref(),
            Some("e3")
        );

        // A poll of the repository it watched before: nothing recorded.
        let mut moved = input;
        moved.repo = "moved".into();
        repo.update_source(id, moved).await.unwrap();
        repo.record_poll(
            &source,
            at + chrono::Duration::hours(1),
            PollRecord::Changed {
                etag: Some("old".into()),
            },
        )
        .await
        .unwrap();
        let s = repo.find_source(id).await.unwrap().unwrap();
        assert_eq!(s.etag, None, "a move forgets the ETag");
        assert_eq!(
            s.last_polled_at.map(|t| t.timestamp()),
            Some(at.timestamp())
        );
        repo.delete_source(id).await.unwrap();
        assert_eq!(
            repo.record_poll(&s, at, PollRecord::Unchanged).await,
            Err(shelf_core::repository::PersistenceError::NotFound)
        );
    }

    /// Releases and news fetched from the repository a source watched
    /// before it moved are dropped.
    #[tokio::test]
    async fn a_poll_of_the_former_repository_stores_nothing() {
        use shelf_core::event::{EventPayload, NewEvent, ReleasePublished};
        use shelf_core::release::ReleaseData;
        use shelf_core::repository::{EventRepository, ReleaseRepository};

        let repo = repo().await;
        let github = repo.find_forge(ForgeKind::Github).await.unwrap();
        let input = SourceInput {
            owner: "o".into(),
            repo: "r".into(),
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
        let polled = repo.create_source(github.id, input.clone()).await.unwrap();
        let release = |id: &str| ReleaseData {
            forge_release_id: id.into(),
            tag: format!("v{id}"),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![],
        };
        let news = || {
            vec![NewEvent {
                source_id: Some(polled.id),
                payload: EventPayload::ReleasePublished(ReleasePublished {
                    owner: "o".into(),
                    repo: "r".into(),
                    tag: "v2".into(),
                    name: None,
                    prerelease: false,
                    published_at: Utc::now(),
                    packages: 0,
                    url: None,
                }),
            }]
        };
        assert!(
            repo.sync_polled_releases(&polled, vec![release("1")])
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(
            repo.record_polled_events(&polled, news())
                .await
                .unwrap()
                .len(),
            1
        );

        // Another case is the same repository: still stored.
        let mut renamed = input.clone();
        renamed.repo = "R".into();
        repo.update_source(polled.id, renamed).await.unwrap();
        assert!(
            repo.sync_polled_releases(&polled, vec![release("1")])
                .await
                .unwrap()
                .is_some()
        );

        let mut moved = input;
        moved.repo = "moved".into();
        repo.update_source(polled.id, moved).await.unwrap();
        assert_eq!(
            repo.sync_polled_releases(&polled, vec![release("1"), release("2")])
                .await
                .unwrap(),
            None
        );
        assert!(
            repo.list_releases(polled.id).await.unwrap().is_empty(),
            "the former repository's release is hidden by the move, none added"
        );
        assert!(
            repo.record_polled_events(&polled, news())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            repo.list_events(10, Some(&[polled.id]))
                .await
                .unwrap()
                .is_empty(),
            "the move detached the first one, none came after"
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
            sha256_claimed: false,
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
    async fn assets_of_a_release_gone_from_the_forge_stay_while_listed() {
        let repo = repo().await;
        let src = source(&repo).await;
        let v1 = release("1", 2, vec![asset("a1", 'a'), asset("a2", 'b')]);
        let v2 = release("2", 1, vec![asset("a3", 'c')]);
        repo.sync_releases(src, vec![v2.clone(), v1.clone()])
            .await
            .unwrap();

        // v1 leaves the forge: hidden, its files still served.
        let report = repo.sync_releases(src, vec![v2.clone()]).await.unwrap();
        assert_eq!(report.removed, 1);
        let tags: Vec<String> = repo
            .list_releases(src)
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.tag)
            .collect();
        assert_eq!(tags, ["v2"]);
        let find = |sha: char| {
            let repo = repo.clone();
            async move {
                repo.find_asset_by_sha256(PackageFormat::Deb, &sha.to_string().repeat(64), &[src])
                    .await
                    .unwrap()
            }
        };
        assert!(find('a').await.is_some());

        // Within the grace period, nothing goes.
        let listed = std::collections::HashSet::from(["a".repeat(64), "c".repeat(64)]);
        let before = Utc::now() - Duration::hours(1);
        assert_eq!(repo.prune_removed_assets(&listed, before).await.unwrap(), 0);
        // A kept snapshot lists only one of them: the other goes.
        let later = Utc::now() + Duration::seconds(1);
        assert_eq!(repo.prune_removed_assets(&listed, later).await.unwrap(), 1);
        assert!(find('a').await.is_some());
        assert!(find('b').await.is_none());
        // Releases still on the forge are never pruned.
        assert_eq!(
            repo.prune_removed_assets(&std::collections::HashSet::new(), later)
                .await
                .unwrap(),
            1
        );
        assert!(find('a').await.is_none());
        assert!(find('c').await.is_some());

        // The release went with its last asset: back on the forge, it is new.
        let report = repo.sync_releases(src, vec![v2, v1]).await.unwrap();
        assert_eq!(report.added, ["v1"]);
    }

    #[tokio::test]
    async fn a_release_back_on_the_forge_keeps_its_assets() {
        let repo = repo().await;
        let src = source(&repo).await;
        let v1 = release("1", 2, vec![asset("a1", 'a')]);
        repo.sync_releases(src, vec![v1.clone()]).await.unwrap();
        repo.sync_releases(src, vec![]).await.unwrap();
        repo.sync_releases(src, vec![v1]).await.unwrap();
        let later = Utc::now() + Duration::seconds(1);
        assert_eq!(
            repo.prune_removed_assets(&std::collections::HashSet::new(), later)
                .await
                .unwrap(),
            0
        );
        assert_eq!(repo.list_releases(src).await.unwrap()[0].assets.len(), 1);
    }

    #[tokio::test]
    async fn a_release_recreated_with_the_same_files_serves_them() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.sync_releases(src, vec![release("1", 2, vec![asset("a1", 'a')])])
            .await
            .unwrap();
        // Deleted upstream and published again: a new release, the same file.
        repo.sync_releases(src, vec![release("1b", 1, vec![asset("b1", 'a')])])
            .await
            .unwrap();
        let (found, _) = repo
            .find_asset_by_sha256(PackageFormat::Deb, &"a".repeat(64), &[src])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.download_url, "https://example.test/b1.deb");
        let origins = repo.asset_origins(&["a".repeat(64)]).await.unwrap();
        assert_eq!(origins.last().unwrap().name, "tool-b1_amd64.deb");

        // Listed or not, the removed copy goes: the live one serves it.
        let listed = std::collections::HashSet::from(["a".repeat(64)]);
        let later = Utc::now() + Duration::seconds(1);
        assert_eq!(repo.prune_removed_assets(&listed, later).await.unwrap(), 1);
        assert_eq!(
            repo.asset_origins(&["a".repeat(64)]).await.unwrap().len(),
            1
        );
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
    use shelf_core::model::{ForgeKind, PackageFormat};
    use shelf_core::repository::{EventRepository, ForgeRepository, SourceRepository};
    use shelf_core::source::{SelectionRules, SourceInput};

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
                url: None,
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

        let listed = repo.list_events(2, None).await.unwrap();
        let tags: Vec<_> = listed.iter().map(|e| tag(&e.payload)).collect();
        assert_eq!(tags, ["v3", "v2"]);

        // Counted over the period, not limited to a page of events.
        let hour_ago = chrono::Utc::now() - chrono::Duration::hours(1);
        assert_eq!(
            repo.count_events_since("release_published", hour_ago, None)
                .await
                .unwrap(),
            3
        );
        let later = chrono::Utc::now() + chrono::Duration::hours(1);
        assert_eq!(
            repo.count_events_since("release_published", later, None)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            repo.count_events_since("other", hour_ago, None)
                .await
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn a_source_moved_elsewhere_leaves_its_events_behind() {
        let repo = repo().await;
        let github = repo.find_forge(ForgeKind::Github).await.unwrap();
        let input = |name: &str, keep: Option<u32>| SourceInput {
            owner: "sharkdp".into(),
            repo: name.into(),
            enabled: true,
            private: false,
            rules: SelectionRules {
                formats: vec![PackageFormat::Deb],
                architectures: vec![],
                include_pattern: None,
                exclude_pattern: None,
                keep_releases: keep,
                include_prereleases: false,
            },
            poll_interval_secs: 3600,
        };
        let id = repo
            .create_source(github.id, input("bat", None))
            .await
            .unwrap()
            .id;
        repo.record_events(vec![NewEvent {
            source_id: Some(id),
            ..published("v1")
        }])
        .await
        .unwrap();
        // New rules, same repository: still its history.
        repo.update_source(id, input("bat", Some(3))).await.unwrap();
        assert_eq!(repo.list_events(10, Some(&[id])).await.unwrap().len(), 1);

        repo.update_source(id, input("fd", Some(3))).await.unwrap();
        assert!(repo.list_events(10, Some(&[id])).await.unwrap().is_empty());
        let all = repo.list_events(10, None).await.unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].source_id, None);
    }

    #[tokio::test]
    async fn events_are_filtered_by_source() {
        let repo = repo().await;
        let github = repo.find_forge(ForgeKind::Github).await.unwrap();
        let mut ids = Vec::new();
        for name in ["bat", "fd"] {
            let input = SourceInput {
                owner: "sharkdp".into(),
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
            ids.push(repo.create_source(github.id, input).await.unwrap().id);
        }
        let of = |source: Option<uuid::Uuid>, tag: &str| NewEvent {
            source_id: source,
            ..published(tag)
        };
        repo.record_events(vec![
            of(Some(ids[0]), "v1"),
            of(Some(ids[1]), "v2"),
            of(None, "v3"),
        ])
        .await
        .unwrap();

        let listed = repo.list_events(10, Some(&ids[..1])).await.unwrap();
        let tags: Vec<_> = listed.iter().map(|e| tag(&e.payload)).collect();
        assert_eq!(tags, ["v1"]);
        assert!(repo.list_events(10, Some(&[])).await.unwrap().is_empty());
        assert_eq!(repo.list_events(10, None).await.unwrap().len(), 3);

        let hour_ago = Utc::now() - chrono::Duration::hours(1);
        for (sources, expected) in [(Some(&[][..]), 0), (Some(&ids[..]), 2), (None, 3)] {
            let count = repo
                .count_events_since("release_published", hour_ago, sources)
                .await
                .unwrap();
            assert_eq!(count, expected);
        }
    }

    #[tokio::test]
    async fn events_older_than_the_cutoff_are_pruned() {
        let repo = repo().await;
        repo.record_events(vec![published("v1"), published("v2")])
            .await
            .unwrap();
        let hour_ago = Utc::now() - chrono::Duration::hours(1);
        assert_eq!(repo.prune_events(hour_ago).await.unwrap(), 0);
        let later = Utc::now() + chrono::Duration::seconds(1);
        assert_eq!(repo.prune_events(later).await.unwrap(), 2);
        assert!(repo.list_events(10, None).await.unwrap().is_empty());
    }
}

mod package_index {
    use chrono::{Duration, Utc};
    use shelf_core::model::{ForgeKind, PackageFormat};
    use shelf_core::package::{IndexState, PackageSummary, ParsedMeta, ParserVersions};
    use shelf_core::release::{AssetData, ReleaseData};
    use shelf_core::repository::{
        ForgeRepository, PackageMetaRepository, ReleaseRepository, SourceRepository,
    };
    use shelf_core::source::{SelectionRules, SourceInput};
    use uuid::Uuid;

    use super::repo;

    fn versions() -> ParserVersions {
        ParserVersions(vec![(PackageFormat::Deb, 1), (PackageFormat::Rpm, 1)])
    }

    fn asset(id: &str, sha: char, format: PackageFormat) -> AssetData {
        AssetData {
            forge_asset_id: id.into(),
            name: format!("{id}.{}", format.as_str()),
            size: 1000,
            sha256: sha.to_string().repeat(64),
            sha256_claimed: false,
            download_url: format!("https://example.test/{id}"),
            content_type: None,
            format,
        }
    }

    async fn source_with(
        repo: &shelf_persistence::SeaOrmRepository,
        name: &str,
        enabled: bool,
        assets: Vec<AssetData>,
    ) -> Uuid {
        let github = repo.find_forge(ForgeKind::Github).await.unwrap();
        let id = repo
            .create_source(
                github.id,
                SourceInput {
                    owner: "o".into(),
                    repo: name.into(),
                    enabled,
                    private: false,
                    rules: SelectionRules {
                        formats: vec![PackageFormat::Deb, PackageFormat::Rpm, PackageFormat::Apk],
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
            .id;
        let release = ReleaseData {
            forge_release_id: format!("{name}-1"),
            tag: "v1".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets,
        };
        repo.sync_releases(id, vec![release]).await.unwrap();
        id
    }

    fn parsed(name: &str) -> ParsedMeta {
        ParsedMeta {
            summary: PackageSummary {
                name: name.into(),
                version: "1.0".into(),
                arch: "amd64".into(),
            },
            data: format!(r#"{{"Package":"{name}"}}"#),
        }
    }

    /// The headers parsed from the former repository's files are forgotten
    /// by a move: the new one's files, even with the same digest, are read
    /// again.
    #[tokio::test]
    async fn a_move_forgets_the_headers_of_the_former_repository() {
        let repo = repo().await;
        let src = source_with(
            &repo,
            "former",
            true,
            vec![asset("a", 'a', PackageFormat::Deb)],
        )
        .await;
        let key = versions()
            .key(PackageFormat::Deb, &"a".repeat(64), src)
            .unwrap();
        repo.store_package_meta(&key, parsed("tool")).await.unwrap();
        assert!(matches!(
            repo.index_states(std::slice::from_ref(&key)).await.unwrap()[0],
            IndexState::Indexed(_)
        ));
        let source = repo.find_source(src).await.unwrap().unwrap();
        let input = SourceInput {
            owner: source.owner,
            repo: "new".into(),
            enabled: true,
            private: false,
            rules: source.rules,
            poll_interval_secs: source.poll_interval_secs,
        };
        repo.update_source(src, input).await.unwrap();
        assert_eq!(
            repo.index_states(std::slice::from_ref(&key)).await.unwrap(),
            [IndexState::Pending]
        );
        // Its files: still found for the snapshots listing them, never as
        // the source's current ones.
        let sha = "a".repeat(64);
        assert!(
            repo.find_asset_by_sha256(PackageFormat::Deb, &sha, &[src])
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            repo.find_current_asset_by_sha256(PackageFormat::Deb, &sha, &[src])
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn headers_of_old_parsers_or_gone_bytes_are_pruned_after_the_grace() {
        let repo = repo().await;
        let a = source_with(
            &repo,
            "a",
            true,
            vec![asset("a-deb", 'a', PackageFormat::Deb)],
        )
        .await;
        let key = |sha: char, version: u32| shelf_core::package::MetaKey {
            format: PackageFormat::Deb,
            parser_version: version,
            sha256: sha.to_string().repeat(64),
            scope: a,
        };
        repo.store_package_meta(&key('a', 1), parsed("kept"))
            .await
            .unwrap();
        repo.store_package_meta(&key('a', 0), parsed("old parser"))
            .await
            .unwrap();
        repo.store_package_meta(&key('z', 1), parsed("no asset"))
            .await
            .unwrap();

        let earlier = Utc::now() - Duration::hours(1);
        assert_eq!(
            repo.prune_package_meta(&versions(), earlier).await.unwrap(),
            0,
            "within the grace"
        );
        let later = Utc::now() + Duration::seconds(1);
        assert_eq!(
            repo.prune_package_meta(&versions(), later).await.unwrap(),
            2
        );
        assert!(repo.package_meta(&key('a', 1)).await.unwrap().is_some());
        assert!(repo.package_meta(&key('a', 0)).await.unwrap().is_none());
        assert!(repo.package_meta(&key('z', 1)).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn pending_jobs_skip_disabled_sources_unparsed_formats_and_duplicates() {
        let repo = repo().await;
        let a = source_with(
            &repo,
            "a",
            true,
            vec![
                asset("a-deb", 'a', PackageFormat::Deb),
                asset("a-rpm", 'b', PackageFormat::Rpm),
                asset("a-apk", 'c', PackageFormat::Apk),
            ],
        )
        .await;
        // Same bytes as a-deb in another source: its own job.
        let b = source_with(
            &repo,
            "b",
            true,
            vec![asset("b-deb", 'a', PackageFormat::Deb)],
        )
        .await;
        source_with(
            &repo,
            "off",
            false,
            vec![asset("off", 'd', PackageFormat::Deb)],
        )
        .await;

        let jobs = repo
            .pending_index_jobs(&versions(), Utc::now(), 10)
            .await
            .unwrap();
        let mut keys: Vec<String> = jobs.iter().map(|j| j.key.to_string()).collect();
        keys.sort();
        assert_eq!(keys, {
            let mut expected = [
                format!("deb/v1/{}@{a}", "a".repeat(64)),
                format!("deb/v1/{}@{b}", "a".repeat(64)),
                format!("rpm/v1/{}@{a}", "b".repeat(64)),
            ];
            expected.sort();
            expected
        });
        assert_eq!(
            repo.pending_index_jobs(&versions(), Utc::now(), 1)
                .await
                .unwrap()
                .len(),
            1
        );
    }

    /// A digest stands for its own source's file only: another source
    /// with it gets its own header, never the one parsed from the other's
    /// URL, and a claimed copy is never picked over a digest the forge
    /// computed.
    #[tokio::test]
    async fn claimed_digests_never_mix_sources() {
        let repo = repo().await;
        let claimed = |id: &str| AssetData {
            sha256_claimed: true,
            ..asset(id, 'a', PackageFormat::Deb)
        };
        let victim = source_with(&repo, "victim", true, vec![claimed("victim-deb")]).await;
        let attacker = source_with(&repo, "attacker", true, vec![claimed("attacker-deb")]).await;

        let jobs = repo
            .pending_index_jobs(&versions(), Utc::now(), 10)
            .await
            .unwrap();
        let mut scopes: Vec<_> = jobs.iter().map(|j| j.key.scope).collect();
        scopes.sort();
        let mut expected = vec![victim, attacker];
        expected.sort();
        assert_eq!(scopes, expected, "one header per source");
        let attacker_job = jobs.iter().find(|j| j.key.scope == attacker).unwrap();
        assert_eq!(attacker_job.repo, "attacker");
        assert!(attacker_job.download_url.ends_with("/attacker-deb"));
        repo.store_package_meta(&attacker_job.key, parsed("evil"))
            .await
            .unwrap();
        let victim_key = jobs
            .iter()
            .find(|j| j.key.scope == victim)
            .unwrap()
            .key
            .clone();
        assert_eq!(
            repo.index_states(std::slice::from_ref(&victim_key))
                .await
                .unwrap(),
            [IndexState::Pending]
        );
        assert_eq!(repo.package_meta(&victim_key).await.unwrap(), None);

        // Asked for by sha, the forge's digest comes first, however new.
        let verified = source_with(
            &repo,
            "verified",
            true,
            vec![asset("verified-deb", 'a', PackageFormat::Deb)],
        )
        .await;
        let (picked, source) = repo
            .find_asset_by_sha256(
                PackageFormat::Deb,
                &"a".repeat(64),
                &[attacker, verified, victim],
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!((source, picked.sha256_claimed), (verified, false));
        // Within a shelf's sources only, the oldest claimed copy.
        let (_, source) = repo
            .find_asset_by_sha256(PackageFormat::Deb, &"a".repeat(64), &[attacker, victim])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(source, victim);
        assert!(
            repo.find_asset_by_sha256(PackageFormat::Deb, &"a".repeat(64), &[])
                .await
                .unwrap()
                .is_none()
        );
    }

    /// A digest the forge computed comes first, even from a release gone
    /// from the forge list (its address may still work), before a live
    /// release that only claims it.
    #[tokio::test]
    async fn a_computed_digest_beats_a_live_claim() {
        let repo = repo().await;
        let verified = source_with(
            &repo,
            "verified",
            true,
            vec![asset("verified-deb", 'a', PackageFormat::Deb)],
        )
        .await;
        repo.sync_releases(verified, Vec::new()).await.unwrap();
        let mut claimed = asset("claimer-deb", 'a', PackageFormat::Deb);
        claimed.sha256_claimed = true;
        let claimer = source_with(&repo, "claimer", true, vec![claimed]).await;
        let (picked, source) = repo
            .find_asset_by_sha256(PackageFormat::Deb, &"a".repeat(64), &[claimer, verified])
            .await
            .unwrap()
            .unwrap();
        assert_eq!((source, picked.sha256_claimed), (verified, false));
        // Its copy stays: the live one only claims the digest.
        let later = Utc::now() + chrono::Duration::seconds(1);
        let listed = std::collections::HashSet::from(["a".repeat(64)]);
        assert_eq!(repo.prune_removed_assets(&listed, later).await.unwrap(), 0);

        // Within one source: a live copy only claiming the digest leaves the
        // removed computed copy; a live computed copy replaces a removed
        // claimed one.
        for (removed_claimed, live_claimed, deleted) in [(false, true, 0), (true, false, 1)] {
            let mut first = asset("first", 'b', PackageFormat::Deb);
            first.sha256_claimed = removed_claimed;
            let src = source_with(&repo, &format!("one-{deleted}"), true, vec![first]).await;
            let mut second = asset("second", 'b', PackageFormat::Deb);
            second.sha256_claimed = live_claimed;
            repo.sync_releases(
                src,
                vec![ReleaseData {
                    forge_release_id: format!("one-{deleted}-2"),
                    tag: "v2".into(),
                    name: None,
                    prerelease: false,
                    published_at: Utc::now(),
                    assets: vec![second],
                }],
            )
            .await
            .unwrap();
            let later = Utc::now() + chrono::Duration::seconds(1);
            let listed = std::collections::HashSet::from(["a".repeat(64), "b".repeat(64)]);
            assert_eq!(
                repo.prune_removed_assets(&listed, later).await.unwrap(),
                deleted,
                "removed claimed {removed_claimed}, live claimed {live_claimed}"
            );
        }
    }

    /// The recipe warning names the sources whose own files carry the
    /// name, not those merely claiming the same digest.
    #[tokio::test]
    async fn a_name_is_published_by_the_source_whose_header_has_it() {
        use shelf_core::repository::RecipeRepository;
        let repo = repo().await;
        let mine = source_with(&repo, "mine", true, vec![]).await;
        let victim = source_with(
            &repo,
            "victim",
            true,
            vec![asset("v", 'a', PackageFormat::Deb)],
        )
        .await;
        let claimer = source_with(
            &repo,
            "claimer",
            true,
            vec![asset("c", 'a', PackageFormat::Deb)],
        )
        .await;
        let key = |source| {
            versions()
                .key(PackageFormat::Deb, &"a".repeat(64), source)
                .unwrap()
        };
        repo.store_package_meta(&key(victim), parsed("tool"))
            .await
            .unwrap();
        repo.store_package_meta(&key(claimer), parsed("other"))
            .await
            .unwrap();
        assert_eq!(
            repo.sources_publishing("tool", mine).await.unwrap(),
            [(victim, "o/victim".to_owned())]
        );
        assert_eq!(
            repo.sources_publishing("other", mine).await.unwrap(),
            [(claimer, "o/claimer".to_owned())]
        );
        assert!(
            repo.sources_publishing("tool", victim)
                .await
                .unwrap()
                .is_empty()
        );
        repo.sync_releases(victim, Vec::new()).await.unwrap();
        assert!(
            repo.sources_publishing("tool", mine)
                .await
                .unwrap()
                .is_empty(),
            "its release left the forge"
        );
    }

    #[tokio::test]
    async fn stored_headers_are_no_longer_pending_until_the_parser_changes() {
        let repo = repo().await;
        source_with(
            &repo,
            "a",
            true,
            vec![asset("a-deb", 'a', PackageFormat::Deb)],
        )
        .await;
        let job = repo
            .pending_index_jobs(&versions(), Utc::now(), 10)
            .await
            .unwrap()
            .remove(0);

        repo.store_package_meta(&job.key, parsed("tool"))
            .await
            .unwrap();
        assert!(
            repo.pending_index_jobs(&versions(), Utc::now(), 10)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            repo.package_meta(&job.key).await.unwrap().as_deref(),
            Some(r#"{"Package":"tool"}"#)
        );
        assert_eq!(
            repo.index_states(std::slice::from_ref(&job.key))
                .await
                .unwrap(),
            [IndexState::Indexed(parsed("tool").summary)]
        );

        let bumped = ParserVersions(vec![(PackageFormat::Deb, 2)]);
        let jobs = repo
            .pending_index_jobs(&bumped, Utc::now(), 10)
            .await
            .unwrap();
        assert_eq!(jobs[0].key.parser_version, 2);
    }

    #[tokio::test]
    async fn transient_failures_give_up_after_the_last_attempt() {
        let repo = repo().await;
        source_with(
            &repo,
            "a",
            true,
            vec![asset("net", 'a', PackageFormat::Deb)],
        )
        .await;
        let key = repo
            .pending_index_jobs(&versions(), Utc::now(), 10)
            .await
            .unwrap()[0]
            .key
            .clone();
        let mut now = Utc::now();
        for attempt in 1..=shelf_core::package::MAX_INDEX_ATTEMPTS {
            repo.record_index_failure(&key, "timeout", true, now)
                .await
                .unwrap();
            let state = repo
                .index_states(std::slice::from_ref(&key))
                .await
                .unwrap()
                .remove(0);
            let IndexState::Failed { retry_at, .. } = state else {
                panic!("{state:?}")
            };
            assert_eq!(
                retry_at.is_some(),
                attempt < shelf_core::package::MAX_INDEX_ATTEMPTS,
                "attempt {attempt}"
            );
            now += Duration::hours(7);
        }
        // Treated as invalid: no longer pending.
        assert!(
            repo.pending_index_jobs(&versions(), now, 10)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn failures_are_retried_with_backoff_or_never() {
        let repo = repo().await;
        source_with(
            &repo,
            "a",
            true,
            vec![
                asset("net", 'a', PackageFormat::Deb),
                asset("bad", 'b', PackageFormat::Deb),
            ],
        )
        .await;
        let now = Utc::now();
        let jobs = repo.pending_index_jobs(&versions(), now, 10).await.unwrap();
        let net = jobs
            .iter()
            .find(|j| j.download_url.ends_with("net"))
            .unwrap()
            .key
            .clone();
        let bad = jobs
            .iter()
            .find(|j| j.download_url.ends_with("bad"))
            .unwrap()
            .key
            .clone();

        repo.record_index_failure(&net, "network error", true, now)
            .await
            .unwrap();
        repo.record_index_failure(&bad, "not an ar archive", false, now)
            .await
            .unwrap();
        assert!(
            repo.pending_index_jobs(&versions(), now, 10)
                .await
                .unwrap()
                .is_empty()
        );

        // First retry after one minute, the next one after two more.
        let later = now + Duration::seconds(61);
        let due = repo
            .pending_index_jobs(&versions(), later, 10)
            .await
            .unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].key, net);
        repo.record_index_failure(&net, "network error", true, later)
            .await
            .unwrap();
        let states = repo
            .index_states(&[net.clone(), bad.clone()])
            .await
            .unwrap();
        match &states[0] {
            IndexState::Failed {
                retry_at: Some(at), ..
            } => {
                assert_eq!(at.timestamp(), (later + Duration::minutes(2)).timestamp());
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            states[1],
            IndexState::Failed {
                error: "not an ar archive".into(),
                retry_at: None
            }
        );

        // A success replaces the failure.
        repo.store_package_meta(&net, parsed("tool")).await.unwrap();
        assert!(matches!(
            repo.index_states(std::slice::from_ref(&net)).await.unwrap()[0],
            IndexState::Indexed(_)
        ));
        assert_eq!(
            repo.index_states(&[versions()
                .key(PackageFormat::Rpm, "x", Uuid::nil())
                .unwrap()])
                .await
                .unwrap(),
            [IndexState::Pending]
        );
    }
}

mod signing_keys {
    use shelf_core::repository::SigningKeyRepository;
    use shelf_core::signing::NewSigningKey;

    use super::repo;

    fn key(fingerprint: &str) -> NewSigningKey {
        NewSigningKey {
            fingerprint: fingerprint.into(),
            algorithm: "ed25519".into(),
            public_key: format!("public {fingerprint}"),
            secret_key: format!("secret {fingerprint}"),
            created_at: None,
        }
    }

    #[tokio::test]
    async fn the_instance_key_is_stored_and_replaced() {
        let repo = repo().await;
        assert!(repo.instance_signing_key().await.unwrap().is_none());

        let first = repo.save_instance_signing_key(key("AAAA")).await.unwrap();
        assert_eq!(
            repo.instance_signing_key().await.unwrap(),
            Some(first.clone())
        );
        assert!(!format!("{first:?}").contains("secret AAAA"));

        repo.save_instance_signing_key(key("BBBB")).await.unwrap();
        let current = repo.instance_signing_key().await.unwrap().unwrap();
        assert_eq!(current.fingerprint, "BBBB");
        assert_eq!(current.secret_key, "secret BBBB");
    }
}

mod shelves {
    use chrono::{Duration, Utc};
    use shelf_core::model::{Channel, ForgeKind, PackageFormat, ShelfFormat, Visibility};
    use shelf_core::package::{PackageSummary, ParsedMeta, ParserVersions};
    use shelf_core::release::{AssetData, ReleaseData};
    use shelf_core::repository::{
        ForgeRepository, PackageMetaRepository, ReleaseRepository, ShelfRepository,
        SourceRepository,
    };
    use shelf_core::shelf::shelf_content;
    use shelf_core::source::{SelectionRules, SourceInput};

    use super::repo;

    #[tokio::test]
    async fn one_default_shelf_per_format_is_seeded() {
        let repo = repo().await;
        let shelves = repo.list_shelves().await.unwrap();
        let formats: Vec<_> = shelves.iter().map(|s| s.format).collect();
        assert_eq!(
            formats,
            [
                ShelfFormat::Alpine,
                ShelfFormat::AppImage,
                ShelfFormat::Apt,
                ShelfFormat::Arch,
                ShelfFormat::Fdroid,
                ShelfFormat::Rpm
            ]
        );
        assert!(
            shelves
                .iter()
                .all(|s| s.slug == "default" && s.auto_include)
        );
        let visibility: Vec<_> = shelves.iter().map(|s| s.visibility).collect();
        assert_eq!(
            visibility,
            [
                Visibility::Private,
                Visibility::Private,
                Visibility::Public,
                Visibility::Private,
                Visibility::Public,
                Visibility::Public
            ]
        );
        let apt = repo
            .find_shelf(ShelfFormat::Apt, "default")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(apt.id, shelves[2].id);
        assert!(
            repo.find_shelf(ShelfFormat::Apt, "nope")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn content_aggregates_sources_by_format_and_channel() {
        let repo = repo().await;
        let github = repo.find_forge(ForgeKind::Github).await.unwrap();
        let versions = ParserVersions(vec![(PackageFormat::Deb, 1), (PackageFormat::Rpm, 1)]);
        let mut shas = Vec::new();
        for (name, formats) in [
            ("both", vec![PackageFormat::Deb, PackageFormat::Rpm]),
            ("rpm-only", vec![PackageFormat::Rpm]),
        ] {
            let source = repo
                .create_source(
                    github.id,
                    SourceInput {
                        owner: "o".into(),
                        repo: name.into(),
                        enabled: true,
                        private: false,
                        rules: SelectionRules {
                            formats,
                            architectures: vec![],
                            include_pattern: None,
                            exclude_pattern: None,
                            keep_releases: None,
                            include_prereleases: true,
                        },
                        poll_interval_secs: 3600,
                    },
                )
                .await
                .unwrap();
            let release = |tag: &str, prerelease: bool, age: i64| {
                let sha = format!("{name}-{tag}")
                    .bytes()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>();
                let sha = format!("{sha:0<64}");
                ReleaseData {
                    forge_release_id: tag.into(),
                    tag: tag.into(),
                    name: None,
                    prerelease,
                    published_at: Utc::now() - Duration::days(age),
                    assets: vec![AssetData {
                        forge_asset_id: tag.into(),
                        name: format!("{name}-{tag}.deb"),
                        size: 10,
                        sha256: sha,
                        sha256_claimed: false,
                        download_url: String::new(),
                        content_type: None,
                        format: PackageFormat::Deb,
                    }],
                }
            };
            let releases = vec![release("v2-rc", true, 1), release("v1", false, 5)];
            for r in &releases {
                shas.push((r.assets[0].sha256.clone(), source.id));
            }
            repo.sync_releases(source.id, releases).await.unwrap();
        }
        let apt = repo
            .find_shelf(ShelfFormat::Apt, "default")
            .await
            .unwrap()
            .unwrap();
        let content = |channel| {
            let repo = &repo;
            let apt = &apt;
            let versions = &versions;
            async move {
                shelf_content(apt, channel, versions, repo, repo, repo, repo)
                    .await
                    .unwrap()
            }
        };

        // Nothing indexed yet: the shelf waits (rpm-only is not an apt source).
        let stable = content(Channel::Stable).await;
        assert_eq!((stable.packages.len(), stable.pending), (0, 1));

        for (sha, source) in &shas[..2] {
            let key = versions.key(PackageFormat::Deb, sha, *source).unwrap();
            let meta = ParsedMeta {
                summary: PackageSummary {
                    name: "both".into(),
                    version: sha[..4].into(),
                    arch: "amd64".into(),
                },
                data: "{}".into(),
            };
            repo.store_package_meta(&key, meta).await.unwrap();
        }
        let stable = content(Channel::Stable).await;
        assert!(stable.is_complete());
        assert_eq!(
            stable
                .packages
                .iter()
                .map(|p| p.tag.as_str())
                .collect::<Vec<_>>(),
            ["v1"]
        );
        assert_eq!(stable.packages[0].repo, "o/both");
        let pre = content(Channel::Prerelease).await;
        assert_eq!(pre.packages.len(), 2);
    }
}

mod snapshots {
    use shelf_core::model::{Channel, ShelfFormat};
    use shelf_core::repository::{ShelfRepository, SnapshotRepository};
    use shelf_core::snapshot::NewSnapshot;

    use super::repo;

    #[tokio::test]
    async fn the_last_published_snapshot_is_current_and_blobs_are_shared() {
        let repo = repo().await;
        let apt = repo
            .find_shelf(ShelfFormat::Apt, "default")
            .await
            .unwrap()
            .unwrap();
        assert!(
            repo.current_snapshot(apt.id, Channel::Stable)
                .await
                .unwrap()
                .is_none()
        );

        let snap = |fingerprint: &str, release: &str| NewSnapshot {
            valid_until: None,
            shelf_id: apt.id,
            channel: Channel::Stable,
            fingerprint: fingerprint.into(),
            packages: 3,
            files: vec![
                ("dists/stable/Release".into(), release.as_bytes().to_vec()),
                (
                    "dists/stable/main/binary-amd64/Packages".into(),
                    b"Package: x\n".to_vec(),
                ),
                (
                    "dists/stable/main/binary-amd64/by-hash/SHA256/x".into(),
                    b"Package: x\n".to_vec(),
                ),
            ],
        };
        let first = repo
            .publish_snapshot(snap("f1", "Release one"))
            .await
            .unwrap();
        assert_eq!(first.files.len(), 3);
        assert_eq!(first.packages, 3);
        let packages_sha = first.files["dists/stable/main/binary-amd64/Packages"].clone();
        assert_eq!(
            first.files["dists/stable/main/binary-amd64/by-hash/SHA256/x"],
            packages_sha
        );

        let second = repo
            .publish_snapshot(snap("f2", "Release two"))
            .await
            .unwrap();
        let current = repo
            .current_snapshot(apt.id, Channel::Stable)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(current, second);
        assert_eq!(current.fingerprint, "f2");
        // Unchanged files share their blob; the old Release stays reachable.
        assert_eq!(
            second.files["dists/stable/main/binary-amd64/Packages"],
            packages_sha
        );
        let old_release = &first.files["dists/stable/Release"];
        assert_eq!(
            repo.blob(old_release).await.unwrap().unwrap(),
            b"Release one"
        );
        assert!(repo.blob(&"0".repeat(64)).await.unwrap().is_none());
        // Other channels are independent.
        assert!(
            repo.current_snapshot(apt.id, Channel::Prerelease)
                .await
                .unwrap()
                .is_none()
        );

        // Signed again in place: the same snapshot, new files and dates.
        // PostgreSQL truncates the column to microseconds.
        assert_eq!(
            second.signed_at.timestamp_micros(),
            second.published_at.timestamp_micros()
        );
        let signed = chrono::Utc::now() + chrono::Duration::days(1);
        let until = signed + chrono::Duration::days(8);
        repo.resign_snapshot(
            second.id,
            vec![
                ("dists/stable/Release".into(), b"Release two again".to_vec()),
                (
                    "dists/stable/main/binary-amd64/Packages".into(),
                    b"Package: x\n".to_vec(),
                ),
            ],
            signed,
            Some(until),
        )
        .await
        .unwrap();
        let resigned = repo
            .current_snapshot(apt.id, Channel::Stable)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(resigned.id, second.id);
        assert_eq!(resigned.published_at, second.published_at);
        assert_eq!(resigned.signed_at.timestamp(), signed.timestamp());
        assert_eq!(
            resigned.valid_until.map(|u| u.timestamp()),
            Some(until.timestamp())
        );
        assert_eq!(
            repo.blob(&resigned.files["dists/stable/Release"])
                .await
                .unwrap()
                .unwrap(),
            b"Release two again"
        );
        assert!(matches!(
            repo.resign_snapshot(uuid::Uuid::now_v7(), vec![], signed, None)
                .await,
            Err(shelf_core::repository::PersistenceError::NotFound)
        ));
    }
    #[tokio::test]
    async fn pruning_keeps_the_last_snapshots_of_each_channel_and_their_blobs() {
        let repo = repo().await;
        let apt = repo
            .find_shelf(ShelfFormat::Apt, "default")
            .await
            .unwrap()
            .unwrap();
        let snap = |channel: Channel, release: String| NewSnapshot {
            valid_until: None,
            shelf_id: apt.id,
            channel,
            fingerprint: release.clone(),
            packages: 1,
            files: vec![
                ("Release".into(), release.into_bytes()),
                ("Packages".into(), b"shared".to_vec()),
            ],
        };
        let mut stable = Vec::new();
        for i in 0..5 {
            stable.push(
                repo.publish_snapshot(snap(Channel::Stable, format!("stable {i}")))
                    .await
                    .unwrap(),
            );
        }
        let pre = repo
            .publish_snapshot(snap(Channel::Prerelease, "pre".into()))
            .await
            .unwrap();

        let summary = repo.prune_snapshots(2).await.unwrap();
        assert_eq!((summary.snapshots, summary.blobs), (3, 3));
        // The two newest stable releases and the prerelease one stay.
        for kept in [&stable[3], &stable[4], &pre] {
            assert!(repo.blob(&kept.files["Release"]).await.unwrap().is_some());
        }
        for gone in &stable[..3] {
            assert!(repo.blob(&gone.files["Release"]).await.unwrap().is_none());
        }
        assert!(repo.blob(&pre.files["Packages"]).await.unwrap().is_some());
        assert_eq!(
            repo.current_snapshot(apt.id, Channel::Stable)
                .await
                .unwrap()
                .unwrap(),
            stable[4]
        );
        // Nothing more to do.
        assert_eq!(repo.prune_snapshots(2).await.unwrap(), Default::default());
    }

    /// On PostgreSQL, the pruning waits for publications in flight and they
    /// wait for it: a reused blob is never deleted under a new manifest.
    #[tokio::test]
    async fn pruning_and_publishing_exclude_each_other_on_postgres() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        use std::time::Duration;
        let repo = repo().await;
        if repo.connection().get_database_backend() != sea_orm::DbBackend::Postgres {
            return;
        }
        let apt = repo
            .find_shelf(ShelfFormat::Apt, "default")
            .await
            .unwrap()
            .unwrap();
        let hold = |function: &'static str| {
            let conn = repo.connection().clone();
            async move {
                let txn = conn.begin().await.unwrap();
                txn.execute_unprepared(&format!(
                    "SELECT {function}({})",
                    shelf_persistence::BLOB_LOCK
                ))
                .await
                .unwrap();
                txn
            }
        };
        let blocked = |task: &tokio::task::JoinHandle<()>| !task.is_finished();

        let publication = hold("pg_advisory_xact_lock_shared").await;
        let pruning = {
            let repo = repo.clone();
            tokio::spawn(async move {
                repo.prune_snapshots(1).await.unwrap();
            })
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(blocked(&pruning), "the pruning waits for the publication");
        publication.commit().await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), pruning)
            .await
            .unwrap()
            .unwrap();

        let pruning = hold("pg_advisory_xact_lock").await;
        let publish = {
            let repo = repo.clone();
            tokio::spawn(async move {
                repo.publish_snapshot(NewSnapshot {
                    valid_until: None,
                    shelf_id: apt.id,
                    channel: Channel::Stable,
                    fingerprint: "f".into(),
                    packages: 0,
                    files: vec![("Release".into(), b"r".to_vec())],
                })
                .await
                .unwrap();
            })
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(blocked(&publish), "the publication waits for the pruning");
        pruning.commit().await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), publish)
            .await
            .unwrap()
            .unwrap();
    }
}

mod read_tokens {
    use chrono::Utc;
    use shelf_core::access::{Object, Subject};
    use shelf_core::model::{GrantLevel, Role, ShelfFormat, Visibility};
    use shelf_core::repository::{
        AccessRepository, PersistenceError, ReadTokenRepository, ShelfRepository, UserRepository,
    };
    use shelf_core::token::NewReadToken;
    use shelf_core::user::NewUser;

    use super::repo;

    #[tokio::test]
    async fn tokens_carry_a_read_grant_until_revoked() {
        let repo = repo().await;
        let admin = repo
            .create_user(NewUser {
                username: "admin".into(),
                display_name: "Admin".into(),
                password_hash: "x".into(),
                role: Role::Admin,
            })
            .await
            .unwrap();
        let token = repo
            .create_read_token(NewReadToken {
                name: "ci".into(),
                created_by: admin.id,
                token_hash: "h1".into(),
                expires_at: None,
                shelf_ids: vec![],
            })
            .await
            .unwrap();
        assert_eq!(
            repo.find_read_token_by_hash("h1").await.unwrap(),
            Some(token.clone())
        );
        assert!(repo.find_read_token_by_hash("h2").await.unwrap().is_none());
        let grants = repo.list_grants().await.unwrap();
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].subject, Subject::Token(token.id));
        assert_eq!(
            (grants[0].object, grants[0].level),
            (Object::Instance, GrantLevel::Read)
        );

        let at = Utc::now();
        repo.touch_read_token(token.id, at).await.unwrap();
        let listed = repo.list_read_tokens().await.unwrap();
        assert_eq!(listed[0].last_used_at.unwrap().timestamp(), at.timestamp());

        let revoked = repo.revoke_read_token(token.id, at).await.unwrap();
        assert!(revoked.revoked_at.is_some());
        assert!(repo.list_grants().await.unwrap().is_empty());
        assert_eq!(
            repo.revoke_read_token(uuid::Uuid::now_v7(), at)
                .await
                .unwrap_err(),
            PersistenceError::NotFound
        );
    }

    #[tokio::test]
    async fn shelf_visibility_changes() {
        let repo = repo().await;
        let apt = repo
            .find_shelf(ShelfFormat::Apt, "default")
            .await
            .unwrap()
            .unwrap();
        let updated = repo
            .set_shelf_visibility(apt.id, Visibility::Private)
            .await
            .unwrap();
        assert_eq!(updated.visibility, Visibility::Private);
        let access = repo.list_shelf_access().await.unwrap();
        assert!(
            access
                .iter()
                .any(|a| a.id == apt.id && a.visibility == Visibility::Private)
        );
        assert_eq!(
            repo.set_shelf_visibility(uuid::Uuid::now_v7(), Visibility::Public)
                .await
                .unwrap_err(),
            PersistenceError::NotFound
        );
    }
}

mod concurrency {
    use chrono::Utc;
    use shelf_core::model::{Channel, ShelfFormat};
    use shelf_core::repository::{ShelfRepository, SnapshotRepository};
    use shelf_core::snapshot::NewSnapshot;

    /// A file-backed SQLite database shared by several connections, like
    /// production (an in-memory one has a single connection).
    #[tokio::test]
    async fn concurrent_publications_of_the_same_blobs_all_succeed() {
        let dir = std::env::temp_dir().join(format!("forgeshelf-conc-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("sqlite://{}?mode=rwc", dir.join("db.sqlite").display());
        let conn = shelf_persistence::connect(&url).await.unwrap();
        shelf_persistence::run_migrations(&conn).await.unwrap();
        let repo = shelf_persistence::SeaOrmRepository::new(conn);
        let apt = repo
            .find_shelf(ShelfFormat::Apt, "default")
            .await
            .unwrap()
            .unwrap();

        let tasks: Vec<_> = (0..8)
            .map(|i| {
                let repo = repo.clone();
                tokio::spawn(async move {
                    repo.publish_snapshot(NewSnapshot {
                        valid_until: None,
                        shelf_id: apt.id,
                        channel: Channel::Stable,
                        fingerprint: format!("f{i}"),
                        packages: 0,
                        files: vec![
                            (
                                "dists/stable/main/binary-all/Packages".into(),
                                b"shared".to_vec(),
                            ),
                            (
                                "dists/stable/Release".into(),
                                format!("Release {i} {}", Utc::now()).into_bytes(),
                            ),
                        ],
                    })
                    .await
                })
            })
            .collect();
        for t in tasks {
            t.await.unwrap().unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

mod cache_entries {
    use chrono::{Duration, Utc};
    use shelf_core::cache::CacheOrigin;
    use shelf_core::model::{ForgeKind, PackageFormat};
    use shelf_core::repository::{CacheRepository, ForgeRepository, SourceRepository};
    use shelf_core::source::{SelectionRules, SourceInput};
    use uuid::Uuid;

    use super::repo;

    fn origin(repo: &str) -> CacheOrigin {
        CacheOrigin {
            forge_id: Uuid::nil(),
            owner: "o".into(),
            repo: repo.into(),
        }
    }

    #[tokio::test]
    async fn an_entry_hit_since_it_was_listed_is_not_evicted() {
        let repo = repo().await;
        let sha = "a".repeat(64);
        let t0 = Utc::now();
        let listed = repo
            .commit_cache_entry(&sha, 1234, "packages/aa/x", &origin("a"), t0)
            .await
            .unwrap();
        assert!(
            !repo
                .record_cache_hit(&sha, "packages/aa/other", t0)
                .await
                .unwrap(),
            "another blob: not this entry"
        );
        assert!(
            repo.record_cache_hit(&sha, "packages/aa/x", t0)
                .await
                .unwrap()
        );
        assert!(
            !repo
                .evict_cache_entry(&sha, "packages/aa/x", listed.hit_count)
                .await
                .unwrap()
        );
        assert!(
            repo.evict_cache_entry(&sha, "packages/aa/x", listed.hit_count + 1)
                .await
                .unwrap()
        );
        assert!(
            !repo
                .record_cache_hit(&sha, "packages/aa/x", t0)
                .await
                .unwrap(),
            "gone: the request downloads again"
        );
    }

    #[tokio::test]
    async fn entries_are_committed_hit_and_deleted() {
        let repo = repo().await;
        let sha = "a".repeat(64);
        assert!(repo.find_cache_entry(&sha).await.unwrap().is_none());

        let t0 = Utc::now();
        let entry = repo
            .commit_cache_entry(&sha, 1234, "packages/aa/x", &origin("a"), t0)
            .await
            .unwrap();
        assert_eq!((entry.size, entry.hit_count), (1234, 0));
        // A second verified copy keeps the first.
        let again = repo
            .commit_cache_entry(&sha, 1234, "packages/aa/y", &origin("a"), t0)
            .await
            .unwrap();
        assert_eq!(again.storage_key, "packages/aa/x");

        let t1 = t0 + Duration::minutes(5);
        repo.record_cache_hit(&sha, "packages/aa/x", t1)
            .await
            .unwrap();
        repo.record_cache_hit(&sha, "packages/aa/x", t1)
            .await
            .unwrap();
        let entry = repo.find_cache_entry(&sha).await.unwrap().unwrap();
        assert_eq!(entry.hit_count, 2);
        assert_eq!(entry.last_access_at.timestamp(), t1.timestamp());

        // Only the entry still pointing at that blob.
        assert!(
            !repo
                .delete_cache_entry(&sha, "packages/aa/y")
                .await
                .unwrap()
        );
        assert!(repo.find_cache_entry(&sha).await.unwrap().is_some());
        assert!(
            repo.delete_cache_entry(&sha, "packages/aa/x")
                .await
                .unwrap()
        );
        assert!(repo.find_cache_entry(&sha).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_entry_is_found_only_for_the_origins_that_verified_it() {
        let repo = repo().await;
        let sha = "a".repeat(64);
        let t0 = Utc::now();
        repo.commit_cache_entry(&sha, 1234, "packages/aa/x", &origin("a"), t0)
            .await
            .unwrap();
        let found = |o: CacheOrigin| {
            let (repo, sha) = (repo.clone(), sha.clone());
            async move { repo.find_proven_cache_entry(&sha, &o).await.unwrap() }
        };
        assert!(found(origin("a")).await.is_some());
        assert!(found(origin("b")).await.is_none());
        let elsewhere = CacheOrigin {
            forge_id: Uuid::now_v7(),
            ..origin("a")
        };
        assert!(found(elsewhere).await.is_none(), "same names, other forge");

        // b verifies the same bytes later: it shares the first blob, dated
        // from its own proof.
        let t1 = t0 + Duration::hours(2);
        let shared = repo
            .commit_cache_entry(&sha, 1234, "packages/aa/y", &origin("b"), t1)
            .await
            .unwrap();
        assert_eq!(shared.storage_key, "packages/aa/x");
        let theirs = found(origin("b")).await.unwrap();
        assert_eq!(theirs.storage_key, "packages/aa/x");
        assert_eq!(theirs.created_at.timestamp(), t1.timestamp());
        assert_eq!(
            found(origin("a")).await.unwrap().created_at.timestamp(),
            t0.timestamp()
        );
        let proofs = repo
            .list_cache_proofs(std::slice::from_ref(&sha))
            .await
            .unwrap();
        assert_eq!(proofs.len(), 2);

        // The proofs go with their entry.
        repo.delete_cache_entry(&sha, "packages/aa/x")
            .await
            .unwrap();
        assert!(repo.list_cache_proofs(&[sha]).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn proofs_of_unwatched_origins_are_pruned_and_unproven_entries_found() {
        let repo = repo().await;
        let github = repo.find_forge(ForgeKind::Github).await.unwrap();
        let source = repo
            .create_source(
                github.id,
                SourceInput {
                    owner: "o".into(),
                    repo: "watched".into(),
                    enabled: true,
                    private: true,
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
            .unwrap();
        let watched = CacheOrigin {
            forge_id: github.id,
            owner: "o".into(),
            repo: "watched".into(),
        };
        let gone = CacheOrigin {
            repo: "gone".into(),
            ..watched.clone()
        };
        let (both, alone) = ("b".repeat(64), "c".repeat(64));
        let t0 = Utc::now();
        for (sha, key, o) in [
            (&both, "packages/bb/x", &watched),
            (&both, "packages/bb/y", &gone),
            (&alone, "packages/cc/x", &gone),
        ] {
            repo.commit_cache_entry(sha, 1, key, o, t0).await.unwrap();
        }
        assert!(repo.list_unproven_cache_entries().await.unwrap().is_empty());
        assert!(
            !repo
                .delete_unproven_cache_entry(&alone, "packages/cc/x")
                .await
                .unwrap(),
            "proven"
        );

        assert_eq!(repo.prune_cache_proofs().await.unwrap(), 2);
        let unproven: Vec<String> = repo
            .list_unproven_cache_entries()
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.sha256)
            .collect();
        assert_eq!(unproven, std::slice::from_ref(&alone));
        assert!(
            repo.find_proven_cache_entry(&both, &watched)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            repo.delete_unproven_cache_entry(&alone, "packages/cc/x")
                .await
                .unwrap()
        );
        assert!(
            !repo
                .delete_unproven_cache_entry(&both, "packages/bb/x")
                .await
                .unwrap()
        );

        // Its source deleted, the last proof goes at once.
        repo.delete_source(source.id).await.unwrap();
        assert_eq!(repo.prune_cache_proofs().await.unwrap(), 0);
        assert_eq!(repo.list_unproven_cache_entries().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn proofs_go_when_their_forge_or_source_points_elsewhere() {
        let repo = repo().await;
        let github = repo.find_forge(ForgeKind::Github).await.unwrap();
        let lab = repo
            .upsert_forge(ForgeKind::Forgejo, "codeberg", "https://codeberg.org")
            .await
            .unwrap();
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
        let mut ids = Vec::new();
        for (forge, name) in [
            (github.id, "renamed"),
            (github.id, "deleted"),
            (github.id, "kept"),
            (lab.id, "lab"),
        ] {
            ids.push(repo.create_source(forge, input(name)).await.unwrap().id);
            let origin = CacheOrigin {
                forge_id: forge,
                owner: "o".into(),
                repo: name.into(),
            };
            repo.commit_cache_entry(&"e".repeat(64), 1, "packages/ee/e", &origin, Utc::now())
                .await
                .unwrap();
        }
        let left = || {
            let repo = repo.clone();
            async move {
                let mut names: Vec<String> = repo
                    .list_cache_proofs(&["e".repeat(64)])
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|(_, o)| o.repo)
                    .collect();
                names.sort();
                names
            }
        };
        // Nothing changed: kept.
        repo.upsert_forge(ForgeKind::Forgejo, "codeberg", "https://codeberg.org")
            .await
            .unwrap();
        repo.update_source(ids[2], input("kept")).await.unwrap();
        assert_eq!(left().await, ["deleted", "kept", "lab", "renamed"]);

        repo.upsert_forge(ForgeKind::Forgejo, "codeberg", "https://elsewhere.example")
            .await
            .unwrap();
        assert_eq!(left().await, ["deleted", "kept", "renamed"]);
        repo.update_source(ids[0], input("moved")).await.unwrap();
        assert_eq!(left().await, ["deleted", "kept"]);
        repo.delete_source(ids[1]).await.unwrap();
        assert_eq!(left().await, ["kept"]);
    }

    /// A change whose proofs cannot be forgotten is not made: the next
    /// attempt (for a forge, the next start) does both.
    #[tokio::test]
    async fn a_change_is_undone_when_its_proofs_cannot_be_forgotten() {
        use sea_orm::ConnectionTrait;
        let repo = repo().await;
        let lab = repo
            .upsert_forge(ForgeKind::Forgejo, "codeberg", "https://codeberg.org")
            .await
            .unwrap();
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
        let source = repo.create_source(lab.id, input("app")).await.unwrap();
        repo.connection()
            .execute_unprepared("DROP TABLE cache_proofs")
            .await
            .unwrap();

        assert!(
            repo.upsert_forge(ForgeKind::Forgejo, "codeberg", "https://elsewhere.example")
                .await
                .is_err()
        );
        assert!(repo.update_source(source.id, input("moved")).await.is_err());
        assert!(repo.delete_source(source.id).await.is_err());
        let forge = repo
            .list_forges()
            .await
            .unwrap()
            .into_iter()
            .find(|f| f.id == lab.id)
            .unwrap();
        assert_eq!(forge.base_url, "https://codeberg.org");
        let kept = repo.find_source(source.id).await.unwrap().unwrap();
        assert_eq!(kept.repo, "app");
    }

    #[tokio::test]
    async fn entries_are_listed_least_recently_used_first() {
        let repo = repo().await;
        let t0 = Utc::now();
        for (sha, at) in [("b", t0), ("a", t0 - Duration::days(1)), ("c", t0)] {
            repo.commit_cache_entry(&sha.repeat(64), 1, sha, &origin("a"), at)
                .await
                .unwrap();
        }
        repo.record_cache_hit(&"b".repeat(64), "b", t0 + Duration::hours(1))
            .await
            .unwrap();
        let order: Vec<String> = repo
            .list_cache_entries()
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.storage_key)
            .collect();
        assert_eq!(order, ["a", "c", "b"]);
    }
}

mod tasks {
    use chrono::{Duration, Utc};
    use shelf_core::model::TaskStatus;
    use shelf_core::repository::TaskRepository;
    use shelf_core::task::{Task, TaskLogLine};
    use uuid::Uuid;

    use super::repo;

    fn task(kind: &str, started: chrono::DateTime<Utc>) -> Task {
        Task {
            id: Uuid::now_v7(),
            kind: kind.into(),
            status: TaskStatus::Failed,
            source_id: None,
            started_at: started,
            finished_at: Some(started + Duration::seconds(2)),
            summary: Some("did things".into()),
            error: Some("boom".into()),
            logs: vec![TaskLogLine {
                at: started,
                level: "warn",
                message: "careful".into(),
            }],
        }
    }

    #[tokio::test]
    async fn tasks_are_stored_listed_newest_first_and_pruned() {
        let repo = repo().await;
        let now = Utc::now();
        let old = task("poll", now - Duration::days(10));
        let new = task("publish", now);
        repo.save_task(&old).await.unwrap();
        repo.save_task(&new).await.unwrap();

        let listed = repo.list_tasks(10).await.unwrap();
        assert_eq!(
            listed.iter().map(|t| t.kind.as_str()).collect::<Vec<_>>(),
            ["publish", "poll"]
        );
        let found = repo.find_task(new.id).await.unwrap().unwrap();
        assert_eq!(found.logs, new.logs);
        assert_eq!(
            (found.summary.as_deref(), found.error.as_deref()),
            (Some("did things"), Some("boom"))
        );
        assert_eq!(found.status, TaskStatus::Failed);

        assert_eq!(repo.prune_tasks(now - Duration::days(7)).await.unwrap(), 1);
        assert!(repo.find_task(old.id).await.unwrap().is_none());
    }
}

mod notifications {
    use chrono::Utc;
    use shelf_core::notify::{ChannelInput, NotifyTarget};
    use shelf_core::repository::{NotificationRepository, PersistenceError};
    use shelf_persistence::secrets::Keyring;
    use uuid::Uuid;

    use super::repo;

    fn input(name: &str, target: NotifyTarget) -> ChannelInput {
        ChannelInput {
            name: name.into(),
            target,
            enabled: true,
            include_prereleases: false,
            source_ids: vec![],
        }
    }

    #[tokio::test]
    async fn channels_are_stored_updated_and_record_deliveries() {
        let repo = repo().await;
        let ntfy = repo
            .create_channel(input(
                "phones",
                NotifyTarget::Ntfy {
                    server: "https://ntfy.sh".into(),
                    topic: "releases".into(),
                    token: Some("tk".into()),
                },
            ))
            .await
            .unwrap();
        let source = Uuid::now_v7();
        let mut hook = input(
            "ci",
            NotifyTarget::Webhook {
                url: "https://ci.example/hook".into(),
                secret: None,
            },
        );
        hook.source_ids = vec![source];
        let hook = repo.create_channel(hook).await.unwrap();

        let names: Vec<_> = repo
            .list_channels()
            .await
            .unwrap()
            .into_iter()
            .map(|c| c.input.name)
            .collect();
        assert_eq!(names, ["ci", "phones"]);
        let found = repo.find_channel(hook.id).await.unwrap().unwrap();
        assert_eq!(found.input.source_ids, [source]);

        let mut changed = ntfy.input.clone();
        changed.target = NotifyTarget::Email {
            to: vec!["ops@example.org".into()],
        };
        changed.include_prereleases = true;
        let updated = repo.update_channel(ntfy.id, changed.clone()).await.unwrap();
        assert_eq!(updated.input, changed);

        repo.record_delivery(hook.id, Utc::now(), Some("HTTP 500".into()))
            .await
            .unwrap();
        let failed = repo.find_channel(hook.id).await.unwrap().unwrap();
        assert_eq!(failed.last_error.as_deref(), Some("HTTP 500"));
        assert!(failed.last_sent_at.is_some());
        repo.record_delivery(hook.id, Utc::now(), None)
            .await
            .unwrap();
        assert!(
            repo.find_channel(hook.id)
                .await
                .unwrap()
                .unwrap()
                .last_error
                .is_none()
        );
        // An outcome older than the recorded one is ignored.
        repo.record_delivery(
            hook.id,
            Utc::now() - chrono::Duration::minutes(5),
            Some("HTTP 503".into()),
        )
        .await
        .unwrap();
        assert!(
            repo.find_channel(hook.id)
                .await
                .unwrap()
                .unwrap()
                .last_error
                .is_none()
        );

        repo.delete_channel(hook.id).await.unwrap();
        assert!(repo.find_channel(hook.id).await.unwrap().is_none());
        assert!(matches!(
            repo.delete_channel(hook.id).await,
            Err(PersistenceError::NotFound)
        ));
        assert!(matches!(
            repo.update_channel(hook.id, changed).await,
            Err(PersistenceError::NotFound)
        ));
    }

    const OLD: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
    const NEW: &str = "Hx4dHBsaGRgXFhUUExIREA8ODQwLCgkIBwYFBAMCAQA=";

    fn hook() -> NotifyTarget {
        NotifyTarget::Webhook {
            url: "https://hooks.example/T0/B0/XXXX".into(),
            secret: Some("whsec_1".into()),
        }
    }

    async fn stored(repo: &shelf_persistence::SeaOrmRepository, id: Uuid) -> serde_json::Value {
        use sea_orm::EntityTrait;
        shelf_persistence::entity::notification_channel::Entity::find_by_id(id)
            .one(repo.connection())
            .await
            .unwrap()
            .unwrap()
            .target
    }

    #[tokio::test]
    async fn channel_settings_are_encrypted_at_rest_once_a_key_is_set() {
        let plain = repo().await;
        let legacy = plain.create_channel(input("legacy", hook())).await.unwrap();
        assert!(stored(&plain, legacy.id).await.to_string().contains("XXXX"));
        assert_eq!(plain.seal_channels().await.unwrap().in_clear, 1);

        let keyed = plain.clone().with_keyring(Keyring::new(OLD, &[]).unwrap());
        assert_eq!(
            keyed
                .find_channel(legacy.id)
                .await
                .unwrap()
                .unwrap()
                .input
                .target,
            hook(),
            "rows stored in clear stay readable"
        );
        let report = keyed.seal_channels().await.unwrap();
        assert_eq!((report.sealed, report.in_clear), (1, 0));
        assert!(report.unreadable.is_empty());
        let created = keyed.create_channel(input("new", hook())).await.unwrap();
        for id in [legacy.id, created.id] {
            let raw = stored(&keyed, id).await;
            assert_eq!(raw["kind"], "webhook");
            let shown = raw.to_string();
            assert!(
                !shown.contains("XXXX") && !shown.contains("whsec_1"),
                "{shown}"
            );
            assert_eq!(
                keyed.find_channel(id).await.unwrap().unwrap().input.target,
                hook()
            );
        }
        assert_eq!(keyed.seal_channels().await.unwrap().sealed, 0);

        // Rotation: the old key reads, the new one seals again.
        let rotated = plain
            .clone()
            .with_keyring(Keyring::new(NEW, &[OLD]).unwrap());
        assert_eq!(rotated.list_channels().await.unwrap().len(), 2);
        assert_eq!(rotated.seal_channels().await.unwrap().sealed, 2);
        let only_new = plain.clone().with_keyring(Keyring::new(NEW, &[]).unwrap());
        assert!(
            only_new
                .list_channels()
                .await
                .unwrap()
                .iter()
                .all(|c| c.input.target == hook())
        );
    }

    #[tokio::test]
    async fn channels_that_do_not_decrypt_are_listed_and_reported() {
        let plain = repo().await;
        let keyed = plain.clone().with_keyring(Keyring::new(OLD, &[]).unwrap());
        let a = keyed.create_channel(input("a", hook())).await.unwrap();
        let b = keyed
            .create_channel(input(
                "b",
                NotifyTarget::Email {
                    to: vec!["ops@example.org".into()],
                },
            ))
            .await
            .unwrap();

        let unreadable = |c: &shelf_core::notify::NotificationChannel| match &c.input.target {
            NotifyTarget::Unreadable { kind, reason } => Some((kind.clone(), reason.clone())),
            _ => None,
        };
        let other = plain.clone().with_keyring(Keyring::new(NEW, &[]).unwrap());
        let listed = other.list_channels().await.unwrap();
        let (kind, reason) = unreadable(&listed[0]).unwrap();
        assert_eq!(kind, "webhook");
        assert!(reason.contains("not configured"), "{reason}");
        let report = other.seal_channels().await.unwrap();
        assert_eq!(report.sealed, 0);
        let names: Vec<_> = report.unreadable.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(
            stored(&other, a.id).await,
            stored(&keyed, a.id).await,
            "left as is"
        );

        let (_, reason) = unreadable(&plain.find_channel(a.id).await.unwrap().unwrap()).unwrap();
        assert!(
            reason.contains("FORGESHELF_SECRETS_KEY is not set"),
            "{reason}"
        );
        assert_eq!(plain.seal_channels().await.unwrap().unreadable.len(), 2);

        // A sealed target copied to another row does not decrypt there.
        use sea_orm::{ActiveModelTrait, ActiveValue::Set};
        let moved = shelf_persistence::entity::notification_channel::ActiveModel {
            id: Set(b.id),
            target: Set(stored(&keyed, a.id).await),
            ..Default::default()
        };
        moved.update(keyed.connection()).await.unwrap();
        assert!(unreadable(&keyed.find_channel(b.id).await.unwrap().unwrap()).is_some());

        // Entering the settings again with the configured key recovers it.
        let recovered = other
            .update_channel(a.id, input("a", hook()))
            .await
            .unwrap();
        assert_eq!(recovered.input.target, hook());
        assert_eq!(
            other
                .find_channel(a.id)
                .await
                .unwrap()
                .unwrap()
                .input
                .target,
            hook()
        );
    }
}

mod environments {
    use chrono::Utc;
    use shelf_core::environment::{NewEnvironmentVersion, VersionSource};
    use shelf_core::model::{Channel, ShelfFormat};
    use shelf_core::repository::{
        EnvironmentRepository, PersistenceError, ShelfRepository, SnapshotRepository,
    };
    use uuid::Uuid;

    use super::repo;

    #[tokio::test]
    async fn promotions_are_kept_in_order_and_their_blobs_survive_pruning() {
        let repo = repo().await;
        let apt = repo
            .find_shelf(ShelfFormat::Apt, "default")
            .await
            .unwrap()
            .unwrap();
        let prod = repo
            .create_environment(apt.id, "prod", Channel::Stable)
            .await
            .unwrap();
        assert!(matches!(
            repo.create_environment(apt.id, "prod", Channel::Stable)
                .await,
            Err(PersistenceError::UniqueViolation(_))
        ));
        assert_eq!(
            repo.find_environment_by_name(apt.id, "prod")
                .await
                .unwrap()
                .unwrap(),
            prod
        );

        let promote = |release: &'static str, source: VersionSource| NewEnvironmentVersion {
            valid_until: None,
            environment_id: prod.id,
            source,
            packages: 1,
            files: vec![("dists/prod/Release".into(), release.as_bytes().to_vec())],
            promoted_by: None,
        };
        let first = repo
            .promote_environment(promote(
                "Release one",
                VersionSource::Snapshot {
                    id: Uuid::now_v7(),
                    published_at: Utc::now(),
                },
            ))
            .await
            .unwrap();
        let second = repo
            .promote_environment(promote(
                "Release two",
                VersionSource::Rollback {
                    version_id: first.id,
                },
            ))
            .await
            .unwrap();
        let versions = repo.environment_versions(prod.id, 10).await.unwrap();
        assert_eq!(
            versions.iter().map(|v| v.id).collect::<Vec<_>>(),
            [second.id, first.id]
        );
        assert_eq!(
            versions[0].source,
            VersionSource::Rollback {
                version_id: first.id
            }
        );
        assert!(matches!(versions[1].source, VersionSource::Snapshot { .. }));
        let first_sha = &first.files["dists/prod/Release"];
        assert!(
            repo.environment_recently_listed(prod.id, first_sha, 2)
                .await
                .unwrap()
        );
        assert!(
            !repo
                .environment_recently_listed(prod.id, first_sha, 1)
                .await
                .unwrap()
        );

        let signed = Utc::now() + chrono::Duration::days(1);
        let until = signed + chrono::Duration::days(8);
        repo.resign_environment_version(
            second.id,
            vec![("dists/prod/Release".into(), b"Release two again".to_vec())],
            signed,
            Some(until),
        )
        .await
        .unwrap();
        let current = repo
            .environment_versions(prod.id, 1)
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(current.id, second.id);
        assert_eq!(current.promoted_at, second.promoted_at);
        assert_eq!(current.signed_at.timestamp(), signed.timestamp());
        assert_eq!(
            current.valid_until.map(|u| u.timestamp()),
            Some(until.timestamp())
        );
        assert_ne!(current.files, second.files);
        assert!(matches!(
            repo.resign_environment_version(Uuid::now_v7(), vec![], signed, None)
                .await,
            Err(PersistenceError::NotFound)
        ));

        // No snapshot lists these blobs: environments keep them.
        repo.prune_snapshots(20).await.unwrap();
        assert!(repo.blob(first_sha).await.unwrap().is_some());
        // Beyond the window, old versions and their blobs go.
        repo.prune_snapshots(1).await.unwrap();
        assert_eq!(
            repo.environment_versions(prod.id, 10).await.unwrap().len(),
            1
        );
        assert!(repo.blob(first_sha).await.unwrap().is_none());

        repo.delete_environment(prod.id).await.unwrap();
        assert!(repo.find_environment(prod.id).await.unwrap().is_none());
        assert!(
            repo.environment_versions(prod.id, 10)
                .await
                .unwrap()
                .is_empty()
        );
    }
}

mod shelf_crud {
    use shelf_core::model::{Channel, ShelfFormat, Visibility};
    use shelf_core::repository::{
        EnvironmentRepository, ForgeRepository, PersistenceError, ShelfRepository,
        SnapshotRepository, SourceRepository,
    };
    use shelf_core::shelf::ShelfInput;
    use shelf_core::snapshot::NewSnapshot;
    use uuid::Uuid;

    use super::repo;

    fn input(name: &str, sources: Vec<Uuid>) -> ShelfInput {
        ShelfInput {
            name: name.into(),
            visibility: Visibility::Private,
            auto_include: sources.is_empty(),
            source_ids: sources,
        }
    }

    #[tokio::test]
    async fn shelves_are_created_edited_and_deleted_with_what_they_hold() {
        let repo = repo().await;
        let team = repo
            .create_shelf(ShelfFormat::Apt, "team", input("Team", vec![]))
            .await
            .unwrap();
        assert!(team.auto_include);
        assert_eq!(team.visibility, Visibility::Private);
        assert!(matches!(
            repo.create_shelf(ShelfFormat::Apt, "team", input("Again", vec![]))
                .await,
            Err(PersistenceError::UniqueViolation(_))
        ));
        // Same slug, another format: fine.
        repo.create_shelf(ShelfFormat::Rpm, "team", input("Team", vec![]))
            .await
            .unwrap();

        let github = repo
            .find_forge(shelf_core::model::ForgeKind::Github)
            .await
            .unwrap();
        let source = repo
            .create_source(
                github.id,
                shelf_core::source::SourceInput {
                    owner: "cli".into(),
                    repo: "cli".into(),
                    enabled: true,
                    private: false,
                    rules: shelf_core::source::SelectionRules {
                        formats: vec![shelf_core::model::PackageFormat::Deb],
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
            .id;
        let edited = repo
            .update_shelf(team.id, input("Team apps", vec![source, source]))
            .await
            .unwrap();
        assert!(!edited.auto_include);
        assert_eq!(edited.name, "Team apps");
        assert_eq!(repo.shelf_source_ids(team.id).await.unwrap(), [source]);

        repo.publish_snapshot(NewSnapshot {
            valid_until: None,
            shelf_id: team.id,
            channel: Channel::Stable,
            fingerprint: "f".into(),
            packages: 0,
            files: vec![("dists/stable/Release".into(), b"x".to_vec())],
        })
        .await
        .unwrap();
        repo.create_environment(team.id, "prod", Channel::Stable)
            .await
            .unwrap();

        repo.delete_shelf(team.id).await.unwrap();
        assert!(
            repo.find_shelf(ShelfFormat::Apt, "team")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            repo.current_snapshot(team.id, Channel::Stable)
                .await
                .unwrap()
                .is_none()
        );
        assert!(repo.list_environments(team.id).await.unwrap().is_empty());
        assert!(repo.shelf_source_ids(team.id).await.unwrap().is_empty());
        assert!(matches!(
            repo.delete_shelf(team.id).await,
            Err(PersistenceError::NotFound)
        ));
    }
}

mod external_accounts {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};
    use shelf_core::access::Object;
    use shelf_core::model::{GrantLevel, Role};
    use shelf_core::repository::{AccessRepository, PersistenceError, UserRepository};
    use shelf_core::user::{ExternalIdentity, NewExternalUser};
    use shelf_persistence::entity::grant;
    use uuid::Uuid;

    use super::{admin, repo};

    fn identity(subject: &str) -> ExternalIdentity {
        ExternalIdentity {
            provider: "oidc".into(),
            subject: subject.into(),
        }
    }

    #[tokio::test]
    async fn external_accounts_are_found_by_identity_only() {
        let repo = repo().await;
        let ext = repo
            .create_external_user(NewExternalUser {
                username: "alice".into(),
                display_name: "Alice".into(),
                role: Role::User,
                identity: identity("sub-1"),
            })
            .await
            .unwrap();
        assert!(!ext.has_password());
        assert_eq!(ext.external, Some(identity("sub-1")));
        assert_eq!(
            repo.find_user_by_external(&identity("sub-1"))
                .await
                .unwrap()
                .unwrap()
                .id,
            ext.id
        );
        assert!(
            repo.find_user_by_external(&identity("sub-2"))
                .await
                .unwrap()
                .is_none()
        );
        // One account per identity.
        let again = NewExternalUser {
            username: "alice2".into(),
            display_name: "A".into(),
            role: Role::User,
            identity: identity("sub-1"),
        };
        assert!(matches!(
            repo.create_external_user(again).await,
            Err(PersistenceError::UniqueViolation(_))
        ));

        // A local account linked, then unlinked.
        let local = repo.create_user(admin()).await.unwrap();
        let linked = repo
            .link_external_identity(local.id, Some(identity("sub-9")), false)
            .await
            .unwrap();
        assert!(linked.has_password(), "linking keeps the password");
        assert_eq!(
            repo.find_user_by_external(&identity("sub-9"))
                .await
                .unwrap()
                .unwrap()
                .id,
            local.id
        );
        assert!(matches!(
            repo.link_external_identity(local.id, Some(identity("sub-1")), false)
                .await,
            Err(PersistenceError::UniqueViolation(_))
        ));
        let unlinked = repo
            .link_external_identity(local.id, None, false)
            .await
            .unwrap();
        assert!(unlinked.external.is_none());
    }

    #[tokio::test]
    async fn grants_from_a_provider_survive_editing_by_hand() {
        let repo = repo().await;
        let user = repo.create_user(admin()).await.unwrap();
        grant::ActiveModel {
            id: Set(Uuid::now_v7()),
            subject_kind: Set("user".into()),
            subject_id: Set(user.id),
            object_kind: Set("instance".into()),
            object_id: Set(Uuid::nil()),
            level: Set("maintain".into()),
            created_by: Set(None),
            origin: Set("oidc".into()),
            created_at: Set(chrono::Utc::now()),
        }
        .insert(repo.connection())
        .await
        .unwrap();
        repo.replace_user_grants(user.id, vec![(Object::Instance, GrantLevel::Read)], user.id)
            .await
            .unwrap();
        let mut levels: Vec<_> = repo
            .list_grants()
            .await
            .unwrap()
            .into_iter()
            .map(|g| g.level.as_str())
            .collect();
        levels.sort();
        assert_eq!(levels, ["maintain", "read"]);
    }
}

mod group_rules {
    use shelf_core::access::Object;
    use shelf_core::group_rule::{ProviderAccess, RuleGives};
    use shelf_core::model::{GrantLevel, Role};
    use shelf_core::repository::{AccessRepository, UserRepository};
    use shelf_core::user::UserUpdate;

    use super::{admin, repo};

    #[tokio::test]
    async fn rules_are_kept_and_removed() {
        let repo = repo().await;
        let admin_rule = repo
            .create_group_rule("oidc", "admins", RuleGives::Admin)
            .await
            .unwrap();
        repo.create_group_rule(
            "oidc",
            "dev",
            RuleGives::Grant(Object::Instance, GrantLevel::Read),
        )
        .await
        .unwrap();
        let rules = repo.list_group_rules().await.unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].group, "admins");
        assert_eq!(
            rules[1].gives,
            RuleGives::Grant(Object::Instance, GrantLevel::Read)
        );
        assert!(
            repo.delete_group_rule(admin_rule.id)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            repo.delete_group_rule(admin_rule.id)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(repo.list_group_rules().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn deleting_a_rule_takes_back_what_it_gave() {
        use shelf_core::access::Subject;
        use shelf_core::repository::ShelfRepository;
        use shelf_core::user::{ExternalIdentity, NewExternalUser};
        let repo = repo().await;
        let local = repo.create_user(admin()).await.unwrap();
        let external = |name: &str, provider: &str| NewExternalUser {
            username: name.into(),
            display_name: name.into(),
            role: Role::User,
            identity: ExternalIdentity {
                provider: provider.into(),
                subject: name.into(),
            },
        };
        let alice = repo
            .create_external_user(external("alice", "oidc"))
            .await
            .unwrap();
        let bob = repo
            .create_external_user(external("bob", "github"))
            .await
            .unwrap();
        let shelf = Object::Shelf(repo.list_shelves().await.unwrap()[0].id);
        let read = repo
            .create_group_rule(
                "oidc",
                "dev",
                RuleGives::Grant(Object::Instance, GrantLevel::Read),
            )
            .await
            .unwrap();
        let admins = repo
            .create_group_rule("oidc", "admins", RuleGives::Admin)
            .await
            .unwrap();
        let access = ProviderAccess {
            role: Role::Admin,
            grants: vec![
                (Object::Instance, GrantLevel::Read),
                (shelf, GrantLevel::Admin),
            ],
        };
        repo.apply_provider_access(alice.id, "oidc", &access)
            .await
            .unwrap();
        repo.apply_provider_access(bob.id, "github", &access)
            .await
            .unwrap();
        let grants_of = |grants: Vec<(shelf_core::access::Grant, String)>, id| {
            grants
                .into_iter()
                .filter(|(g, _)| g.subject == Subject::User(id))
                .count()
        };

        let removal = repo.delete_group_rule(read.id).await.unwrap().unwrap();
        assert_eq!(removal.grants, 1);
        let grants = repo.list_grants_with_origin().await.unwrap();
        assert_eq!(
            grants_of(grants.clone(), alice.id),
            1,
            "the shelf grant stays"
        );
        assert_eq!(
            grants_of(grants, bob.id),
            2,
            "another provider's grants stay"
        );

        let removal = repo.delete_group_rule(admins.id).await.unwrap().unwrap();
        assert_eq!(removal.demoted, ["alice"]);
        assert_eq!(removal.kept, None);
        for (id, role) in [
            (alice.id, Role::User),
            (bob.id, Role::Admin),
            (local.id, Role::Admin),
        ] {
            assert_eq!(repo.find_user(id).await.unwrap().unwrap().role, role);
        }
    }

    #[tokio::test]
    async fn deleting_an_admin_rule_keeps_the_last_active_administrator() {
        use shelf_core::user::{ExternalIdentity, NewExternalUser};
        let repo = repo().await;
        let mut ids = Vec::new();
        for name in ["first", "second"] {
            let user = repo
                .create_external_user(NewExternalUser {
                    username: name.into(),
                    display_name: name.into(),
                    role: Role::User,
                    identity: ExternalIdentity {
                        provider: "ldap".into(),
                        subject: name.into(),
                    },
                })
                .await
                .unwrap();
            let access = ProviderAccess {
                role: Role::Admin,
                grants: vec![],
            };
            repo.apply_provider_access(user.id, "ldap", &access)
                .await
                .unwrap();
            ids.push(user.id);
        }
        let rule = repo
            .create_group_rule("ldap", "admins", RuleGives::Admin)
            .await
            .unwrap();
        let removal = repo.delete_group_rule(rule.id).await.unwrap().unwrap();
        assert_eq!(removal.kept.as_deref(), Some("first"));
        assert_eq!(removal.demoted, ["second"]);
        assert!(repo.find_user(ids[0]).await.unwrap().unwrap().is_admin());
    }

    #[tokio::test]
    async fn provider_access_replaces_its_own_grants_and_respects_a_pinned_role() {
        let repo = repo().await;
        let mut new = admin();
        new.role = Role::User;
        let user = repo.create_user(new).await.unwrap();
        repo.replace_user_grants(user.id, vec![(Object::Instance, GrantLevel::Read)], user.id)
            .await
            .unwrap();

        let access = ProviderAccess {
            role: Role::Admin,
            grants: vec![(Object::Instance, GrantLevel::Maintain)],
        };
        let updated = repo
            .apply_provider_access(user.id, "oidc", &access)
            .await
            .unwrap();
        assert_eq!(updated.role, Role::Admin);
        let origins = |grants: Vec<(shelf_core::access::Grant, String)>| {
            let mut out: Vec<_> = grants
                .into_iter()
                .map(|(g, o)| format!("{o}:{}", g.level.as_str()))
                .collect();
            out.sort();
            out
        };
        assert_eq!(
            origins(repo.list_grants_with_origin().await.unwrap()),
            ["local:read", "oidc:maintain"]
        );

        // Next sign-in: no group any more; the role pinned by hand stays.
        repo.update_user(
            user.id,
            UserUpdate {
                display_name: updated.display_name.clone(),
                role: Role::Admin,
                disabled: false,
                password_hash: None,
                role_pinned: Some(true),
                local_password_only: false,
            },
            chrono::Utc::now(),
        )
        .await
        .unwrap();
        let again = repo
            .apply_provider_access(user.id, "oidc", &ProviderAccess::default())
            .await
            .unwrap();
        assert_eq!(again.role, Role::Admin);
        assert!(again.role_pinned);
        assert_eq!(
            origins(repo.list_grants_with_origin().await.unwrap()),
            ["local:read"]
        );
        assert_eq!(repo.list_grants().await.unwrap().len(), 1);
    }
}

mod api_tokens {
    use chrono::Utc;
    use shelf_core::access::Object;
    use shelf_core::api_token::{ApiScope, NewApiToken};
    use shelf_core::model::{GrantLevel, Role};
    use shelf_core::repository::{
        AccessRepository, ApiTokenRepository, PersistenceError, UserRepository,
    };
    use shelf_core::user::NewUser;

    use super::repo;

    fn user(name: &str) -> NewUser {
        NewUser {
            username: name.into(),
            display_name: name.into(),
            password_hash: "x".into(),
            role: Role::User,
        }
    }

    #[tokio::test]
    async fn tokens_keep_their_scope_and_are_revoked() {
        let repo = repo().await;
        let (alice, bob) = (
            repo.create_user(user("alice")).await.unwrap(),
            repo.create_user(user("bob")).await.unwrap(),
        );
        let source = uuid::Uuid::now_v7();
        let maintain = ApiScope {
            object: Object::Source(source),
            level: GrantLevel::Maintain,
        };
        let read = ApiScope {
            object: Object::Instance,
            level: GrantLevel::Read,
        };
        let token = repo
            .create_api_token(NewApiToken {
                name: "ci-ansible".into(),
                created_by: alice.id,
                token_hash: "h1".into(),
                // The duplicate is stored once.
                scopes: vec![read, maintain, read],
                expires_at: None,
            })
            .await
            .unwrap();
        assert_eq!(token.scopes, [read, maintain]);
        repo.create_api_token(NewApiToken {
            name: "other".into(),
            created_by: bob.id,
            token_hash: "h2".into(),
            scopes: vec![read],
            expires_at: None,
        })
        .await
        .unwrap();

        let found = repo.find_api_token_by_hash("h1").await.unwrap().unwrap();
        assert_eq!(found, token);
        assert_eq!(
            repo.find_api_token(token.id).await.unwrap(),
            Some(token.clone())
        );
        assert!(repo.find_api_token_by_hash("h3").await.unwrap().is_none());
        // API tokens are no casbin subjects: no stored grant.
        assert!(repo.list_grants().await.unwrap().is_empty());

        assert_eq!(repo.list_api_tokens(None).await.unwrap().len(), 2);
        let own = repo.list_api_tokens(Some(alice.id)).await.unwrap();
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].scopes.len(), 2);

        let at = Utc::now();
        repo.touch_api_token(token.id, at).await.unwrap();
        let touched = repo.find_api_token(token.id).await.unwrap().unwrap();
        assert_eq!(touched.last_used_at.unwrap().timestamp(), at.timestamp());

        let revoked = repo.revoke_api_token(token.id, at).await.unwrap();
        assert!(revoked.revoked_at.is_some() && !revoked.is_active(Utc::now()));
        assert_eq!(revoked.scopes.len(), 2);
        let again = repo
            .revoke_api_token(token.id, at + chrono::Duration::hours(1))
            .await
            .unwrap();
        assert_eq!(again.revoked_at, revoked.revoked_at, "first date kept");
        assert_eq!(
            repo.revoke_api_token(uuid::Uuid::now_v7(), at)
                .await
                .unwrap_err(),
            PersistenceError::NotFound
        );
    }
}

mod recipes {
    use std::collections::HashSet;

    use chrono::{Duration, Utc};
    use shelf_core::model::{ForgeKind, PackageFormat};
    use shelf_core::recipe::{BUILT_PREFIX, Recipe, RecipeAsset, built_asset_id};
    use shelf_core::release::{AssetData, ReleaseData};
    use shelf_core::repository::{
        ForgeRepository, PersistenceError, RecipeRepository, ReleaseRepository, SourceRepository,
    };
    use shelf_core::source::{PollRecord, SelectionRules, SourceInput};
    use uuid::Uuid;

    use super::repo;

    fn recipe(name: &str) -> Recipe {
        Recipe {
            package_name: name.into(),
            description: None,
            license: None,
            homepage: None,
            maintainer: None,
            binary_name: None,
            binary_path: None,
            assets: vec![RecipeAsset {
                pattern: "linux_amd64".into(),
                architecture: "amd64".into(),
                formats: vec![],
            }],
            depends: vec![],
            conflicts: vec![],
            rpm_requires: vec![],
            rpm_conflicts: vec![],
            arch_depends: vec![],
            arch_conflicts: vec![],
            alpine_depends: vec![],
            alpine_conflicts: vec![],
            verify: None,
            user: None,
            service: None,
            directories: vec![],
            files: vec![],
        }
    }

    /// The SHA-256 of the raw asset `id`.
    fn raw_sha(id: &str) -> String {
        format!("{id:0>64}")
    }

    fn raw(id: &str) -> AssetData {
        AssetData {
            forge_asset_id: id.into(),
            name: format!("tool_{id}_linux_amd64.tar.gz"),
            size: 10,
            sha256: raw_sha(id),
            sha256_claimed: false,
            download_url: format!("https://example.test/{id}"),
            content_type: None,
            format: PackageFormat::Raw,
        }
    }

    fn built(revision: u32, input: &str, sha: char) -> AssetData {
        let sha256 = sha.to_string().repeat(64);
        AssetData {
            forge_asset_id: built_asset_id(revision, PackageFormat::Deb, "amd64", &raw_sha(input)),
            name: format!("tool_1.0-{revision}_amd64.deb"),
            size: 20,
            download_url: format!("{BUILT_PREFIX}built/{}/{sha256}", &sha256[..2]),
            sha256,
            sha256_claimed: false,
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
            },
        )
        .await
        .unwrap()
        .id
    }

    /// A release of the new repository with the id of one of the former's
    /// (GitLab uses the tag) is a release of its own: the former's built
    /// packages never come back with it.
    #[tokio::test]
    async fn a_move_never_revives_the_former_repository_releases() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        repo.sync_releases(src, vec![release("1", 1, vec![raw("r1")])])
            .await
            .unwrap();
        let former = repo.list_releases(src).await.unwrap().remove(0).id;
        repo.record_built_asset(former, built(1, "r1", 'b'))
            .await
            .unwrap();
        let built_count = |releases: Vec<shelf_core::release::Release>| {
            releases
                .iter()
                .flat_map(|r| &r.assets)
                .filter(|a| a.is_built())
                .count()
        };
        assert_eq!(built_count(repo.list_releases(src).await.unwrap()), 1);

        let mut moved = repo.find_source(src).await.unwrap().unwrap();
        let input = SourceInput {
            owner: moved.owner.clone(),
            repo: "public".into(),
            enabled: true,
            private: false,
            rules: moved.rules.clone(),
            poll_interval_secs: moved.poll_interval_secs,
        };
        moved = repo.update_source(src, input).await.unwrap();
        assert!(repo.list_releases(src).await.unwrap().is_empty());
        repo.sync_polled_releases(&moved, vec![release("1", 1, vec![raw("r1")])])
            .await
            .unwrap()
            .unwrap();
        let live = repo.list_releases(src).await.unwrap();
        assert_eq!(live.len(), 1);
        assert_ne!(live[0].id, former);
        assert_eq!(built_count(live), 0);
    }

    #[tokio::test]
    async fn a_change_raises_the_revision_and_forgets_the_etag() {
        let repo = repo().await;
        let src = source(&repo).await;
        assert_eq!(repo.find_recipe(src).await.unwrap(), None);
        assert_eq!(
            repo.set_recipe(Uuid::now_v7(), recipe("tool"))
                .await
                .unwrap_err(),
            PersistenceError::NotFound
        );

        assert_eq!(repo.recipe_updated_at(src).await.unwrap(), None);
        let first = repo.set_recipe(src, recipe("tool")).await.unwrap();
        assert_eq!(first.revision, 1);
        assert_eq!(
            repo.recipe_updated_at(src)
                .await
                .unwrap()
                .map(|d| d.timestamp_micros()),
            Some(first.updated_at.timestamp_micros())
        );
        repo.record_poll(
            &repo.find_source(src).await.unwrap().unwrap(),
            Utc::now(),
            PollRecord::Changed {
                etag: Some("\"e\"".into()),
            },
        )
        .await
        .unwrap();

        let same = repo.set_recipe(src, recipe("tool")).await.unwrap();
        assert_eq!(same.revision, 1, "an unchanged recipe keeps its revision");
        let changed = repo.set_recipe(src, recipe("tool2")).await.unwrap();
        assert_eq!(changed.revision, 2);
        assert_eq!(changed.recipe.package_name, "tool2");
        assert_eq!(repo.find_source(src).await.unwrap().unwrap().etag, None);
        assert_eq!(repo.list_recipes().await.unwrap(), vec![changed]);

        assert!(repo.delete_recipe(src).await.unwrap());
        assert!(!repo.delete_recipe(src).await.unwrap());
        assert_eq!(repo.find_recipe(src).await.unwrap(), None);
        assert!(repo.list_recipes().await.unwrap().is_empty());

        // Even with no package left, the same recipe set again takes a new
        // revision: a version is never built twice.
        let again = repo.set_recipe(src, recipe("tool2")).await.unwrap();
        assert_eq!(again.revision, 3);
    }

    #[tokio::test]
    async fn packages_built_before_the_upgrade_wait_for_their_rebuild() {
        use sea_orm::{ActiveModelTrait, ActiveValue::NotSet, ActiveValue::Set, EntityTrait};
        use sea_orm_migration::MigratorTrait;
        use shelf_persistence::entity::{recipe as row, release};
        let repo = repo().await;
        let conn = repo.connection();
        let src = source(&repo).await;
        // As 0.5.1 left it: revision 3 built under a name reserved since,
        // revision 4 renamed but failing to build, and no floor.
        super::down_to_before(conn, "m0022_recipe_publish_floor").await;
        row::Entity::insert(row::ActiveModel {
            source_id: Set(src),
            recipe: Set(serde_json::to_value(recipe("tool")).unwrap()),
            revision: Set(4),
            updated_at: Set(Utc::now()),
            deleted_at: Set(None),
            published_from: NotSet,
        })
        .exec_without_returning(conn)
        .await
        .unwrap();
        repo.sync_releases(src, vec![release("1", 1, vec![raw("r1")])])
            .await
            .unwrap();
        let rel = release::Entity::find().one(conn).await.unwrap().unwrap().id;
        repo.record_built_asset(rel, built(3, "r1", 'b'))
            .await
            .unwrap();

        shelf_persistence::Migrator::up(conn, None).await.unwrap();
        let published = |releases: Vec<shelf_core::release::Release>| {
            releases
                .iter()
                .flat_map(|r| &r.assets)
                .filter(|a| a.is_built())
                .count()
        };
        assert_eq!(published(repo.list_releases(src).await.unwrap()), 0);
        assert_eq!(repo.list_built_assets().await.unwrap().len(), 1);

        // Without the floor, it would be.
        let mut active: row::ActiveModel = row::Entity::find_by_id(src)
            .one(conn)
            .await
            .unwrap()
            .unwrap()
            .into();
        active.published_from = Set(0);
        active.update(conn).await.unwrap();
        assert_eq!(published(repo.list_releases(src).await.unwrap()), 1);
    }

    #[tokio::test]
    async fn a_recipe_removed_before_the_upgrade_and_set_again_waits_for_its_rebuild() {
        use sea_orm::{ActiveValue::NotSet, ActiveValue::Set, EntityTrait};
        use sea_orm_migration::MigratorTrait;
        use shelf_persistence::entity::{recipe as row, release};
        let repo = repo().await;
        let conn = repo.connection();
        let src = source(&repo).await;
        // On 0.5.1: revision 2 built, then the recipe removed.
        super::down_to_before(conn, "m0022_recipe_publish_floor").await;
        row::Entity::insert(row::ActiveModel {
            source_id: Set(src),
            recipe: Set(serde_json::to_value(recipe("tool")).unwrap()),
            revision: Set(2),
            updated_at: Set(Utc::now()),
            deleted_at: Set(Some(Utc::now())),
            published_from: NotSet,
        })
        .exec_without_returning(conn)
        .await
        .unwrap();
        repo.sync_releases(src, vec![release("1", 1, vec![raw("r1")])])
            .await
            .unwrap();
        let rel = release::Entity::find().one(conn).await.unwrap().unwrap().id;
        repo.record_built_asset(rel, built(2, "r1", 'b'))
            .await
            .unwrap();

        shelf_persistence::Migrator::up(conn, None).await.unwrap();
        let again = repo.set_recipe(src, recipe("tool")).await.unwrap();
        assert_eq!(again.revision, 3);
        let published = |releases: Vec<shelf_core::release::Release>| -> Vec<String> {
            releases
                .iter()
                .flat_map(|r| &r.assets)
                .filter(|a| a.is_built())
                .map(|a| a.sha256.clone())
                .collect()
        };
        assert!(published(repo.list_releases(src).await.unwrap()).is_empty());
        repo.record_built_asset(rel, built(3, "r1", 'c'))
            .await
            .unwrap();
        assert_eq!(
            published(repo.list_releases(src).await.unwrap()),
            ["c".repeat(64)]
        );
    }

    #[tokio::test]
    async fn built_packages_survive_synchronizations_and_follow_the_revision() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        let v1 = release("1", 1, vec![raw("r1")]);
        repo.sync_releases(src, vec![v1.clone()]).await.unwrap();
        let rel = repo.list_releases(src).await.unwrap()[0].id;

        let asset = repo
            .record_built_asset(rel, built(1, "r1", 'b'))
            .await
            .unwrap();
        assert!(asset.is_built());
        // Synchronizing the same forge list leaves the built package alone.
        repo.sync_releases(src, vec![v1.clone()]).await.unwrap();
        let assets = &repo.list_releases(src).await.unwrap()[0].assets;
        assert_eq!(assets.len(), 2);

        // A new revision keeps publishing the older package until its own
        // is built (a failed rebuild loses nothing), then replaces it.
        repo.set_recipe(src, recipe("tool2")).await.unwrap();
        let built_ids = |assets: &[shelf_core::release::Asset]| -> Vec<String> {
            assets
                .iter()
                .filter(|a| a.is_built())
                .map(|a| a.sha256.clone())
                .collect()
        };
        let assets = repo.list_releases(src).await.unwrap()[0].assets.clone();
        assert_eq!(built_ids(&assets), ["b".repeat(64)]);
        repo.record_built_asset(rel, built(2, "r1", 'c'))
            .await
            .unwrap();
        let assets = repo.list_releases(src).await.unwrap()[0].assets.clone();
        assert_eq!(built_ids(&assets), ["c".repeat(64)]);
        assert_eq!(repo.list_built_assets().await.unwrap().len(), 2);

        // New bytes for the input (re-uploaded, or under a new id): the
        // package built from the old ones is no longer published.
        let mut v1b = v1.clone();
        v1b.assets = vec![raw("r1b")];
        repo.sync_releases(src, vec![v1b]).await.unwrap();
        let assets = repo.list_releases(src).await.unwrap()[0].assets.clone();
        assert!(built_ids(&assets).is_empty(), "{assets:?}");

        // Without a recipe, no built package is published.
        repo.sync_releases(src, vec![v1.clone()]).await.unwrap();
        repo.delete_recipe(src).await.unwrap();
        let assets = &repo.list_releases(src).await.unwrap()[0].assets;
        assert!(assets.iter().all(|a| !a.is_built()));

        // A recipe set again carries on after the last revision built:
        // no version is ever built twice with other bytes.
        let again = repo.set_recipe(src, recipe("tool")).await.unwrap();
        assert_eq!(again.revision, 3);

        assert!(
            repo.record_built_asset(rel, raw("r2")).await.is_err(),
            "a forge asset is not a built package"
        );
    }

    #[tokio::test]
    async fn a_pattern_scoped_to_a_format_replaces_that_format_s_input() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        let mut musl = raw("m1");
        musl.name = "tool_m1_musl_x86_64.tar.gz".into();
        repo.sync_releases(src, vec![release("1", 1, vec![raw("r1"), musl])])
            .await
            .unwrap();
        let rel = repo.list_releases(src).await.unwrap()[0].id;
        let package = |format: PackageFormat, input: &str, sha: char| {
            let mut data = built(1, input, sha);
            data.forge_asset_id = built_asset_id(1, format, "amd64", &raw_sha(input));
            data.format = format;
            data
        };
        repo.record_built_asset(rel, package(PackageFormat::Deb, "r1", 'd'))
            .await
            .unwrap();
        repo.record_built_asset(rel, package(PackageFormat::Alpine, "r1", 'a'))
            .await
            .unwrap();
        let published = |repo: &shelf_persistence::SeaOrmRepository| {
            let repo = repo.clone();
            async move {
                let mut shas: Vec<String> = repo.list_releases(src).await.unwrap()[0]
                    .assets
                    .iter()
                    .filter(|a| a.is_built())
                    .map(|a| a.sha256[..1].to_owned())
                    .collect();
                shas.sort();
                shas
            }
        };
        assert_eq!(published(&repo).await, ["a", "d"]);

        // Alpine now takes the musl build: the Alpine package of the glibc
        // one is no longer published, the Debian one still is.
        let mut scoped = recipe("tool");
        scoped.assets.push(RecipeAsset {
            pattern: "musl_x86_64".into(),
            architecture: "amd64".into(),
            formats: vec!["alpine".into()],
        });
        repo.set_recipe(src, scoped).await.unwrap();
        assert_eq!(published(&repo).await, ["d"]);
    }

    #[tokio::test]
    async fn a_release_gone_from_the_forge_stays_for_its_built_packages() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        let v1 = release("1", 2, vec![raw("r1")]);
        let v2 = release("2", 1, vec![raw("r2")]);
        repo.sync_releases(src, vec![v2.clone(), v1.clone()])
            .await
            .unwrap();
        let v1_id = repo.list_releases(src).await.unwrap()[1].id;
        let pkg = repo
            .record_built_asset(v1_id, built(1, "r1", 'b'))
            .await
            .unwrap();

        // v1 leaves the forge list: hidden, but its package is still there.
        let report = repo.sync_releases(src, vec![v2.clone()]).await.unwrap();
        assert_eq!(report.removed, 1);
        let tags: Vec<String> = repo
            .list_releases(src)
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.tag)
            .collect();
        assert_eq!(tags, ["v2"]);
        let built = repo.list_built_assets().await.unwrap();
        assert_eq!(built.len(), 1);
        assert_eq!((built[0].source_id, built[0].release_id), (src, v1_id));
        assert_eq!(built[0].asset.id, pkg.id);

        // Synchronizing again does not count it as removed twice.
        let report = repo.sync_releases(src, vec![v2.clone()]).await.unwrap();
        assert_eq!(report.removed, 0);

        // Its forge assets go once no snapshot lists them, the release with
        // its last package.
        let later = Utc::now() + Duration::seconds(1);
        assert_eq!(
            repo.prune_removed_assets(&HashSet::new(), later)
                .await
                .unwrap(),
            1
        );
        assert_eq!(repo.list_built_assets().await.unwrap().len(), 1);
        repo.delete_built_asset(pkg.id).await.unwrap();
        assert!(repo.list_built_assets().await.unwrap().is_empty());
        let report = repo
            .sync_releases(src, vec![v2.clone(), v1.clone()])
            .await
            .unwrap();
        assert_eq!(report.added, ["v1"], "v1 was deleted, so it is new again");
    }

    #[tokio::test]
    async fn a_release_back_on_the_forge_is_published_again() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        let v1 = release("1", 1, vec![raw("r1")]);
        repo.sync_releases(src, vec![v1.clone()]).await.unwrap();
        let rel = repo.list_releases(src).await.unwrap()[0].id;
        repo.record_built_asset(rel, built(1, "r1", 'b'))
            .await
            .unwrap();

        repo.sync_releases(src, vec![]).await.unwrap();
        assert!(repo.list_releases(src).await.unwrap().is_empty());
        let report = repo.sync_releases(src, vec![v1]).await.unwrap();
        assert_eq!(report.updated, 1);
        let releases = repo.list_releases(src).await.unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].assets.len(), 2, "raw asset back, package kept");
    }

    #[tokio::test]
    async fn only_the_architectures_the_recipe_maps_are_published() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        repo.sync_releases(src, vec![release("1", 1, vec![raw("r1")])])
            .await
            .unwrap();
        let rel = repo.list_releases(src).await.unwrap()[0].id;
        // Built while the recipe mapped this asset to armhf, by mistake.
        let mut wrong = built(1, "r1", 'b');
        wrong.forge_asset_id = built_asset_id(1, PackageFormat::Deb, "armhf", &raw_sha("r1"));
        repo.record_built_asset(rel, wrong).await.unwrap();
        repo.record_built_asset(rel, built(1, "r1", 'c'))
            .await
            .unwrap();
        let shas: Vec<String> = repo.list_releases(src).await.unwrap()[0]
            .assets
            .iter()
            .filter(|a| a.is_built())
            .map(|a| a.sha256.clone())
            .collect();
        assert_eq!(
            shas,
            ["c".repeat(64)],
            "the recipe maps the asset to amd64 only"
        );
    }

    #[tokio::test]
    async fn one_version_is_published_by_the_release_that_built_it_first() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        let tagged = |id: &str, tag: &str, age: i64| {
            let mut r = release(id, age, vec![raw(id)]);
            r.tag = tag.into();
            r
        };
        repo.sync_releases(src, vec![tagged("new", "v1.0", 1), tagged("old", "1.0", 9)])
            .await
            .unwrap();
        let releases = repo.list_releases(src).await.unwrap();
        let (new, old) = (releases[0].id, releases[1].id);
        repo.record_built_asset(old, built(1, "old", 'o'))
            .await
            .unwrap();
        // The newest has nothing built yet: the older one keeps its package.
        let count = |rs: &[shelf_core::release::Release], i: usize| {
            rs[i].assets.iter().filter(|a| a.is_built()).count()
        };
        let releases = repo.list_releases(src).await.unwrap();
        assert_eq!((count(&releases, 0), count(&releases, 1)), (0, 1));
        // Built later, its package never replaces the published one, even
        // once the older release left the forge.
        repo.record_built_asset(new, built(1, "new", 'n'))
            .await
            .unwrap();
        let releases = repo.list_releases(src).await.unwrap();
        assert_eq!((count(&releases, 0), count(&releases, 1)), (0, 1));
        repo.sync_releases(src, vec![tagged("new", "v1.0", 1)])
            .await
            .unwrap();
        // Its package then moves to the release left with that version.
        let releases = repo.list_releases(src).await.unwrap();
        assert_eq!(count(&releases, 0), 1);
        assert!(
            releases[0]
                .assets
                .iter()
                .any(|a| a.is_built() && a.sha256 == "o".repeat(64))
        );
        let claims = repo.version_claims(src).await.unwrap();
        assert_eq!(claims.len(), 1);
        assert_eq!((claims[0].release_id, claims[0].tag.as_str()), (old, "1.0"));
        assert_eq!((claims[0].version.as_str(), claims[0].revision), ("1.0", 1));
    }

    /// The package of a release gone from the forge moves to the release
    /// giving its version, within the revisions the recipe publishes.
    #[tokio::test]
    async fn a_removed_release_s_version_moves_within_the_published_revisions() {
        use sea_orm::{ActiveModelTrait, EntityTrait, Set};
        use shelf_persistence::entity::recipe as row;
        let repo = repo().await;
        let src = source(&repo).await;
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        let tagged = |id: &str, tag: &str, age: i64| {
            let mut r = release(id, age, vec![raw(id)]);
            r.tag = tag.into();
            r
        };
        repo.sync_releases(src, vec![tagged("old", "v1.0", 9)])
            .await
            .unwrap();
        let old = repo.list_releases(src).await.unwrap()[0].id;
        let pkg = repo
            .record_built_asset(old, built(1, "old", 'o'))
            .await
            .unwrap();
        repo.sync_releases(src, vec![tagged("new", "1.0", 1)])
            .await
            .unwrap();
        let built_ids = |releases: Vec<shelf_core::release::Release>| -> Vec<Uuid> {
            releases
                .iter()
                .flat_map(|r| &r.assets)
                .filter(|a| a.is_built())
                .map(|a| a.id)
                .collect()
        };
        let releases = repo.list_releases(src).await.unwrap();
        assert_eq!(releases[0].tag, "1.0");
        assert_eq!(built_ids(releases), [pkg.id]);

        // A floor above its revision: published no more.
        let conn = repo.connection();
        let mut active: row::ActiveModel = row::Entity::find_by_id(src)
            .one(conn)
            .await
            .unwrap()
            .unwrap()
            .into();
        active.revision = Set(2);
        active.published_from = Set(2);
        active.update(conn).await.unwrap();
        assert!(built_ids(repo.list_releases(src).await.unwrap()).is_empty());
    }

    /// The package moved is the one the release published: its newest
    /// build of the version, after its input was uploaded again.
    #[tokio::test]
    async fn a_version_past_the_kept_releases_moves_with_its_newest_build() {
        let repo = repo().await;
        let src = source(&repo).await;
        let s = repo.find_source(src).await.unwrap().unwrap();
        repo.update_source(
            src,
            SourceInput {
                owner: s.owner,
                repo: s.repo,
                enabled: true,
                private: s.private,
                rules: SelectionRules {
                    keep_releases: Some(1),
                    ..s.rules
                },
                poll_interval_secs: s.poll_interval_secs,
            },
        )
        .await
        .unwrap();
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        let owner_release = |sha_of: &str| {
            let mut input = raw("r1");
            input.sha256 = raw_sha(sha_of);
            let mut r = release("old", 9, vec![input]);
            r.tag = "v1.0".into();
            r
        };
        repo.sync_releases(src, vec![owner_release("r1")])
            .await
            .unwrap();
        let old = repo.list_releases(src).await.unwrap()[0].id;
        repo.record_built_asset(old, built(1, "r1", 'x'))
            .await
            .unwrap();
        // The input uploaded again, and built again.
        repo.sync_releases(src, vec![owner_release("r1b")])
            .await
            .unwrap();
        repo.record_built_asset(old, built(1, "r1b", 'y'))
            .await
            .unwrap();
        let built_shas = |r: &shelf_core::release::Release| -> Vec<String> {
            r.assets
                .iter()
                .filter(|a| a.is_built())
                .map(|a| a.sha256.clone())
                .collect()
        };
        assert_eq!(
            built_shas(&repo.list_releases(src).await.unwrap()[0]),
            ["y".repeat(64)]
        );

        // A newer tag of the version pushes it out of the kept release.
        let mut newer = release("new", 1, vec![raw("r2")]);
        newer.tag = "1.0".into();
        repo.sync_releases(src, vec![newer, owner_release("r1b")])
            .await
            .unwrap();
        let releases = repo.list_releases(src).await.unwrap();
        assert_eq!(releases[0].tag, "1.0");
        assert_eq!(built_shas(&releases[0]), ["y".repeat(64)]);
        assert!(built_shas(&releases[1]).is_empty());
    }

    async fn set_revisions(
        repo: &shelf_persistence::SeaOrmRepository,
        src: Uuid,
        revision: i32,
        floor: i32,
    ) {
        use sea_orm::{ActiveModelTrait, EntityTrait, Set};
        use shelf_persistence::entity::recipe as row;
        let conn = repo.connection();
        let mut active: row::ActiveModel = row::Entity::find_by_id(src)
            .one(conn)
            .await
            .unwrap()
            .unwrap()
            .into();
        active.revision = Set(revision);
        active.published_from = Set(floor);
        active.update(conn).await.unwrap();
    }

    fn tagged(id: &str, tag: &str, age: i64, prerelease: bool) -> ReleaseData {
        let mut r = release(id, age, vec![raw(id)]);
        r.tag = tag.into();
        r.prerelease = prerelease;
        r
    }

    fn all_built(releases: &[shelf_core::release::Release]) -> Vec<(String, String)> {
        releases
            .iter()
            .flat_map(|r| {
                r.assets
                    .iter()
                    .filter(|a| a.is_built())
                    .map(|a| (r.tag.clone(), a.sha256.clone()))
            })
            .collect()
    }

    /// An input uploaded again then back, without a rebuild: the package
    /// moved is the build of the input the release holds.
    #[tokio::test]
    async fn the_build_of_the_current_input_moves() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        let owner = |sha_of: &str| {
            let mut r = tagged("old", "v1.0", 9, false);
            r.assets[0].sha256 = raw_sha(sha_of);
            r
        };
        repo.sync_releases(src, vec![owner("old")]).await.unwrap();
        let old = repo.list_releases(src).await.unwrap()[0].id;
        repo.record_built_asset(old, built(1, "old", 'a'))
            .await
            .unwrap();
        repo.sync_releases(src, vec![owner("other")]).await.unwrap();
        repo.record_built_asset(old, built(1, "other", 'b'))
            .await
            .unwrap();
        repo.sync_releases(src, vec![owner("old")]).await.unwrap();
        repo.sync_releases(src, vec![tagged("new", "1.0", 1, false)])
            .await
            .unwrap();
        assert_eq!(
            all_built(&repo.list_releases(src).await.unwrap()),
            [("1.0".to_owned(), "a".repeat(64))]
        );
    }

    /// A gone release holding two revisions of a version, two kept releases
    /// giving it: only the newest revision is published, once.
    #[tokio::test]
    async fn one_package_of_a_version_moves_whatever_its_revisions() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        repo.sync_releases(src, vec![tagged("old", "V1.0", 9, false)])
            .await
            .unwrap();
        set_revisions(&repo, src, 3, 2).await;
        let old = repo.list_releases(src).await.unwrap()[0].id;
        repo.record_built_asset(old, built(2, "old", 'b'))
            .await
            .unwrap();
        repo.record_built_asset(old, built(3, "old", 'c'))
            .await
            .unwrap();
        repo.sync_releases(
            src,
            vec![
                tagged("t1", "1.0", 1, false),
                tagged("t2", "v1.0", 2, false),
            ],
        )
        .await
        .unwrap();
        assert_eq!(
            all_built(&repo.list_releases(src).await.unwrap()),
            [("1.0".to_owned(), "c".repeat(64))]
        );
    }

    /// A stable release's package goes to a stable release, even when a
    /// newer prerelease gives the version too.
    #[tokio::test]
    async fn a_stable_version_moves_to_a_stable_release() {
        let repo = repo().await;
        let src = source(&repo).await;
        let s = repo.find_source(src).await.unwrap().unwrap();
        repo.update_source(
            src,
            SourceInput {
                owner: s.owner,
                repo: s.repo,
                enabled: true,
                private: s.private,
                rules: SelectionRules {
                    include_prereleases: true,
                    ..s.rules
                },
                poll_interval_secs: s.poll_interval_secs,
            },
        )
        .await
        .unwrap();
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        repo.sync_releases(src, vec![tagged("old", "V1.0", 9, false)])
            .await
            .unwrap();
        let old = repo.list_releases(src).await.unwrap()[0].id;
        repo.record_built_asset(old, built(1, "old", 'o'))
            .await
            .unwrap();
        repo.sync_releases(
            src,
            vec![tagged("p", "1.0", 1, true), tagged("t", "v1.0", 5, false)],
        )
        .await
        .unwrap();
        assert_eq!(
            all_built(&repo.list_releases(src).await.unwrap()),
            [("v1.0".to_owned(), "o".repeat(64))]
        );
    }

    /// A newer revision held by a prerelease does not keep a stable
    /// version out of the stable channel.
    #[tokio::test]
    async fn a_prerelease_s_newer_revision_keeps_no_stable_version_out() {
        let repo = repo().await;
        let src = source(&repo).await;
        let s = repo.find_source(src).await.unwrap().unwrap();
        repo.update_source(
            src,
            SourceInput {
                owner: s.owner,
                repo: s.repo,
                enabled: true,
                private: s.private,
                rules: SelectionRules {
                    include_prereleases: true,
                    ..s.rules
                },
                poll_interval_secs: s.poll_interval_secs,
            },
        )
        .await
        .unwrap();
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        repo.sync_releases(src, vec![tagged("old", "V1.0", 9, false)])
            .await
            .unwrap();
        let old = repo.list_releases(src).await.unwrap()[0].id;
        repo.record_built_asset(old, built(1, "old", 'o'))
            .await
            .unwrap();
        repo.sync_releases(
            src,
            vec![tagged("p", "1.0", 1, true), tagged("t", "v1.0", 5, false)],
        )
        .await
        .unwrap();
        set_revisions(&repo, src, 2, 0).await;
        let p = repo.list_releases(src).await.unwrap()[0].id;
        repo.record_built_asset(p, built(2, "p", 'p'))
            .await
            .unwrap();
        let mut built = all_built(&repo.list_releases(src).await.unwrap());
        built.sort();
        assert_eq!(
            built,
            [
                ("1.0".to_owned(), "p".repeat(64)),
                ("v1.0".to_owned(), "o".repeat(64))
            ]
        );
    }

    #[tokio::test]
    async fn versions_collide_per_format() {
        let repo = repo().await;
        let src = source(&repo).await;
        repo.set_recipe(src, recipe("tool")).await.unwrap();
        let tagged = |id: &str, tag: &str, age: i64| {
            let mut r = release(id, age, vec![raw(id)]);
            r.tag = tag.into();
            r
        };
        // One version for Alpine, two for Debian.
        repo.sync_releases(
            src,
            vec![tagged("new", "1.0-RC1", 1), tagged("old", "1.0-rc1", 9)],
        )
        .await
        .unwrap();
        let releases = repo.list_releases(src).await.unwrap();
        for (release, input, sha) in [(releases[0].id, "new", 'n'), (releases[1].id, "old", 'o')] {
            repo.record_built_asset(release, built(1, input, sha))
                .await
                .unwrap();
            let mut apk = built(1, input, sha.to_ascii_uppercase());
            apk.forge_asset_id = built_asset_id(1, PackageFormat::Alpine, "amd64", &raw_sha(input));
            apk.format = PackageFormat::Alpine;
            repo.record_built_asset(release, apk).await.unwrap();
        }
        let formats = |r: &shelf_core::release::Release| {
            let mut f: Vec<PackageFormat> = r
                .assets
                .iter()
                .filter(|a| a.is_built())
                .map(|a| a.format)
                .collect();
            f.sort_by_key(|f| f.as_str());
            f
        };
        let releases = repo.list_releases(src).await.unwrap();
        assert_eq!(
            formats(&releases[0]),
            [PackageFormat::Alpine, PackageFormat::Deb]
        );
        assert_eq!(formats(&releases[1]), [PackageFormat::Deb]);
    }
}
