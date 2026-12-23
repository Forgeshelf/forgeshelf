//! Launcher icons of Android packages, through the API.

mod common;

use actix_web::test;
use chrono::Utc;
use shelf_core::model::{ForgeKind, PackageFormat, Role};
use shelf_core::package::{PackageSummary, ParsedMeta};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    ForgeRepository, PackageMetaRepository, ReleaseRepository, SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};

const SHA: &str = "abababababababababababababababababababababababababababababababab";

fn get(uri: &str, token: &str) -> actix_http::Request {
    test::TestRequest::get()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request()
}

#[actix_web::test]
async fn icons_need_an_indexed_apk_and_are_remembered_when_missing() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let viewer = common::token(&common::create_user(&repo, "viewer", Role::User).await);
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let source = repo
        .create_source(
            github.id,
            SourceInput {
                owner: "o".into(),
                repo: "app".into(),
                enabled: true,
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
                size: 1000,
                sha256: SHA.into(),
                sha256_claimed: false,
                download_url: "https://example.invalid/app.apk".into(),
                content_type: None,
                format: PackageFormat::Apk,
            }],
        }],
    )
    .await
    .unwrap();
    let app = common::app(repo.clone()).await;
    let uri = format!("/api/v1/assets/{SHA}/icon");

    assert_eq!(
        test::call_service(&app, get(&uri, &viewer)).await.status(),
        403
    );
    let resp = test::call_service(&app, get(&uri, &admin)).await;
    assert_eq!(resp.status(), 404);
    let body: serde_json::Value = test::read_body_json(resp).await;
    assert!(body.to_string().contains("not indexed yet"), "{body}");

    // Indexed, without an icon resource: no icon, and remembered.
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Apk, SHA, source.id)
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: "org.example.app".into(),
                version: "1".into(),
                arch: "all".into(),
            },
            data: r#"{"packageName":"org.example.app","iconResource":null}"#.into(),
        },
    )
    .await
    .unwrap();
    for _ in 0..2 {
        let resp = test::call_service(&app, get(&uri, &admin)).await;
        assert_eq!(resp.status(), 404);
        let body: serde_json::Value = test::read_body_json(resp).await;
        assert!(body.to_string().contains("no bitmap icon"), "{body}");
    }

    // Not an APK of this instance.
    let other = format!("/api/v1/assets/{}/icon", "c".repeat(64));
    assert_eq!(
        test::call_service(&app, get(&other, &admin)).await.status(),
        404
    );
    assert_eq!(
        test::call_service(&app, get("/api/v1/assets/xyz/icon", &admin))
            .await
            .status(),
        404
    );
}
