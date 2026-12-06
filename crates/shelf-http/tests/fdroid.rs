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
