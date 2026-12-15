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
use shelf_core::model::{ForgeKind, PackageFormat, Role};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    ForgeRepository, RecipeRepository, ReleaseRepository, SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

async fn source(repo: &SeaOrmRepository) -> Uuid {
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    repo.create_source(
        github.id,
        SourceInput {
            owner: "acme".into(),
            repo: "tool".into(),
            enabled: true,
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

    let cache =
        shelf_http::cache::PackageCache::new(store.clone(), forge.clone(), Arc::new(repo.clone()));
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
        Arc::new(shelf_http::cache::PackageCache::new(
            store.clone(),
            forge.clone(),
            Arc::new(repo.clone()),
        )),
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
    let cache =
        shelf_http::cache::PackageCache::new(store.clone(), forge.clone(), Arc::new(repo.clone()));
    let app = common::app_full(repo.clone(), None, cache, forge).await;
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
