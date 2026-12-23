//! `GET /api/v1/shelves`.

mod common;

use actix_web::test;
use chrono::Utc;
use serde_json::Value;
use shelf_core::model::{ForgeKind, PackageFormat, Role};
use shelf_core::package::{PackageSummary, ParsedMeta};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    ForgeRepository, PackageMetaRepository, ReleaseRepository, SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};

fn get(uri: &str, token: Option<&str>) -> actix_http::Request {
    let mut r = test::TestRequest::get().uri(uri);
    if let Some(token) = token {
        r = r.insert_header(("Authorization", format!("Bearer {token}")));
    }
    r.to_request()
}

#[actix_web::test]
async fn shelves_list_their_sources_and_channel_contents() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);

    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let source = repo
        .create_source(
            github.id,
            SourceInput {
                owner: "cli".into(),
                repo: "cli".into(),
                enabled: true,
                private: false,
                rules: SelectionRules {
                    formats: vec![PackageFormat::Deb],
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
    let asset = |id: &str, sha: char| AssetData {
        forge_asset_id: id.into(),
        name: format!("gh_{id}_amd64.deb"),
        size: 10,
        sha256: sha.to_string().repeat(64),
        sha256_claimed: false,
        download_url: String::new(),
        content_type: None,
        format: PackageFormat::Deb,
    };
    repo.sync_releases(
        source.id,
        vec![
            ReleaseData {
                forge_release_id: "2".into(),
                tag: "v2-rc1".into(),
                name: None,
                prerelease: true,
                published_at: Utc::now(),
                assets: vec![asset("2", 'b')],
            },
            ReleaseData {
                forge_release_id: "1".into(),
                tag: "v1".into(),
                name: None,
                prerelease: false,
                published_at: Utc::now() - chrono::Duration::days(3),
                assets: vec![asset("1", 'a')],
            },
        ],
    )
    .await
    .unwrap();
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Deb, &"a".repeat(64), source.id)
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: "gh".into(),
                version: "1".into(),
                arch: "amd64".into(),
            },
            data: r#"{"fields":[["Package","gh"],["Version","1"],["Architecture","amd64"]]}"#
                .into(),
        },
    )
    .await
    .unwrap();

    let app = common::app(repo.clone()).await;
    assert_eq!(
        test::call_service(&app, get("/api/v1/shelves", None))
            .await
            .status(),
        401
    );
    let resp = test::call_service(&app, get("/api/v1/shelves", Some(&token))).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    let shelves = body.as_array().unwrap();
    assert_eq!(shelves.len(), 6, "a default shelf per format");

    let apt = shelves.iter().find(|s| s["format"] == "apt").unwrap();
    assert_eq!(apt["format"], "apt");
    assert_eq!(apt["packageFormat"], "deb");
    assert_eq!(apt["slug"], "default");
    assert_eq!(apt["visibility"], "public");
    assert_eq!(apt["sources"][0]["repo"], "cli");
    assert!(
        apt["sources"][0]["forgeId"].is_string(),
        "the UI shows its forge"
    );
    assert_eq!(
        apt["channels"]["stable"],
        serde_json::json!({"packages": 1, "pending": 0, "invalid": 0, "published": null})
    );
    assert_eq!(
        apt["channels"]["prerelease"],
        serde_json::json!({"packages": 1, "pending": 1, "invalid": 0, "published": null})
    );
    // Once published, the channel reports what clients get.
    let publisher =
        shelf_sync::Publisher::new(std::sync::Arc::new(repo.clone()), common::test_key().signer);
    publisher.publish_all(Utc::now()).await.unwrap();
    let resp = test::call_service(&app, get("/api/v1/shelves", Some(&token))).await;
    let body: Value = test::read_body_json(resp).await;
    let shelves = body.as_array().unwrap();
    let apt = shelves
        .iter()
        .find(|s| s["format"] == "apt" && s["slug"] == "default")
        .unwrap();
    assert_eq!(apt["channels"]["stable"]["published"]["packages"], 1);
    assert!(apt["channels"]["stable"]["published"]["publishedAt"].is_string());
    // Waiting for a header: the prerelease channel is not published yet.
    assert!(apt["channels"]["prerelease"]["published"].is_null());

    // The rpm shelf has no source: cli only ticked deb.
    let rpm = shelves
        .iter()
        .find(|s| s["format"] == "rpm" && s["slug"] == "default")
        .unwrap();
    assert!(rpm["sources"].as_array().unwrap().is_empty());
    // cli also got a shelf of its own for deb packages.
    assert!(shelves.iter().any(|s| s["slug"]
        == shelf_core::shelf::source_shelf_slug(github.id, "cli", "cli").as_str()
        && s["format"] == "apt"));
}
