//! The F-Droid repository routes.

mod common;

use std::sync::Arc;

use actix_web::test;
use chrono::Utc;
use shelf_core::model::{ShelfFormat, Visibility};
use shelf_core::repository::ShelfRepository;

fn get(uri: &str) -> actix_http::Request {
    test::TestRequest::get().uri(uri).to_request()
}

#[actix_web::test]
async fn the_index_is_served_at_the_repo_paths_clients_add() {
    let repo = common::repo().await;
    let key = common::test_key();
    shelf_sync::Publisher::new(Arc::new(repo.clone()), key.signer.clone())
        .with_jar_signer(key.jar.clone())
        .publish_all(Utc::now())
        .await
        .unwrap();
    let app = common::app(repo.clone()).await;

    for (uri, content_type) in [
        ("/fdroid/repo/entry.jar", "application/java-archive"),
        ("/fdroid/repo/entry.json", "application/json"),
        ("/fdroid/repo/index-v2.json", "application/json"),
        ("/fdroid/repo/index-v1.jar", "application/java-archive"),
        (
            "/fdroid/prerelease/repo/entry.jar",
            "application/java-archive",
        ),
        ("/s/default/fdroid/repo/index-v1.json", "application/json"),
    ] {
        let resp = test::call_service(&app, get(uri)).await;
        assert_eq!(resp.status(), 200, "{uri}");
        assert_eq!(
            resp.headers().get("content-type").unwrap(),
            content_type,
            "{uri}"
        );
    }
    let resp = test::call_service(&app, get("/fdroid/repo/index-v2.json")).await;
    let index: serde_json::Value = test::read_body_json(resp).await;
    assert_eq!(
        index["repo"]["address"], "/fdroid/repo",
        "relative without a public URL"
    );
    let resp = test::call_service(&app, get("/fdroid/prerelease/repo/index-v2.json")).await;
    let index: serde_json::Value = test::read_body_json(resp).await;
    assert_eq!(index["repo"]["address"], "/fdroid/prerelease/repo");

    // entry.json names a copy of the index by its hash, served long after a
    // newer publication, as a client holding that entry asks for it.
    let resp = test::call_service(&app, get("/fdroid/repo/entry.json")).await;
    let entry: serde_json::Value = test::read_body_json(resp).await;
    let named = format!("/fdroid/repo{}", entry["index"]["name"].as_str().unwrap());
    assert!(named.ends_with("-index-v2.json"), "{named}");
    let resp = test::call_service(&app, get(&named)).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        resp.headers().get("cache-control").unwrap(),
        "public, max-age=31536000, immutable"
    );
    let fdroid = repo
        .find_shelf(ShelfFormat::Fdroid, "default")
        .await
        .unwrap()
        .unwrap();
    shelf_core::repository::SnapshotRepository::publish_snapshot(
        &repo,
        shelf_core::snapshot::NewSnapshot {
            valid_until: None,
            shelf_id: fdroid.id,
            channel: shelf_core::model::Channel::Stable,
            fingerprint: "newer".into(),
            packages: 0,
            files: vec![("entry.json".into(), b"{}".to_vec())],
        },
    )
    .await
    .unwrap();
    assert_eq!(test::call_service(&app, get(&named)).await.status(), 200);
    let other = format!("/fdroid/repo/{}-index-v2.json", "a".repeat(64));
    assert_eq!(test::call_service(&app, get(&other)).await.status(), 404);

    for missing in [
        "/fdroid/repo/nothing.json",
        "/fdroid/nightly/repo/entry.jar",
        "/fdroid/entry.jar",
        "/fdroid/repo/icons/xyz.png",
        "/fdroid/repo/icons/abababababababababababababababababababababababababababababababab.png",
    ] {
        assert_eq!(
            test::call_service(&app, get(missing)).await.status(),
            404,
            "{missing}"
        );
    }

    // Private: a read token is needed, as for apt and rpm.
    let fdroid = repo
        .find_shelf(ShelfFormat::Fdroid, "default")
        .await
        .unwrap()
        .unwrap();
    repo.set_shelf_visibility(fdroid.id, Visibility::Private)
        .await
        .unwrap();
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(&app, get("/fdroid/repo/entry.jar")).await;
    assert_eq!(resp.status(), 401);
    assert!(resp.headers().contains_key("www-authenticate"));
}

#[actix_web::test]
async fn apks_are_served_flat_at_the_repository_root() {
    use shelf_core::model::{ForgeKind, PackageFormat};
    use shelf_core::release::{AssetData, ReleaseData};
    use shelf_core::repository::{ForgeRepository, ReleaseRepository, SourceRepository};
    use shelf_core::source::{SelectionRules, SourceInput};
    let repo = common::repo().await;
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let source = repo
        .create_source(
            github.id,
            SourceInput {
                owner: "o".into(),
                repo: "app".into(),
                enabled: true,
                private: false,
                rules: SelectionRules {
                    formats: vec![PackageFormat::Apk],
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
    let sha = "ab".repeat(32);
    repo.sync_releases(
        source.id,
        vec![ReleaseData {
            forge_release_id: "1".into(),
            tag: "v1".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![AssetData {
                forge_asset_id: "a".into(),
                name: "app.apk".into(),
                size: 4321,
                sha256: sha.clone(),
                sha256_claimed: false,
                download_url: "https://example.invalid/app.apk".into(),
                content_type: None,
                format: PackageFormat::Apk,
            }],
        }],
    )
    .await
    .unwrap();
    let app = common::app(repo).await;
    let head = |uri: String| {
        test::TestRequest::default()
            .method(actix_web::http::Method::HEAD)
            .uri(&uri)
            .to_request()
    };

    let resp = test::call_service(&app, head(format!("/fdroid/repo/{sha}_app.apk"))).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers().get("content-length").unwrap(), "4321");
    assert_eq!(
        resp.headers().get("content-type").unwrap(),
        "application/vnd.android.package-archive"
    );
    let unknown = format!("/fdroid/repo/{}_app.apk", "cd".repeat(32));
    assert_eq!(test::call_service(&app, head(unknown)).await.status(), 404);
}
