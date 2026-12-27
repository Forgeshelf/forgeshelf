//! Launcher icons of Android packages, through the API.

mod common;

use actix_web::test;
use chrono::Utc;
use sea_orm::{ActiveModelTrait, ActiveValue::Set};
use shelf_core::access::{Object, Subject};
use shelf_core::model::{ForgeKind, GrantLevel, PackageFormat, Role};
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
    let maintainer = common::create_user(&repo, "maintainer", Role::User).await;
    shelf_persistence::entity::grant::ActiveModel {
        id: Set(uuid::Uuid::now_v7()),
        subject_kind: Set(Subject::User(maintainer.id).kind().as_str().into()),
        subject_id: Set(maintainer.id),
        object_kind: Set(Object::Source(source.id).kind().as_str().into()),
        object_id: Set(source.id),
        level: Set(GrantLevel::Maintain.as_str().into()),
        created_by: Set(None),
        origin: Set("local".into()),
        created_at: Set(Utc::now()),
    }
    .insert(repo.connection())
    .await
    .unwrap();
    let maintainer = common::token(&maintainer);
    let app = common::app(repo.clone()).await;
    let uri = format!("/api/v1/assets/{SHA}/icon");

    // Packages of sources the caller does not read do not exist for them.
    let resp = test::call_service(&app, get(&uri, &viewer)).await;
    assert_eq!(resp.status(), 404);
    let body: serde_json::Value = test::read_body_json(resp).await;
    assert!(
        body.to_string().contains("no such Android package"),
        "{body}"
    );
    for token in [&admin, &maintainer] {
        let resp = test::call_service(&app, get(&uri, token)).await;
        assert_eq!(resp.status(), 404);
        let body: serde_json::Value = test::read_body_json(resp).await;
        assert!(body.to_string().contains("not indexed yet"), "{body}");
    }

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

/// A GitHub source publishing APKs.
async fn apk_source(repo: &shelf_persistence::SeaOrmRepository) -> shelf_core::source::Source {
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    repo.create_source(
        github.id,
        SourceInput {
            owner: "o".into(),
            repo: "apps".into(),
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
    .unwrap()
}

#[actix_web::test]
async fn icons_are_read_once_and_only_when_the_index_lists_one() {
    use std::sync::Arc;
    use std::sync::atomic::Ordering::SeqCst;
    let repo = common::repo().await;
    let source = apk_source(&repo).await;
    let forge = Arc::new(common::FileForge::default());
    let icons = Arc::new(shelf_http::icons::IconCache::new(
        shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap(),
        forge.clone(),
        Arc::new(repo.clone()),
    ));
    let apk = |sha: &str, meta: &str| {
        let asset = shelf_core::release::Asset {
            id: uuid::Uuid::now_v7(),
            forge_asset_id: sha.into(),
            name: "app.apk".into(),
            size: 4096,
            sha256: sha.into(),
            download_url: format!("https://example.invalid/{sha}.apk"),
            content_type: None,
            sha256_claimed: false,
            format: PackageFormat::Apk,
        };
        let key = shelf_formats::parser_versions()
            .key(PackageFormat::Apk, sha, source.id)
            .unwrap();
        let meta = ParsedMeta {
            summary: PackageSummary {
                name: "org.example.app".into(),
                version: "1".into(),
                arch: "all".into(),
            },
            data: meta.into(),
        };
        (asset, key, meta)
    };

    // The index lists no icon: the APK is not read.
    let (asset, key, meta) = apk(&"1".repeat(64), r#"{"iconResource":2130771968}"#);
    repo.store_package_meta(&key, meta).await.unwrap();
    assert!(icons.icon(&source, &asset).await.unwrap().is_none());
    assert_eq!(forge.range_reads.load(SeqCst), 0);

    // A broken APK: read once, whatever the number of requests.
    let (asset, key, meta) = apk(
        &"2".repeat(64),
        r#"{"iconResource":2130771968,"iconSha256":"ab","iconSize":1}"#,
    );
    forge.serve(&asset.download_url, vec![7u8; 4096]);
    repo.store_package_meta(&key, meta).await.unwrap();
    let requests: Vec<_> = (0..5)
        .map(|_| {
            let (icons, asset, source) = (icons.clone(), asset.clone(), source.clone());
            tokio::spawn(async move { icons.icon(&source, &asset).await.unwrap().is_none() })
        })
        .collect();
    for r in requests {
        assert!(r.await.unwrap());
    }
    assert!(icons.icon(&source, &asset).await.unwrap().is_none());
    assert_eq!(forge.range_reads.load(SeqCst), 1);

    // A file shorter than it claims (here, empty) never gets longer.
    let (asset, key, meta) = apk(
        &"3".repeat(64),
        r#"{"iconResource":2130771968,"iconSha256":"ab","iconSize":1}"#,
    );
    repo.store_package_meta(&key, meta).await.unwrap();
    for _ in 0..2 {
        assert!(icons.icon(&source, &asset).await.unwrap().is_none());
    }
    assert_eq!(forge.range_reads.load(SeqCst), 2);
}

#[actix_web::test]
async fn an_apk_the_forge_refuses_is_asked_for_again_later_only() {
    use shelf_http::icons::IconError;
    use std::sync::Arc;
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::Duration;
    let repo = common::repo().await;
    let source = apk_source(&repo).await;
    let forge = Arc::new(common::FileForge::default());
    forge.range_refused.store(true, SeqCst);
    let icons = shelf_http::icons::IconCache::new(
        shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap(),
        forge.clone(),
        Arc::new(repo.clone()),
    )
    .with_retry_after(Duration::from_millis(300));
    let sha = "5".repeat(64);
    let asset = shelf_core::release::Asset {
        id: uuid::Uuid::now_v7(),
        forge_asset_id: sha.clone(),
        name: "app.apk".into(),
        size: 4096,
        sha256: sha.clone(),
        download_url: "https://example.invalid/refused.apk".into(),
        content_type: None,
        sha256_claimed: false,
        format: PackageFormat::Apk,
    };
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Apk, &sha, source.id)
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: "org.example.app".into(),
                version: "1".into(),
                arch: "all".into(),
            },
            data: r#"{"iconResource":2130771968,"iconSha256":"ab","iconSize":1}"#.into(),
        },
    )
    .await
    .unwrap();
    // Two requests at once: the second, queued behind the first, does not
    // read again once the first failed.
    *forge.range_delay.lock().unwrap() = Some(Duration::from_millis(100));
    let (first, second) = tokio::join!(icons.icon(&source, &asset), icons.icon(&source, &asset));
    *forge.range_delay.lock().unwrap() = None;
    assert!(matches!(
        first,
        Err(IconError::Format(shelf_formats::FormatError::Range(_)))
    ));
    assert!(matches!(second, Err(IconError::Busy(_))));
    assert!(matches!(
        icons.icon(&source, &asset).await,
        Err(IconError::Busy(_))
    ));
    assert_eq!(forge.range_reads.load(SeqCst), 1, "not on every request");
    tokio::time::sleep(Duration::from_millis(400)).await;
    forge.range_refused.store(false, SeqCst);
    forge.serve(&asset.download_url, vec![7u8; 4096]);
    assert!(icons.icon(&source, &asset).await.unwrap().is_none());
    assert_eq!(forge.range_reads.load(SeqCst), 2, "asked again later");
}

#[actix_web::test]
async fn a_slow_icon_read_gives_up_and_is_not_remembered() {
    use std::sync::Arc;
    use std::time::Duration;
    let repo = common::repo().await;
    let source = apk_source(&repo).await;
    let forge = Arc::new(common::FileForge::default());
    *forge.range_delay.lock().unwrap() = Some(Duration::from_secs(5));
    let icons = shelf_http::icons::IconCache::new(
        shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap(),
        forge.clone(),
        Arc::new(repo.clone()),
    )
    .with_timeouts(Duration::from_millis(100), Duration::from_millis(100))
    .with_retry_after(Duration::ZERO);
    let sha = "4".repeat(64);
    let asset = shelf_core::release::Asset {
        id: uuid::Uuid::now_v7(),
        forge_asset_id: sha.clone(),
        name: "app.apk".into(),
        size: 4096,
        sha256: sha.clone(),
        download_url: "https://example.invalid/slow.apk".into(),
        content_type: None,
        sha256_claimed: false,
        format: PackageFormat::Apk,
    };
    forge.serve(&asset.download_url, vec![7u8; 4096]);
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Apk, &sha, source.id)
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: "org.example.app".into(),
                version: "1".into(),
                arch: "all".into(),
            },
            data: r#"{"iconResource":2130771968,"iconSha256":"ab","iconSize":1}"#.into(),
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        icons.icon(&source, &asset).await,
        Err(shelf_http::icons::IconError::Busy(_))
    ));
    // Not remembered: the forge is asked again.
    *forge.range_delay.lock().unwrap() = None;
    assert!(icons.icon(&source, &asset).await.unwrap().is_none());
}

#[actix_web::test]
async fn a_busy_icon_answers_service_unavailable_with_retry_after() {
    use std::sync::Arc;
    use std::sync::atomic::Ordering::SeqCst;
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let source = apk_source(&repo).await;
    let sha = "6".repeat(64);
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
                size: 4096,
                sha256: sha.clone(),
                sha256_claimed: false,
                download_url: "https://example.invalid/busy.apk".into(),
                content_type: None,
                format: PackageFormat::Apk,
            }],
        }],
    )
    .await
    .unwrap();
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Apk, &sha, source.id)
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: "org.example.app".into(),
                version: "1".into(),
                arch: "all".into(),
            },
            data: r#"{"iconResource":2130771968,"iconSha256":"ab","iconSize":1}"#.into(),
        },
    )
    .await
    .unwrap();
    let forge = Arc::new(common::FileForge::default());
    forge.range_refused.store(true, SeqCst);
    let cache = common::test_cache(&repo, forge.clone());
    let app = common::app_full(repo.clone(), None, cache, forge.clone()).await;
    let uri = format!("/api/v1/assets/{sha}/icon");
    // Refused by the forge, then not asked again for a while.
    assert_eq!(
        test::call_service(&app, get(&uri, &admin)).await.status(),
        502
    );
    let resp = test::call_service(&app, get(&uri, &admin)).await;
    assert_eq!(resp.status(), 503);
    // The time left before the forge is asked again, not a fixed 30 s.
    let secs: u64 = resp
        .headers()
        .get("retry-after")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((250..=300).contains(&secs), "{secs}");
}

/// Icons keep the usual source order: a source listed later is never
/// preferred for having verified the APK in the cache.
#[actix_web::test]
async fn icons_ignore_which_source_verified_the_apk() {
    use shelf_core::cache::CacheOrigin;
    use shelf_core::model::{ShelfFormat, Visibility};
    use shelf_core::repository::{CacheRepository, ShelfRepository};
    use shelf_core::shelf::ShelfInput;
    use std::sync::Arc;
    use std::sync::atomic::Ordering::SeqCst;
    let repo = common::repo().await;
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let mut ids = Vec::new();
    for name in ["first", "verified"] {
        let source = repo
            .create_source(
                github.id,
                SourceInput {
                    owner: "o".into(),
                    repo: name.into(),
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
        repo.sync_releases(
            source.id,
            vec![ReleaseData {
                forge_release_id: "1".into(),
                tag: "v1".into(),
                name: None,
                prerelease: false,
                published_at: Utc::now(),
                assets: vec![AssetData {
                    forge_asset_id: name.into(),
                    name: "app.apk".into(),
                    size: 4096,
                    sha256: SHA.into(),
                    sha256_claimed: false,
                    download_url: format!("https://example.invalid/{name}.apk"),
                    content_type: None,
                    format: PackageFormat::Apk,
                }],
            }],
        )
        .await
        .unwrap();
        ids.push(source.id);
    }
    // Only the first one is indexed with an icon, which its file breaks.
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Apk, SHA, ids[0])
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: "org.example.app".into(),
                version: "1".into(),
                arch: "all".into(),
            },
            data: r#"{"iconResource":2130771968,"iconSha256":"ab","iconSize":1}"#.into(),
        },
    )
    .await
    .unwrap();
    repo.commit_cache_entry(
        SHA,
        4096,
        "packages/ab/x",
        &CacheOrigin {
            forge_id: github.id,
            owner: "o".into(),
            repo: "verified".into(),
        },
        Utc::now(),
    )
    .await
    .unwrap();
    repo.create_shelf(
        ShelfFormat::Fdroid,
        "both",
        ShelfInput {
            name: "both".into(),
            visibility: Visibility::Public,
            auto_include: false,
            source_ids: ids,
        },
    )
    .await
    .unwrap();
    let forge = Arc::new(common::FileForge::default());
    forge.serve("https://example.invalid/first.apk", vec![7u8; 4096]);
    let cache = common::test_cache(&repo, forge.clone());
    let app = common::app_full(repo.clone(), None, cache, forge.clone()).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("/s/both/fdroid/repo/icons/{SHA}.png"))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 404);
    assert_eq!(forge.range_reads.load(SeqCst), 1, "the first source's file");
}
