//! Schema tests. Every scenario runs on an in-memory SQLite database, and on
//! PostgreSQL when `FORGESHELF_TEST_POSTGRES_URL` points at a disposable
//! database (it is wiped).

use chrono::Utc;
use sea_orm::ActiveValue::Set;
use sea_orm::{ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use sea_orm_migration::MigratorTrait;
use serde_json::json;
use shelf_core::model::{
    Channel, GrantLevel, ObjectKind, PackageFormat, ShelfFormat, SnapshotStatus, SubjectKind,
    TaskStatus, Visibility,
};
use shelf_persistence::entity::{
    api_token, api_token_scope, asset, cache_entry, cache_proof, forge, grant, package_meta,
    read_token, recipe, release, shelf, shelf_source, snapshot, source, task, user,
};
use shelf_persistence::{Migrator, connect, run_migrations};
use uuid::Uuid;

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

async fn sqlite() -> DatabaseConnection {
    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    conn
}

async fn github(conn: &DatabaseConnection) -> forge::Model {
    forge::Entity::find().one(conn).await.unwrap().unwrap()
}

async fn new_source(conn: &DatabaseConnection, repo: &str) -> source::ActiveModel {
    let now = Utc::now();
    source::ActiveModel {
        id: Set(Uuid::now_v7()),
        forge_id: Set(github(conn).await.id),
        owner: Set("neovim".into()),
        repo: Set(repo.into()),
        enabled: Set(true),
        private: Set(true),
        visibility_checked: Set(true),
        republish_pending: Set(false),
        republish_generation: Set(0),
        formats: Set(json!([
            PackageFormat::Deb.as_str(),
            PackageFormat::Rpm.as_str()
        ])),
        architectures: Set(json!([])),
        include_pattern: Set(None),
        exclude_pattern: Set(Some(r"-debug\.".into())),
        keep_releases: Set(Some(5)),
        include_prereleases: Set(false),
        poll_interval_secs: Set(3600),
        etag: Set(None),
        last_polled_at: Set(None),
        last_error: Set(None),
        created_at: Set(now),
        updated_at: Set(now),
    }
}

async fn insert_source(conn: &DatabaseConnection, repo: &str) -> source::Model {
    new_source(conn, repo).await.insert(conn).await.unwrap()
}

async fn insert_user(conn: &DatabaseConnection) -> user::Model {
    let now = Utc::now();
    user::ActiveModel {
        id: Set(Uuid::now_v7()),
        username: Set("admin".into()),
        display_name: Set("Admin".into()),
        password_hash: Set("$argon2id$placeholder".into()),
        role: Set("admin".into()),
        created_at: Set(now),
        updated_at: Set(now),
        disabled_at: Set(None),
        provider: sea_orm::ActiveValue::Set(None),
        external_id: sea_orm::ActiveValue::Set(None),
        role_pinned: sea_orm::ActiveValue::Set(false),
        session_epoch: sea_orm::ActiveValue::Set(0),
    }
    .insert(conn)
    .await
    .unwrap()
}

// --- scenarios -------------------------------------------------------------

/// The seed creates the GitHub forge and one aggregated shelf per repository
/// format: public for apt, rpm and F-Droid, private for the formats added later.
async fn seeds_default_forge_and_shelves(conn: &DatabaseConnection) {
    assert_eq!(github(conn).await.base_url, "https://api.github.com");

    let shelves = shelf::Entity::find().all(conn).await.unwrap();
    let mut formats: Vec<_> = shelves.iter().map(|s| s.format.clone()).collect();
    formats.sort();
    assert_eq!(
        formats,
        ["alpine", "appimage", "apt", "arch", "fdroid", "rpm"]
    );
    for s in &shelves {
        assert_eq!(s.slug, "default");
        let visibility = if ["apt", "rpm", "fdroid"].contains(&s.format.as_str()) {
            Visibility::Public
        } else {
            Visibility::Private
        };
        assert_eq!(s.visibility, visibility.as_str(), "{}", s.format);
        assert!(s.auto_include);
        assert!(s.format.parse::<ShelfFormat>().is_ok());
    }
}

/// Every entity can write and read back its row: the column types of the
/// entities match the migration on this backend.
async fn every_entity_round_trips(conn: &DatabaseConnection) {
    let now = Utc::now();
    let admin = insert_user(conn).await;
    let src = insert_source(conn, "neovim").await;
    assert_eq!(src.formats, json!(["deb", "rpm"]));

    let rel = release::ActiveModel {
        id: Set(Uuid::now_v7()),
        source_id: Set(src.id),
        forge_release_id: Set("123456789".into()),
        tag: Set("v0.11.5".into()),
        name: Set(Some("Nvim 0.11.5".into())),
        prerelease: Set(false),
        published_at: Set(now),
        created_at: Set(now),
        removed_at: Set(None),
    }
    .insert(conn)
    .await
    .unwrap();

    let sha = "a".repeat(64);
    asset::ActiveModel {
        id: Set(Uuid::now_v7()),
        release_id: Set(rel.id),
        forge_asset_id: Set("987".into()),
        name: Set("nvim-linux-x86_64.deb".into()),
        size: Set(12_345_678_901),
        sha256: Set(Some(sha.clone())),
        sha256_claimed: Set(false),
        download_url: Set(
            "https://github.com/neovim/neovim/releases/download/v0.11.5/nvim.deb".into(),
        ),
        content_type: Set(Some("application/vnd.debian.binary-package".into())),
        format: Set(Some(PackageFormat::Deb.as_str().into())),
        created_at: Set(now),
    }
    .insert(conn)
    .await
    .unwrap();

    package_meta::ActiveModel {
        format: Set(PackageFormat::Deb.as_str().into()),
        parser_version: Set(1),
        sha256: Set(sha.clone()),
        scope: Set(String::new()),
        status: Set("indexed".into()),
        package_name: Set(Some("neovim".into())),
        package_version: Set(Some("0.11.5".into())),
        package_arch: Set(Some("amd64".into())),
        data: Set(Some(json!({"Package": "neovim", "Version": "0.11.5"}))),
        error: Set(None),
        attempts: Set(0),
        retry_at: Set(None),
        updated_at: Set(now),
    }
    .insert(conn)
    .await
    .unwrap();

    let apt = shelf::Entity::find()
        .filter(shelf::Column::Format.eq(ShelfFormat::Apt.as_str()))
        .one(conn)
        .await
        .unwrap()
        .unwrap();
    shelf_source::ActiveModel {
        shelf_id: Set(apt.id),
        source_id: Set(src.id),
    }
    .insert(conn)
    .await
    .unwrap();

    snapshot::ActiveModel {
        id: Set(Uuid::now_v7()),
        shelf_id: Set(apt.id),
        channel: Set(Channel::Stable.as_str().into()),
        status: Set(SnapshotStatus::Ready.as_str().into()),
        manifest: Set(json!({"dists/stable/InRelease": "blob/abc"})),
        created_at: Set(now),
        published_at: Set(Some(now)),
    }
    .insert(conn)
    .await
    .unwrap();

    cache_entry::ActiveModel {
        sha256: Set(sha.clone()),
        size: Set(12_345_678_901),
        storage_key: Set("aa/aaaa".into()),
        created_at: Set(now),
        last_access_at: Set(now),
        hit_count: Set(1),
    }
    .insert(conn)
    .await
    .unwrap();
    cache_proof::ActiveModel {
        sha256: Set(sha),
        forge_id: Set(src.forge_id),
        owner: Set(src.owner.clone()),
        repo: Set(src.repo.clone()),
        created_at: Set(now),
    }
    .insert(conn)
    .await
    .unwrap();

    task::ActiveModel {
        id: Set(Uuid::now_v7()),
        kind: Set("poll_source".into()),
        status: Set(TaskStatus::Queued.as_str().into()),
        payload: Set(json!({})),
        source_id: Set(Some(src.id)),
        shelf_id: Set(None),
        created_at: Set(now),
        started_at: Set(None),
        finished_at: Set(None),
        error: Set(None),
    }
    .insert(conn)
    .await
    .unwrap();

    read_token::ActiveModel {
        id: Set(Uuid::now_v7()),
        name: Set("ci".into()),
        token_hash: Set("b".repeat(64)),
        created_by: Set(admin.id),
        created_at: Set(now),
        last_used_at: Set(None),
        expires_at: Set(None),
        revoked_at: Set(None),
    }
    .insert(conn)
    .await
    .unwrap();

    grant::ActiveModel {
        id: Set(Uuid::now_v7()),
        subject_kind: Set(SubjectKind::Anonymous.as_str().into()),
        subject_id: Set(Uuid::nil()),
        object_kind: Set(ObjectKind::Shelf.as_str().into()),
        object_id: Set(apt.id),
        level: Set(GrantLevel::Read.as_str().into()),
        created_by: Set(Some(admin.id)),
        origin: sea_orm::ActiveValue::Set("local".into()),
        created_at: Set(now),
    }
    .insert(conn)
    .await
    .unwrap();

    let api = api_token::ActiveModel {
        id: Set(Uuid::now_v7()),
        name: Set("ci-ansible".into()),
        token_hash: Set("c".repeat(64)),
        created_by: Set(admin.id),
        created_at: Set(now),
        last_used_at: Set(None),
        expires_at: Set(Some(now)),
        revoked_at: Set(None),
    }
    .insert(conn)
    .await
    .unwrap();
    api_token_scope::ActiveModel {
        id: Set(Uuid::now_v7()),
        api_token_id: Set(api.id),
        object_kind: Set(ObjectKind::Instance.as_str().into()),
        object_id: Set(Uuid::nil()),
        level: Set(GrantLevel::Maintain.as_str().into()),
    }
    .insert(conn)
    .await
    .unwrap();

    let stored = asset::Entity::find().one(conn).await.unwrap().unwrap();
    assert_eq!(stored.size, 12_345_678_901, "sizes above 4 GiB fit");
    assert_eq!(snapshot::Entity::find().all(conn).await.unwrap().len(), 1);
}

/// Deleting a source removes its releases, assets and shelf links, and
/// detaches its tasks.
async fn deleting_a_source_cascades(conn: &DatabaseConnection) {
    every_entity_round_trips(conn).await;
    let src = source::Entity::find().one(conn).await.unwrap().unwrap();

    source::Entity::delete_by_id(src.id)
        .exec(conn)
        .await
        .unwrap();

    assert!(release::Entity::find().all(conn).await.unwrap().is_empty());
    assert!(asset::Entity::find().all(conn).await.unwrap().is_empty());
    assert!(
        shelf_source::Entity::find()
            .all(conn)
            .await
            .unwrap()
            .is_empty()
    );
    let task = task::Entity::find().one(conn).await.unwrap().unwrap();
    assert_eq!(task.source_id, None);
    // Parsed headers are keyed by content, not by asset: they stay.
    assert_eq!(
        package_meta::Entity::find().all(conn).await.unwrap().len(),
        1
    );
}

/// A subject holds at most one grant per object, including `anonymous` on a
/// shelf (stored with the nil UUID, not NULL).
async fn grants_are_unique_per_subject_and_object(conn: &DatabaseConnection) {
    let shelf_id = shelf::Entity::find().one(conn).await.unwrap().unwrap().id;
    let anonymous_read = || grant::ActiveModel {
        id: Set(Uuid::now_v7()),
        subject_kind: Set(SubjectKind::Anonymous.as_str().into()),
        subject_id: Set(Uuid::nil()),
        object_kind: Set(ObjectKind::Shelf.as_str().into()),
        object_id: Set(shelf_id),
        level: Set(GrantLevel::Read.as_str().into()),
        created_by: Set(None),
        origin: sea_orm::ActiveValue::Set("local".into()),
        created_at: Set(Utc::now()),
    };
    anonymous_read().insert(conn).await.unwrap();
    assert!(anonymous_read().insert(conn).await.is_err());
}

/// A source is declared once per forge.
async fn sources_are_unique_per_forge(conn: &DatabaseConnection) {
    insert_source(conn, "neovim").await;
    assert!(new_source(conn, "neovim").await.insert(conn).await.is_err());
}

/// Names differing only in case name the same repository: refused by the
/// database too, on the owner as on the repository.
async fn sources_are_unique_whatever_the_case(conn: &DatabaseConnection) {
    insert_source(conn, "neovim").await;
    let err = new_source(conn, "NeoVim")
        .await
        .insert(conn)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err.sql_err(),
            Some(sea_orm::SqlErr::UniqueConstraintViolation(detail))
                if detail.contains("uq_sources_repo_nocase")
        ),
        "{err}"
    );
    let mut owner = new_source(conn, "neovim").await;
    owner.owner = Set("NeoVim".into());
    assert!(owner.insert(conn).await.is_err());
    insert_source(conn, "neovim-qt").await;
}

/// A database holding sources that differ only in case stops at m0026,
/// naming them, and upgrades once all but one of each are deleted.
async fn sources_differing_in_case_stop_the_upgrade(conn: &DatabaseConnection) {
    down_to_before(conn, "m0026_source_repo_nocase").await;
    let kept = insert_source(conn, "neovim").await;
    let twin = insert_source(conn, "NeoVim").await;
    insert_source(conn, "other").await;
    let message = Migrator::up(conn, None).await.unwrap_err().to_string();
    let forge = github(conn).await.name;
    for source in [&kept, &twin] {
        assert!(
            message.contains(&format!(
                "{forge}: neovim/{} (id {})",
                source.repo, source.id
            )),
            "{message}"
        );
    }
    assert!(!message.contains("neovim/other"), "{message}");
    assert!(
        Migrator::get_pending_migrations(conn)
            .await
            .unwrap()
            .iter()
            .any(|m| m.name() == "m0026_source_repo_nocase")
    );
    source::Entity::delete_by_id(twin.id)
        .exec(conn)
        .await
        .unwrap();
    Migrator::up(conn, None).await.unwrap();
    assert!(new_source(conn, "NEOVIM").await.insert(conn).await.is_err());
}

/// Jumping several versions, the check runs before any migration: the
/// database stays as the previous version left it.
async fn sources_differing_in_case_stop_a_longer_upgrade(conn: &DatabaseConnection) {
    down_to_before(conn, "m0025_user_session_epoch").await;
    let kept = insert_source(conn, "neovim").await;
    let twin = insert_source(conn, "NeoVim").await;
    let message = run_migrations(conn).await.unwrap_err().to_string();
    for source in [&kept, &twin] {
        assert!(message.contains(&source.id.to_string()), "{message}");
    }
    let pending: Vec<String> = Migrator::get_pending_migrations(conn)
        .await
        .unwrap()
        .iter()
        .map(|m| m.name().to_owned())
        .collect();
    assert_eq!(
        pending,
        ["m0025_user_session_epoch", "m0026_source_repo_nocase"]
    );
}

/// Upgrading to the scripts keeping markers in a directory of root's
/// raises the revision of every recipe in use, once.
async fn recipes_get_a_revision_for_new_scripts(conn: &DatabaseConnection) {
    down_to_before(conn, "m0021_rebuild_recipe_packages").await;
    let used = insert_source(conn, "used").await;
    let removed = insert_source(conn, "removed").await;
    for (source, deleted_at) in [(&used, None), (&removed, Some(Utc::now()))] {
        // No `published_from` column yet: nothing read back.
        recipe::Entity::insert(recipe::ActiveModel {
            source_id: Set(source.id),
            recipe: Set(json!({})),
            revision: Set(3),
            updated_at: Set(Utc::now()),
            deleted_at: Set(deleted_at),
            published_from: sea_orm::ActiveValue::NotSet,
        })
        .exec_without_returning(conn)
        .await
        .unwrap();
    }
    Migrator::up(conn, None).await.unwrap();
    Migrator::up(conn, None).await.unwrap();
    for (source, revision) in [(&used, 4), (&removed, 3)] {
        let row = recipe::Entity::find_by_id(source.id)
            .one(conn)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.revision, revision);
        // m0022: nothing built before the upgrade is published again.
        assert_eq!(row.published_from, 4);
    }
}

/// m0022 run again with its column already there sets the floors again.
async fn the_publication_floor_migration_runs_again(conn: &DatabaseConnection) {
    use sea_orm::ConnectionTrait;
    let source = insert_source(conn, "again").await;
    recipe::ActiveModel {
        source_id: Set(source.id),
        recipe: Set(json!({})),
        revision: Set(5),
        updated_at: Set(Utc::now()),
        deleted_at: Set(None),
        published_from: Set(0),
    }
    .insert(conn)
    .await
    .unwrap();
    conn.execute_unprepared(
        "DELETE FROM seaql_migrations WHERE version = 'm0022_recipe_publish_floor'",
    )
    .await
    .unwrap();
    Migrator::up(conn, None).await.unwrap();
    let row = recipe::Entity::find_by_id(source.id)
        .one(conn)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.published_from, 5);
}

/// Who downloaded the files cached before the proofs is unknown: none is
/// proven, each origin verifies its own on its next request. A proof goes
/// with its entry.
async fn files_cached_before_the_proofs_are_proven_by_no_origin(conn: &DatabaseConnection) {
    down_to_before(conn, "m0023_cache_proofs").await;
    let source = insert_source(conn, "before").await;
    let sha = "d".repeat(64);
    let now = Utc::now();
    cache_entry::ActiveModel {
        sha256: Set(sha.clone()),
        size: Set(10),
        storage_key: Set("packages/dd/d".into()),
        created_at: Set(now),
        last_access_at: Set(now),
        hit_count: Set(4),
    }
    .insert(conn)
    .await
    .unwrap();
    Migrator::up(conn, None).await.unwrap();
    assert_eq!(
        cache_entry::Entity::find().all(conn).await.unwrap().len(),
        1
    );
    assert!(
        cache_proof::Entity::find()
            .all(conn)
            .await
            .unwrap()
            .is_empty()
    );

    let proof = || cache_proof::ActiveModel {
        sha256: Set(sha.clone()),
        forge_id: Set(source.forge_id),
        owner: Set(source.owner.clone()),
        repo: Set(source.repo.clone()),
        created_at: Set(now),
    };
    proof().insert(conn).await.unwrap();
    assert!(proof().insert(conn).await.is_err(), "one proof per origin");
    cache_entry::Entity::delete_by_id(sha.clone())
        .exec(conn)
        .await
        .unwrap();
    assert!(
        cache_proof::Entity::find()
            .all(conn)
            .await
            .unwrap()
            .is_empty()
    );
    // No proof without its entry.
    assert!(proof().insert(conn).await.is_err());
}

/// The migration can be rolled back and applied again.
async fn migrations_are_reversible(conn: &DatabaseConnection) {
    // Every migration rolls back, then applies again.
    Migrator::down(conn, None).await.unwrap();
    Migrator::up(conn, None).await.unwrap();
    seeds_default_forge_and_shelves(conn).await;
}

// --- SQLite: one fresh database per scenario --------------------------------

#[tokio::test]
async fn sqlite_seeds_default_forge_and_shelves() {
    seeds_default_forge_and_shelves(&sqlite().await).await;
}

#[tokio::test]
async fn sqlite_every_entity_round_trips() {
    every_entity_round_trips(&sqlite().await).await;
}

#[tokio::test]
async fn sqlite_deleting_a_source_cascades() {
    deleting_a_source_cascades(&sqlite().await).await;
}

#[tokio::test]
async fn sqlite_grants_are_unique_per_subject_and_object() {
    grants_are_unique_per_subject_and_object(&sqlite().await).await;
}

#[tokio::test]
async fn sqlite_sources_are_unique_per_forge() {
    sources_are_unique_per_forge(&sqlite().await).await;
}

#[tokio::test]
async fn sqlite_sources_are_unique_whatever_the_case() {
    sources_are_unique_whatever_the_case(&sqlite().await).await;
}

#[tokio::test]
async fn sqlite_sources_differing_in_case_stop_the_upgrade() {
    sources_differing_in_case_stop_the_upgrade(&sqlite().await).await;
}

#[tokio::test]
async fn sqlite_sources_differing_in_case_stop_a_longer_upgrade() {
    sources_differing_in_case_stop_a_longer_upgrade(&sqlite().await).await;
}

#[tokio::test]
async fn sqlite_recipes_get_a_revision_for_new_scripts() {
    recipes_get_a_revision_for_new_scripts(&sqlite().await).await;
}

#[tokio::test]
async fn sqlite_the_publication_floor_migration_runs_again() {
    the_publication_floor_migration_runs_again(&sqlite().await).await;
}

#[tokio::test]
async fn sqlite_files_cached_before_the_proofs_are_proven_by_no_origin() {
    files_cached_before_the_proofs_are_proven_by_no_origin(&sqlite().await).await;
}

#[tokio::test]
async fn sqlite_migrations_are_reversible() {
    migrations_are_reversible(&sqlite().await).await;
}

// --- PostgreSQL: one database, wiped between scenarios ----------------------

#[tokio::test]
async fn postgres_scenarios() {
    let Ok(url) = std::env::var("FORGESHELF_TEST_POSTGRES_URL") else {
        eprintln!("FORGESHELF_TEST_POSTGRES_URL not set: PostgreSQL scenarios skipped");
        return;
    };
    let conn = connect(&url).await.unwrap();
    macro_rules! fresh {
        ($scenario:ident) => {
            Migrator::fresh(&conn).await.unwrap();
            $scenario(&conn).await;
        };
    }
    fresh!(seeds_default_forge_and_shelves);
    fresh!(every_entity_round_trips);
    fresh!(deleting_a_source_cascades);
    fresh!(grants_are_unique_per_subject_and_object);
    fresh!(sources_are_unique_per_forge);
    fresh!(sources_are_unique_whatever_the_case);
    fresh!(sources_differing_in_case_stop_the_upgrade);
    fresh!(sources_differing_in_case_stop_a_longer_upgrade);
    fresh!(recipes_get_a_revision_for_new_scripts);
    fresh!(the_publication_floor_migration_runs_again);
    fresh!(files_cached_before_the_proofs_are_proven_by_no_origin);
    fresh!(migrations_are_reversible);
}
