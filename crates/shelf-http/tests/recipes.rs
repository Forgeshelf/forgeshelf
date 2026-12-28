//! Recipes through the API, and a package built from one served like any
//! other.

mod common;

use std::collections::HashSet;
use std::io::Write;
use std::sync::Arc;

use actix_web::test;
use chrono::Utc;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shelf_core::model::{Channel, ForgeKind, PackageFormat, Role, ShelfFormat};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    ForgeRepository, RecipeRepository, ReleaseRepository, ShelfRepository, SnapshotRepository,
    SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

async fn source(repo: &SeaOrmRepository) -> Uuid {
    source_named(repo, "tool").await
}

async fn source_named(repo: &SeaOrmRepository, name: &str) -> Uuid {
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    repo.create_source(
        github.id,
        SourceInput {
            owner: "acme".into(),
            repo: name.into(),
            enabled: true,
            private: false,
            rules: SelectionRules {
                formats: vec![PackageFormat::Deb],
                architectures: vec![],
                include_pattern: None,
                exclude_pattern: None,
                keep_releases: Some(1),
                include_prereleases: false,
            },
            poll_interval_secs: 3600,
        },
    )
    .await
    .unwrap()
    .id
}

fn recipe() -> Value {
    json!({
        "packageName": "tool",
        "description": "A tool",
        "license": "MIT",
        "assets": [{ "pattern": "linux_amd64\\.tar\\.gz$", "architecture": "amd64" }],
    })
}

fn put(id: Uuid, token: &str, body: &Value) -> actix_http::Request {
    test::TestRequest::put()
        .uri(&format!("/api/v1/sources/{id}/recipe"))
        .insert_header(("authorization", format!("Bearer {token}")))
        .set_json(body)
        .to_request()
}

fn call(method: &str, id: Uuid, token: &str) -> actix_http::Request {
    let req = match method {
        "GET" => test::TestRequest::get(),
        _ => test::TestRequest::delete(),
    };
    req.uri(&format!("/api/v1/sources/{id}/recipe"))
        .insert_header(("authorization", format!("Bearer {token}")))
        .to_request()
}

/// `read` on one source.
async fn read_grant(repo: &SeaOrmRepository, user: Uuid, source: Uuid) {
    grant(repo, user, source, shelf_core::model::GrantLevel::Read).await;
}

async fn grant(
    repo: &SeaOrmRepository,
    user: Uuid,
    source: Uuid,
    level: shelf_core::model::GrantLevel,
) {
    use sea_orm::ActiveModelTrait;
    use sea_orm::ActiveValue::Set;
    use shelf_core::access::{Object, Subject};
    let object = Object::Source(source);
    shelf_persistence::entity::grant::ActiveModel {
        id: Set(Uuid::now_v7()),
        subject_kind: Set(Subject::User(user).kind().as_str().into()),
        subject_id: Set(user),
        object_kind: Set(object.kind().as_str().into()),
        object_id: Set(object.id()),
        level: Set(level.as_str().into()),
        created_by: Set(None),
        origin: Set("local".into()),
        created_at: Set(Utc::now()),
    }
    .insert(repo.connection())
    .await
    .unwrap();
}

#[actix_web::test]
async fn recipes_are_read_by_readers_and_written_by_maintainers() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let viewer = common::create_user(&repo, "viewer", Role::User).await;
    let viewer_id = viewer.id;
    let (admin, viewer) = (common::token(&admin), common::token(&viewer));
    let id = source(&repo).await;
    read_grant(&repo, viewer_id, id).await;
    let (trigger, mut polls) = shelf_http::worker::PollTrigger::channel();
    let app = common::app_with_trigger(repo.clone(), Some(trigger)).await;

    let resp = test::call_service(&app, call("GET", id, &admin)).await;
    assert_eq!(resp.status(), 404);
    let resp = test::call_service(&app, put(Uuid::now_v7(), &admin, &recipe())).await;
    assert_eq!(resp.status(), 404);
    let resp = test::call_service(&app, put(id, &viewer, &recipe())).await;
    assert_eq!(resp.status(), 403);

    let mut bad = recipe();
    bad["packageName"] = json!("Tool");
    let resp = test::call_service(&app, put(id, &admin, &bad)).await;
    assert_eq!(resp.status(), 400);
    let mut unknown = recipe();
    unknown["postinst"] = json!("rm -rf /");
    let resp = test::call_service(&app, put(id, &admin, &unknown)).await;
    assert_eq!(resp.status(), 400, "no free-form script");

    let mut escaping = recipe();
    escaping["directories"] = json!([{ "path": "/usr/bin" }]);
    let resp = test::call_service(&app, put(id, &admin, &escaping)).await;
    assert_eq!(
        resp.status(),
        400,
        "directories stay below /var, /run or /etc"
    );

    let mut service = recipe();
    service["user"] = json!({ "name": "tool" });
    service["service"] = json!({ "arguments": ["serve"], "enable": true });
    let resp = test::call_service(&app, put(id, &admin, &service)).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["service"]["restart"], "on-failure");
    assert_eq!(polls.try_recv().unwrap(), id);

    let resp = test::call_service(&app, put(id, &admin, &recipe())).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["revision"], 2);
    assert_eq!(body["packageName"], "tool");
    assert_eq!(polls.try_recv().unwrap(), id, "the source is polled again");

    // The same recipe again changes nothing.
    let resp = test::call_service(&app, put(id, &admin, &recipe())).await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["revision"], 2);
    assert!(polls.try_recv().is_err());

    let resp = test::call_service(&app, call("GET", id, &viewer)).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["assets"][0]["architecture"], "amd64");

    let resp = test::call_service(&app, call("DELETE", id, &viewer)).await;
    assert_eq!(resp.status(), 403);
    let resp = test::call_service(&app, call("DELETE", id, &admin)).await;
    assert_eq!(resp.status(), 204);
    let resp = test::call_service(&app, call("DELETE", id, &admin)).await;
    assert_eq!(resp.status(), 404);
}

fn tar_gz(path: &str, data: &[u8]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    tar.append_data(&mut header, path, data).unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&tar.into_inner().unwrap()).unwrap();
    gz.finish().unwrap()
}

fn hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

type Built = (
    SeaOrmRepository,
    Uuid,
    Arc<common::FileForge>,
    shelf_storage::BlobStore,
    Arc<shelf_sync::Builder>,
);

/// A source with a recipe and one release whose binary the forge serves.
async fn built_setup() -> Built {
    let repo = common::repo().await;
    let id = source(&repo).await;
    repo.set_recipe(id, serde_json::from_value(recipe()).unwrap())
        .await
        .unwrap();
    let forge = Arc::new(common::FileForge::default());
    let archive = tar_gz("tool-1.0/tool", b"\x7fELF the tool");
    let url = "https://github.com/acme/tool/releases/download/v1.0/tool_linux_amd64.tar.gz";
    forge.serve(url, archive.clone());
    repo.sync_releases(
        id,
        vec![ReleaseData {
            forge_release_id: "1".into(),
            tag: "v1.0".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![AssetData {
                forge_asset_id: "10".into(),
                name: "tool_linux_amd64.tar.gz".into(),
                size: archive.len() as u64,
                sha256: hex(&archive),
                sha256_claimed: false,
                download_url: url.into(),
                content_type: None,
                format: PackageFormat::Raw,
            }],
        }],
    )
    .await
    .unwrap();

    let store = shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap();
    let builder = Arc::new(shelf_sync::Builder::new(
        Arc::new(repo.clone()),
        forge.clone(),
        Arc::new(store.clone()),
    ));
    (repo, id, forge, store, builder)
}

/// A release deleted upstream and published again under its tag keeps its
/// version published: the package moves to the new release, nothing is
/// built again, and the janitor keeps it.
#[actix_web::test]
async fn a_release_recreated_under_its_tag_keeps_its_version_published() {
    let (repo, id, forge, store, builder) = built_setup().await;
    assert_eq!(
        builder.build_pending(Utc::now()).await.unwrap().built.len(),
        1
    );
    let mut recreated = repo.list_releases(id).await.unwrap().remove(0);
    let raw = recreated
        .assets
        .iter()
        .find(|a| !a.is_built())
        .unwrap()
        .clone();
    recreated.forge_release_id = "2".into();
    repo.sync_releases(
        id,
        vec![ReleaseData {
            forge_release_id: recreated.forge_release_id.clone(),
            tag: recreated.tag.clone(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![AssetData {
                forge_asset_id: "20".into(),
                name: raw.name.clone(),
                size: raw.size,
                sha256: raw.sha256.clone(),
                sha256_claimed: false,
                download_url: raw.download_url.clone(),
                content_type: None,
                format: PackageFormat::Raw,
            }],
        }],
    )
    .await
    .unwrap();
    let releases = repo.list_releases(id).await.unwrap();
    assert_eq!(releases.len(), 1);
    assert_eq!(releases[0].forge_release_id, "2");
    assert_eq!(
        releases[0].assets.iter().filter(|a| a.is_built()).count(),
        1
    );
    let round = builder.build_pending(Utc::now()).await.unwrap();
    assert!(round.built.is_empty(), "{:?}", round.built);

    let janitor = shelf_http::janitor::Janitor::new(
        Arc::new(common::cache_over(
            store.clone(),
            forge.clone(),
            Arc::new(repo.clone()),
        )),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        shelf_core::cache::CachePolicy {
            max_bytes: None,
            max_idle: None,
        },
    )
    .with_builder(builder.clone());
    let after_grace =
        Utc::now() + chrono::Duration::hours(shelf_http::janitor::REMOVED_GRACE_HOURS + 1);
    assert_eq!(janitor.run(after_grace).await.unwrap().built, 0);

    shelf_sync::Publisher::new(Arc::new(repo.clone()), common::test_key().signer)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let cache = common::cache_over(store.clone(), forge.clone(), Arc::new(repo.clone()));
    let app = common::app_full(repo.clone(), None, cache, forge.clone()).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/apt/dists/stable/main/binary-amd64/Packages")
            .to_request(),
    )
    .await;
    let packages = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    assert!(packages.contains("Version: 1.0-1\n"), "{packages}");
}

#[actix_web::test]
async fn built_packages_are_published_served_and_pruned() {
    let (repo, id, forge, store, builder) = built_setup().await;
    let built = builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(built.built, ["tool_1.0-1_amd64.deb"], "{:?}", built.failed);
    assert_eq!(forge.downloads(), 1);
    shelf_sync::Publisher::new(Arc::new(repo.clone()), common::test_key().signer)
        .publish_all(Utc::now())
        .await
        .unwrap();

    let cache = common::cache_over(store.clone(), forge.clone(), Arc::new(repo.clone()));
    let app = common::app_full(repo.clone(), None, cache, forge.clone()).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/apt/dists/stable/main/binary-amd64/Packages")
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let packages = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    assert!(packages.contains("Package: tool\n"), "{packages}");
    assert!(packages.contains("Version: 1.0-1\n"), "{packages}");
    let filename = packages
        .lines()
        .find_map(|l| l.strip_prefix("Filename: "))
        .unwrap()
        .to_owned();

    // Served from the store, without a download from the forge.
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("/apt/{filename}"))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let deb = test::read_body(resp).await;
    assert!(deb.starts_with(b"!<arch>\n"));
    assert!(packages.contains(&format!("SHA256: {}\n", hex(&deb))));
    assert_eq!(forge.downloads(), 1);

    // Still published: the janitor keeps it, even if no snapshot listed it.
    let janitor = shelf_http::janitor::Janitor::new(
        Arc::new(common::cache_over(
            store.clone(),
            forge.clone(),
            Arc::new(repo.clone()),
        )),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        shelf_core::cache::CachePolicy {
            max_bytes: None,
            max_idle: None,
        },
    )
    .with_builder(builder.clone());
    assert_eq!(janitor.run(Utc::now()).await.unwrap().built, 0);

    // Without its recipe, the current snapshot still lists it: kept.
    repo.delete_recipe(id).await.unwrap();
    assert_eq!(janitor.run(Utc::now()).await.unwrap().built, 0);
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("/apt/{filename}"))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);

    // Once nothing lists it, it goes.
    assert!(builder.prune(&HashSet::new()).await.unwrap().deleted.len() == 1);
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("/apt/{filename}"))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 404);
}

#[actix_web::test]
async fn the_janitor_keeps_what_any_format_s_snapshot_lists() {
    let (repo, id, forge, store, builder) = built_setup().await;
    let source = repo.find_source(id).await.unwrap().unwrap();
    let formats = vec![
        PackageFormat::Deb,
        PackageFormat::Rpm,
        PackageFormat::Arch,
        PackageFormat::Alpine,
    ];
    repo.update_source(
        id,
        SourceInput {
            owner: source.owner,
            repo: source.repo,
            enabled: true,
            private: source.private,
            rules: SelectionRules {
                formats,
                ..source.rules
            },
            poll_interval_secs: source.poll_interval_secs,
        },
    )
    .await
    .unwrap();
    let built = builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(built.built.len(), 4, "{:?}", built.failed);
    shelf_sync::Publisher::new(Arc::new(repo.clone()), common::test_key().signer)
        .publish_all(Utc::now())
        .await
        .unwrap();
    for format in [
        ShelfFormat::Apt,
        ShelfFormat::Rpm,
        ShelfFormat::Arch,
        ShelfFormat::Alpine,
    ] {
        let shelf = repo.find_shelf(format, "default").await.unwrap().unwrap();
        let snapshot = repo
            .current_snapshot(shelf.id, Channel::Stable)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(snapshot.packages, 1, "{format:?}");
    }

    // No longer published, but every format's snapshot lists its package;
    // one more no snapshot lists goes in the same round.
    repo.delete_recipe(id).await.unwrap();
    let release = repo.list_releases(id).await.unwrap()[0].id;
    let stray = "e".repeat(64);
    repo.record_built_asset(
        release,
        AssetData {
            forge_asset_id: shelf_core::recipe::built_asset_id(
                1,
                PackageFormat::Deb,
                "arm64",
                &stray,
            ),
            name: "tool_1.0-1_arm64.deb".into(),
            size: 1,
            download_url: format!("{}built/ee/{stray}", shelf_core::recipe::BUILT_PREFIX),
            sha256: stray,
            sha256_claimed: false,
            content_type: None,
            format: PackageFormat::Deb,
        },
    )
    .await
    .unwrap();
    let janitor = shelf_http::janitor::Janitor::new(
        Arc::new(shelf_http::cache::PackageCache::new(
            store.clone(),
            forge.clone(),
            Arc::new(repo.clone()),
        )),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        shelf_core::cache::CachePolicy {
            max_bytes: None,
            max_idle: None,
        },
    )
    .with_builder(builder.clone());
    // The release leaves the forge: its raw input, listed nowhere, goes
    // after the grace period.
    repo.sync_releases(id, Vec::new()).await.unwrap();
    let summary = janitor.run(Utc::now()).await.unwrap();
    assert_eq!((summary.built, summary.removed_assets), (1, 0));
    let after_grace =
        Utc::now() + chrono::Duration::hours(shelf_http::janitor::REMOVED_GRACE_HOURS + 1);
    let summary = janitor.run(after_grace).await.unwrap();
    assert_eq!((summary.built, summary.removed_assets), (0, 1));
    assert_eq!(repo.list_built_assets().await.unwrap().len(), 4);
    assert_eq!(
        builder.prune(&HashSet::new()).await.unwrap().deleted.len(),
        4
    );
}

#[actix_web::test]
async fn deleting_a_source_deletes_its_built_files() {
    let (repo, id, forge, store, builder) = built_setup().await;
    builder.build_pending(Utc::now()).await.unwrap();
    let key = repo.list_built_assets().await.unwrap()[0]
        .asset
        .built_storage_key()
        .unwrap()
        .to_owned();
    assert!(store.size(&key).await.unwrap().is_some());

    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let cache = common::cache_over(store.clone(), forge.clone(), Arc::new(repo.clone()));
    let app = common::app_with_builder(repo.clone(), cache, forge, builder).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::delete()
            .uri(&format!("/api/v1/sources/{id}"))
            .insert_header(("authorization", format!("Bearer {}", common::token(&admin))))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 204);
    assert_eq!(store.size(&key).await.unwrap(), None);
}

#[actix_web::test]
async fn maintainers_write_recipes_only_when_the_instance_allows_it() {
    let repo = common::repo().await;
    let maintainer = common::create_user(&repo, "maintainer", Role::User).await;
    let id = source(&repo).await;
    grant(
        &repo,
        maintainer.id,
        id,
        shelf_core::model::GrantLevel::Maintain,
    )
    .await;
    let token = common::token(&maintainer);

    let app = common::app(repo.clone()).await;
    let resp = test::call_service(&app, put(id, &token, &recipe())).await;
    assert_eq!(resp.status(), 403, "administrators only by default");
    let resp = test::call_service(&app, call("GET", id, &token)).await;
    assert_eq!(resp.status(), 404, "reading needs no more than read");

    // An instance administrator needs no grant on the source.
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let resp = test::call_service(&app, put(id, &common::token(&admin), &recipe())).await;
    assert_eq!(resp.status(), 200);

    let app = common::app_with_maintainer_recipes(repo.clone()).await;
    let resp = test::call_service(&app, put(id, &token, &recipe())).await;
    assert_eq!(resp.status(), 200);
    let resp = test::call_service(&app, call("DELETE", id, &token)).await;
    assert_eq!(resp.status(), 204);
}

fn post_preview(id: Uuid, token: &str, body: &Value) -> actix_http::Request {
    test::TestRequest::post()
        .uri(&format!("/api/v1/sources/{id}/recipe/preview"))
        .insert_header(("authorization", format!("Bearer {token}")))
        .set_json(body)
        .to_request()
}

#[actix_web::test]
async fn previews_show_the_packages_and_warn_about_names() {
    let repo = common::repo().await;
    let viewer = common::create_user(&repo, "viewer", Role::User).await;
    let id = source(&repo).await;
    read_grant(&repo, viewer.id, id).await;
    let token = common::token(&viewer);
    let app = common::app(repo.clone()).await;

    let resp = test::call_service(&app, post_preview(id, &token, &recipe())).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["recipe"]["packageName"], "tool");
    assert_eq!(body["preview"]["files"][0]["path"], "/usr/bin/tool");
    assert!(
        body["preview"]["debControl"]
            .as_str()
            .unwrap()
            .contains("Version: 1.0.0-1\n")
    );
    assert_eq!(body["warnings"], json!([]));

    // A name the distributions ship is refused.
    let mut curl = recipe();
    curl["packageName"] = json!("curl");
    let resp = test::call_service(&app, post_preview(id, &token, &curl)).await;
    assert_eq!(resp.status(), 400);
    let body: Value = test::read_body_json(resp).await;
    assert!(
        body["error"].as_str().unwrap().contains("such as curl-bin"),
        "{body}"
    );

    let mut unbound = recipe();
    unbound["verify"] = json!({ "checksums": "^SHA256SUMS$" });
    let resp = test::call_service(&app, post_preview(id, &token, &unbound)).await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["warnings"], json!([{ "code": "checksNotBoundToTag" }]));
    unbound["verify"]["sigstore"] = json!({
        "bundle": "{asset}.sigstore.json",
        "identity": "https://github.com/acme/tool/.github/workflows/release.yml@refs/tags/{tag}",
    });
    let resp = test::call_service(&app, post_preview(id, &token, &unbound)).await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["warnings"], json!([]));

    let mut bad = recipe();
    bad["packageName"] = json!("Bad");
    let resp = test::call_service(&app, post_preview(id, &token, &bad)).await;
    assert_eq!(resp.status(), 400);

    // A reader sees the recipe, not as editable.
    repo.set_recipe(id, serde_json::from_value(recipe()).unwrap())
        .await
        .unwrap();
    let resp = test::call_service(&app, call("GET", id, &token)).await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["editable"], false);
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("/api/v1/sources/{id}/recipe/access"))
            .insert_header(("authorization", format!("Bearer {token}")))
            .to_request(),
    )
    .await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["editable"], false);
}

#[actix_web::test]
async fn build_states_and_retries_go_through_the_api() {
    let (repo, id, forge, store, builder) = built_setup().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);
    let cache = common::cache_over(store.clone(), forge.clone(), Arc::new(repo.clone()));
    let app = common::app_with_builder(repo.clone(), cache, forge, builder.clone()).await;
    let builds = |token: String| {
        test::TestRequest::get()
            .uri(&format!("/api/v1/sources/{id}/builds"))
            .insert_header(("authorization", format!("Bearer {token}")))
            .to_request()
    };

    let resp = test::call_service(&app, builds(token.clone())).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body[0]["status"], "pending");
    assert_eq!(body[0]["architecture"], "amd64");
    assert_eq!(body[0]["format"], "deb");

    builder.build_pending(Utc::now()).await.unwrap();
    let resp = test::call_service(&app, builds(token.clone())).await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body[0]["status"], "built");
    assert_eq!(body[0]["name"], "tool_1.0-1_amd64.deb");

    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri(&format!("/api/v1/sources/{id}/builds/retry"))
            .insert_header(("authorization", format!("Bearer {token}")))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 202);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["retried"], 0, "nothing had failed");
}

#[actix_web::test]
async fn other_sources_are_named_only_to_their_readers() {
    use shelf_core::package::{MetaKey, PackageSummary, ParsedMeta};
    use shelf_core::repository::PackageMetaRepository;
    let repo = common::repo().await;
    let viewer = common::create_user(&repo, "viewer", Role::User).await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let mine = source(&repo).await;
    read_grant(&repo, viewer.id, mine).await;
    // Another source publishes a package named "tool".
    let other = source_named(&repo, "other").await;
    let sha = "e".repeat(64);
    repo.sync_releases(
        other,
        vec![ReleaseData {
            forge_release_id: "1".into(),
            tag: "v1".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![AssetData {
                forge_asset_id: "1".into(),
                name: "tool_1_amd64.deb".into(),
                size: 1,
                sha256: sha.clone(),
                sha256_claimed: false,
                download_url: "https://example.test/tool.deb".into(),
                content_type: None,
                format: PackageFormat::Deb,
            }],
        }],
    )
    .await
    .unwrap();
    repo.store_package_meta(
        &MetaKey {
            format: PackageFormat::Deb,
            parser_version: 1,
            sha256: sha,
            scope: other,
        },
        ParsedMeta {
            summary: PackageSummary {
                name: "tool".into(),
                version: "1".into(),
                arch: "amd64".into(),
            },
            data: "{}".into(),
        },
    )
    .await
    .unwrap();
    let app = common::app(repo.clone()).await;

    let resp =
        test::call_service(&app, post_preview(mine, &common::token(&viewer), &recipe())).await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(
        body["warnings"],
        json!([{ "code": "otherSources", "name": "tool", "sources": [], "hidden": 1 }]),
        "the viewer cannot read acme/other"
    );
    let resp =
        test::call_service(&app, post_preview(mine, &common::token(&admin), &recipe())).await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["warnings"][0]["sources"], json!(["acme/other"]));
}

#[actix_web::test]
async fn recipe_routes_check_rights_and_sources() {
    let (repo, id, forge, store, builder) = built_setup().await;
    let stranger = common::create_user(&repo, "stranger", Role::User).await;
    let viewer = common::create_user(&repo, "viewer", Role::User).await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    read_grant(&repo, viewer.id, id).await;
    let cache = common::cache_over(store.clone(), forge.clone(), Arc::new(repo.clone()));
    let app = common::app_with_builder(repo.clone(), cache, forge, builder).await;
    let req = |method: &str, path: String, user: &shelf_core::user::User| {
        let req = match method {
            "GET" => test::TestRequest::get(),
            _ => test::TestRequest::post().set_json(recipe()),
        };
        req.uri(&path)
            .insert_header(("authorization", format!("Bearer {}", common::token(user))))
            .to_request()
    };
    let status = |r: actix_web::dev::ServiceResponse| r.status().as_u16();

    for path in ["builds", "recipe/access"] {
        let path = format!("/api/v1/sources/{id}/{path}");
        assert_eq!(
            status(test::call_service(&app, req("GET", path, &stranger)).await),
            403
        );
    }
    let preview = format!("/api/v1/sources/{id}/recipe/preview");
    assert_eq!(
        status(test::call_service(&app, req("POST", preview, &stranger)).await),
        403
    );
    let retry = format!("/api/v1/sources/{id}/builds/retry");
    assert_eq!(
        status(test::call_service(&app, req("POST", retry, &viewer)).await),
        403
    );

    let unknown = Uuid::now_v7();
    for (method, path) in [
        ("GET", format!("/api/v1/sources/{unknown}/recipe/access")),
        ("POST", format!("/api/v1/sources/{unknown}/recipe/preview")),
        ("GET", format!("/api/v1/sources/{unknown}/builds")),
        ("POST", format!("/api/v1/sources/{unknown}/builds/retry")),
    ] {
        assert_eq!(
            status(test::call_service(&app, req(method, path, &admin)).await),
            404
        );
    }

    let resp = test::call_service(
        &app,
        req("GET", format!("/api/v1/sources/{id}/recipe"), &admin),
    )
    .await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["editable"], true);
}

#[actix_web::test]
async fn api_tokens_follow_their_scope_on_recipes() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let mine = source(&repo).await;
    let other = source_named(&repo, "other").await;
    repo.set_recipe(mine, serde_json::from_value(recipe()).unwrap())
        .await
        .unwrap();
    let app = common::app(repo.clone()).await;
    // An admin's token scoped to reading one source.
    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/api-tokens")
            .insert_header(("authorization", format!("Bearer {}", common::token(&admin))))
            .set_json(json!({
                "name": "reader",
                "scopes": [{ "object": "source", "id": mine, "level": "read" }],
                "expiresInDays": 1,
            }))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    let secret = created["secret"].as_str().unwrap().to_owned();

    let resp = test::call_service(&app, call("GET", mine, &secret)).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(
        body["editable"], false,
        "the token cannot write, its admin could"
    );
    let resp = test::call_service(&app, post_preview(other, &secret, &recipe())).await;
    assert_eq!(resp.status(), 403, "outside its scope");
}

#[actix_web::test]
async fn keyless_checks_are_saved_and_attestations_need_github() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let id = source(&repo).await;
    let app = common::app_with_trigger(repo.clone(), None).await;

    // What the uv catalog entry sets: its checksum files and its
    // attestations, made on its main branch.
    let uv = json!({
        "packageName": "uv-bin",
        "description": "An extremely fast Python package and project manager",
        "license": "MIT OR Apache-2.0",
        "homepage": "https://docs.astral.sh/uv/",
        "binaryName": "uv",
        "binaryPath": "uv-*/uv",
        "assets": [
            { "pattern": "^uv-x86_64-unknown-linux-musl\\.tar\\.gz$", "architecture": "amd64" },
            { "pattern": "^uv-aarch64-unknown-linux-musl\\.tar\\.gz$", "architecture": "arm64" },
        ],
        "conflicts": ["uv"],
        "verify": {
            "checksums": "{asset}.sha256",
            "attestation": { "workflow": ".github/workflows/release.yml", "ref": "refs/heads/main" },
        },
    });
    let resp = test::call_service(&app, put(id, &admin, &uv)).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["verify"], uv["verify"]);

    let mut keyless = recipe();
    keyless["verify"] = json!({ "sigstore": {
        "bundle": "{asset}.sigstore.json",
        "identity": "https://github.com/acme/tool/.github/workflows/release.yml@refs/tags/v1.0.0",
    }});
    let resp = test::call_service(&app, put(id, &admin, &keyless)).await;
    assert_eq!(resp.status(), 200);
    // Keyless without an identity proves nothing.
    keyless["verify"]["sigstore"]
        .as_object_mut()
        .unwrap()
        .remove("identity");
    let resp = test::call_service(&app, put(id, &admin, &keyless)).await;
    assert_eq!(resp.status(), 400);

    // A source on another forge has no attestations.
    let codeberg = repo
        .upsert_forge(ForgeKind::Forgejo, "codeberg", "https://codeberg.org")
        .await
        .unwrap();
    let elsewhere = repo
        .create_source(
            codeberg.id,
            SourceInput {
                owner: "acme".into(),
                repo: "tool".into(),
                enabled: true,
                private: false,
                rules: SelectionRules {
                    formats: vec![PackageFormat::Deb],
                    architectures: vec![],
                    include_pattern: None,
                    exclude_pattern: None,
                    keep_releases: Some(1),
                    include_prereleases: false,
                },
                poll_interval_secs: 3600,
            },
        )
        .await
        .unwrap()
        .id;
    // The workflow is required: any workflow, on any branch, proves
    // nothing.
    let mut attested = recipe();
    attested["verify"] = json!({ "attestation": {} });
    let resp = test::call_service(&app, put(id, &admin, &attested)).await;
    assert_eq!(resp.status(), 400);
    let body: Value = test::read_body_json(resp).await;
    assert!(
        body.to_string()
            .contains("verify.attestation.workflow is required"),
        "{body}"
    );
    attested["verify"] = json!({ "attestation": { "workflow": ".github/workflows/release.yml" } });
    let resp = test::call_service(&app, put(elsewhere, &admin, &attested)).await;
    assert_eq!(resp.status(), 400);
    let body: Value = test::read_body_json(resp).await;
    assert!(body.to_string().contains("needs a GitHub source"), "{body}");
    let resp = test::call_service(&app, put(id, &admin, &attested)).await;
    assert_eq!(resp.status(), 200);
}

/// A recipe stored before distribution names were refused: shown, reported
/// as invalid by its builds, and fixed by renaming it.
#[actix_web::test]
async fn a_recipe_stored_under_a_distribution_name_is_reported_then_renamed() {
    let (repo, id, forge, store, builder) = built_setup().await;
    let published = |repo: SeaOrmRepository| async move {
        repo.list_releases(id)
            .await
            .unwrap()
            .iter()
            .flat_map(|r| &r.assets)
            .filter(|a| a.is_built())
            .map(|a| a.name.clone())
            .collect::<Vec<_>>()
    };
    builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(published(repo.clone()).await, ["tool_1.0-1_amd64.deb"]);
    let mut curl = recipe();
    curl["packageName"] = json!("curl");
    repo.set_recipe(id, serde_json::from_value(curl.clone()).unwrap())
        .await
        .unwrap();
    // What it built leaves the indexes.
    assert!(published(repo.clone()).await.is_empty());
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);
    let cache = common::cache_over(store.clone(), forge.clone(), Arc::new(repo.clone()));
    let app = common::app_with_builder(repo.clone(), cache, forge, builder.clone()).await;
    let get = |uri: String| {
        test::TestRequest::get()
            .uri(&uri)
            .insert_header(("authorization", format!("Bearer {token}")))
            .to_request()
    };

    let resp = test::call_service(&app, call("GET", id, &token)).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["packageName"], "curl");
    let resp = test::call_service(&app, get("/api/v1/sources".into())).await;
    assert_eq!(resp.status(), 200);

    let summary = builder.build_pending(Utc::now()).await.unwrap();
    assert!(summary.built.is_empty());
    assert!(
        summary.failed.iter().any(|f| f.contains("curl-bin")),
        "{:?}",
        summary.failed
    );
    let resp = test::call_service(&app, get(format!("/api/v1/sources/{id}/builds"))).await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body[0]["status"], "skipped", "{body}");
    assert_eq!(body[0]["reason"]["code"], "invalidRecipe", "{body}");
    assert!(
        body[0]["reason"]["error"]
            .as_str()
            .unwrap()
            .contains("repositories ship"),
        "{body}"
    );

    // Saving it again under that name is refused; a new name builds.
    let resp = test::call_service(&app, put(id, &token, &curl)).await;
    assert_eq!(resp.status(), 400);
    curl["packageName"] = json!("curl-bin");
    curl["binaryName"] = json!("tool");
    let resp = test::call_service(&app, put(id, &token, &curl)).await;
    assert_eq!(resp.status(), 200);
    let summary = builder.build_pending(Utc::now()).await.unwrap();
    assert!(summary.failed.is_empty(), "{:?}", summary.failed);
    assert!(
        summary.built.iter().any(|b| b.starts_with("curl-bin_")),
        "{:?}",
        summary.built
    );
    // Only the renamed package is published: the old one stays out.
    let names = published(repo.clone()).await;
    assert!(
        !names.is_empty() && names.iter().all(|n| n.starts_with("curl-bin_")),
        "{names:?}"
    );
}
