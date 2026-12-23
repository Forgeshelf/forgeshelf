//! Repository search and release preview, to add a source.

mod common;

use std::sync::Arc;

use actix_web::test;
use chrono::Utc;
use serde_json::Value;
use shelf_core::model::Role;
use shelf_forge::{ForgeAsset, ForgeRelease, RepoSummary};

fn asset(name: &str, sha256: bool) -> ForgeAsset {
    ForgeAsset {
        id: name.into(),
        name: name.into(),
        size: 1000,
        sha256: sha256.then(|| "a".repeat(64)),
        sha256_claimed: false,
        download_url: format!("https://example.invalid/{name}"),
        content_type: None,
    }
}

fn release(tag: &str, prerelease: bool, assets: Vec<ForgeAsset>) -> ForgeRelease {
    ForgeRelease {
        id: tag.into(),
        tag: tag.into(),
        name: None,
        prerelease,
        published_at: Utc::now(),
        assets,
        url: None,
    }
}

fn get(uri: &str, token: &str) -> actix_http::Request {
    test::TestRequest::get()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request()
}

#[actix_web::test]
async fn the_preview_shows_the_latest_stable_release_by_format() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let viewer = common::token(&common::create_user(&repo, "viewer", Role::User).await);
    let forge = Arc::new(common::FileForge::default());
    *forge.releases.lock().unwrap() = Some(vec![
        release("v2-rc1", true, vec![asset("tool_2_amd64.deb", true)]),
        release(
            "v1",
            false,
            vec![
                asset("checksums.txt", true),
                asset("tool-1.x86_64.rpm", false),
                asset("tool_1_amd64.deb", true),
            ],
        ),
    ]);
    let cache = common::test_cache(&repo, forge.clone());
    let app = common::app_full(repo, None, cache, forge.clone()).await;

    let resp = test::call_service(&app, get("/api/v1/forge/preview?owner=o&repo=r", &viewer)).await;
    assert_eq!(resp.status(), 403, "only those who may add a source");

    let resp = test::call_service(&app, get("/api/v1/forge/preview?owner=o&repo=r", &admin)).await;
    assert_eq!(resp.status(), 200);
    let preview: Value = test::read_body_json(resp).await;
    assert_eq!(preview["tag"], "v1");
    assert_eq!(preview["private"], Value::Null, "the forge cannot tell");
    let assets: Vec<(String, Value, bool)> = preview["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["name"].as_str().unwrap().to_owned(),
                a["format"].clone(),
                a["verifiable"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        assets,
        [
            ("tool-1.x86_64.rpm".to_owned(), Value::from("rpm"), false),
            ("tool_1_amd64.deb".to_owned(), Value::from("deb"), true),
            ("checksums.txt".to_owned(), Value::Null, true),
        ]
    );

    *forge.repos.lock().unwrap() = vec![RepoSummary {
        owner: "o".into(),
        repo: "r".into(),
        description: None,
        stars: 0,
        private: true,
    }];
    let resp = test::call_service(&app, get("/api/v1/forge/preview?owner=o&repo=r", &admin)).await;
    let preview: Value = test::read_body_json(resp).await;
    assert_eq!(preview["private"], true);

    // No release, or no repository.
    *forge.releases.lock().unwrap() = Some(vec![]);
    let resp = test::call_service(&app, get("/api/v1/forge/preview?owner=o&repo=r", &admin)).await;
    assert_eq!(resp.status(), 404);
    *forge.releases.lock().unwrap() = None;
    let resp =
        test::call_service(&app, get("/api/v1/forge/preview?owner=o&repo=gone", &admin)).await;
    assert_eq!(resp.status(), 404);
    // Names only: they go into an API path with the forge token.
    for uri in [
        "/api/v1/forge/preview?owner=..%2F..&repo=r",
        "/api/v1/forge/preview?owner=o&repo=r%3Fx%3D1",
        "/api/v1/forge/preview?owner=o&repo=",
    ] {
        let resp = test::call_service(&app, get(uri, &admin)).await;
        assert_eq!(resp.status(), 400, "{uri}");
    }
}

#[actix_web::test]
async fn repositories_are_searched_from_two_characters() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let forge = Arc::new(common::FileForge::default());
    *forge.repos.lock().unwrap() = vec![RepoSummary {
        owner: "cli".into(),
        repo: "cli".into(),
        description: Some("GitHub on the command line".into()),
        stars: 40_000,
        private: false,
    }];
    let cache = common::test_cache(&repo, forge.clone());
    let app = common::app_full(repo, None, cache, forge).await;

    let resp = test::call_service(&app, get("/api/v1/forge/repositories?q=cli", &admin)).await;
    let found: Value = test::read_body_json(resp).await;
    assert_eq!(found[0]["owner"], "cli");
    assert_eq!(found[0]["stars"], 40_000);
    let resp = test::call_service(&app, get("/api/v1/forge/repositories?q=c", &admin)).await;
    let found: Value = test::read_body_json(resp).await;
    assert_eq!(found.as_array().unwrap().len(), 0);
}
