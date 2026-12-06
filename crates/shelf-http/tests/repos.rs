//! Package repository routes: `/apt`, `/rpm/{channel}`, `/s/{shelf}/…`.

mod common;

use std::sync::Arc;

use actix_web::test;
use chrono::Utc;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait, IntoActiveModel};
use shelf_core::model::{Channel, ForgeKind, PackageFormat, ShelfFormat, Visibility};
use shelf_core::package::{PackageSummary, ParsedMeta};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    ForgeRepository, PackageMetaRepository, ReleaseRepository, ShelfRepository, SnapshotRepository,
    SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};
use shelf_persistence::SeaOrmRepository;

const DEB_SHA: char = 'a';
const RPM_SHA: char = 'b';

async fn repo_with_packages() -> SeaOrmRepository {
    let repo = common::repo().await;
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let source = repo
        .create_source(
            github.id,
            SourceInput {
                owner: "cli".into(),
                repo: "cli".into(),
                enabled: true,
                rules: SelectionRules {
                    formats: vec![PackageFormat::Deb, PackageFormat::Rpm],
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
    let asset = |name: &str, sha: char, format| AssetData {
        forge_asset_id: name.into(),
        name: name.into(),
        size: 1000,
        sha256: sha.to_string().repeat(64),
        download_url: format!("https://github.com/cli/cli/releases/download/v1/{name}"),
        content_type: None,
        format,
    };
    repo.sync_releases(
        source.id,
        vec![ReleaseData {
            forge_release_id: "1".into(),
            tag: "v1".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![
                asset("gh_1_amd64.deb", DEB_SHA, PackageFormat::Deb),
                asset("gh-1.x86_64.rpm", RPM_SHA, PackageFormat::Rpm),
            ],
        }],
    )
    .await
    .unwrap();
    let versions = shelf_formats::parser_versions();
    let summary = PackageSummary {
        name: "gh".into(),
        version: "1".into(),
        arch: "amd64".into(),
    };
    repo.store_package_meta(
        &versions
            .key(PackageFormat::Deb, &DEB_SHA.to_string().repeat(64))
            .unwrap(),
        ParsedMeta {
            summary: summary.clone(),
            data: r#"{"fields":[["Package","gh"],["Version","1"],["Architecture","amd64"]]}"#
                .into(),
        },
    )
    .await
    .unwrap();
    let rpm_header = serde_json::json!({
        "name": "gh", "epoch": null, "version": "1", "release": "1", "arch": "x86_64",
        "summary": "GitHub CLI", "description": "", "url": null, "license": null, "group": null,
        "vendor": null, "packager": null, "build_host": null, "build_time": null,
        "source_rpm": null, "installed_size": null, "archive_size": null,
        "header_start": 880, "header_end": 2000, "provides": [], "requires": [],
        "conflicts": [], "obsoletes": [], "recommends": [], "suggests": [],
        "supplements": [], "enhances": [], "files": [], "changelog": []
    });
    repo.store_package_meta(
        &versions
            .key(PackageFormat::Rpm, &RPM_SHA.to_string().repeat(64))
            .unwrap(),
        ParsedMeta {
            summary: PackageSummary {
                arch: "x86_64".into(),
                ..summary
            },
            data: rpm_header.to_string(),
        },
    )
    .await
    .unwrap();
    repo
}

async fn publish(repo: &SeaOrmRepository) {
    shelf_sync::Publisher::new(Arc::new(repo.clone()), common::test_key().signer)
        .publish_all(Utc::now())
        .await
        .unwrap();
}

fn get(uri: &str) -> actix_http::Request {
    test::TestRequest::get().uri(uri).to_request()
}

async fn body(resp: actix_web::dev::ServiceResponse) -> String {
    String::from_utf8(test::read_body(resp).await.to_vec()).unwrap()
}

fn header<'a>(resp: &'a actix_web::dev::ServiceResponse, name: &str) -> &'a str {
    resp.headers().get(name).unwrap().to_str().unwrap()
}

#[actix_web::test]
async fn unpublished_channels_ask_clients_to_retry() {
    let app = common::app(common::repo().await).await;
    let resp = test::call_service(&app, get("/apt/dists/stable/InRelease")).await;
    assert_eq!(resp.status(), 503);
    assert_eq!(header(&resp, "retry-after"), "60");
    let resp = test::call_service(&app, get("/rpm/stable/repodata/repomd.xml")).await;
    assert_eq!(resp.status(), 503);
}

#[actix_web::test]
async fn apt_metadata_is_served_from_the_current_snapshot() {
    let repo = repo_with_packages().await;
    publish(&repo).await;
    let app = common::app(repo.clone()).await;

    let resp = test::call_service(&app, get("/apt/dists/stable/InRelease")).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(header(&resp, "cache-control"), "public, max-age=60");
    let etag = header(&resp, "etag").to_owned();
    assert!(
        body(resp)
            .await
            .starts_with("-----BEGIN PGP SIGNED MESSAGE-----")
    );

    // Conditional requests and HEAD.
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/apt/dists/stable/InRelease")
            .insert_header(("if-none-match", etag.as_str()))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 304);
    // apt asks by date.
    let resp = test::call_service(&app, get("/apt/dists/stable/InRelease")).await;
    let modified = header(&resp, "last-modified").to_owned();
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/apt/dists/stable/InRelease")
            .insert_header(("if-modified-since", modified.as_str()))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 304);
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/apt/dists/stable/InRelease")
            .insert_header(("if-modified-since", "Thu, 01 Jan 2015 00:00:00 GMT"))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let resp = test::call_service(
        &app,
        test::TestRequest::default()
            .method(actix_web::http::Method::HEAD)
            .uri("/apt/dists/stable/Release")
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);

    let resp = test::call_service(&app, get("/apt/dists/stable/Release.gpg")).await;
    assert_eq!(header(&resp, "content-type"), "application/pgp-signature");
    let release = body(test::call_service(&app, get("/apt/dists/stable/Release")).await).await;
    let line = release
        .lines()
        .find(|l| l.ends_with("main/binary-amd64/Packages"))
        .unwrap();
    let hash = line.split_whitespace().next().unwrap();
    let by_hash = format!("/apt/dists/stable/main/binary-amd64/by-hash/SHA256/{hash}");
    let resp = test::call_service(&app, get(&by_hash)).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        header(&resp, "cache-control"),
        "public, max-age=31536000, immutable"
    );
    assert!(body(resp).await.contains("Package: gh\n"));

    // The same shelf under its own path.
    let resp = test::call_service(&app, get("/s/default/apt/dists/stable/InRelease")).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(header(&resp, "etag"), etag);

    for missing in [
        "/apt/dists/stable/Nope",
        "/apt/dists/weird/InRelease",
        "/apt/whatever",
        "/s/other/apt/dists/stable/InRelease",
        "/s/default/fdroid/index-v2.json",
    ] {
        assert_eq!(
            test::call_service(&app, get(missing)).await.status(),
            404,
            "{missing}"
        );
    }
}

#[actix_web::test]
async fn old_content_addressed_files_survive_a_republication() {
    let repo = repo_with_packages().await;
    publish(&repo).await;
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let first = repo
        .current_snapshot(apt.id, Channel::Stable)
        .await
        .unwrap()
        .unwrap();
    let old_by_hash = first
        .files
        .keys()
        .find(|p| p.contains("/by-hash/"))
        .unwrap()
        .clone();
    // A new key changes every signature: a new snapshot without that file.
    shelf_sync::Publisher::new(
        Arc::new(repo.clone()),
        shelf_signing::Signer::generate("other <o@example.test>").unwrap(),
    )
    .publish_all(Utc::now())
    .await
    .unwrap();
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(&app, get(&format!("/apt/{old_by_hash}"))).await;
    assert_eq!(resp.status(), 200);

    // Content-addressed paths only reach files of this shelf channel: the
    // RPM metadata blob is not served through the APT shelf, nor through
    // another channel.
    let rpm = repo
        .find_shelf(ShelfFormat::Rpm, "default")
        .await
        .unwrap()
        .unwrap();
    let rpm_snapshot = repo
        .current_snapshot(rpm.id, Channel::Stable)
        .await
        .unwrap()
        .unwrap();
    let primary = rpm_snapshot
        .files
        .iter()
        .find(|(p, _)| p.ends_with("-primary.xml.gz"))
        .unwrap()
        .1;
    let leak = format!("/apt/dists/stable/main/binary-amd64/by-hash/SHA256/{primary}");
    assert_eq!(test::call_service(&app, get(&leak)).await.status(), 404);
    let hash = old_by_hash.rsplit('/').next().unwrap();
    let other_channel = format!("/apt/dists/prerelease/main/binary-amd64/by-hash/SHA256/{hash}");
    let resp = test::call_service(&app, get(&other_channel)).await;
    // Same bytes may legitimately exist in prerelease (empty index): only
    // the channel's own manifests decide.
    let prerelease = repo
        .current_snapshot(apt.id, Channel::Prerelease)
        .await
        .unwrap()
        .unwrap();
    let expected = if prerelease.files.values().any(|v| v == hash) {
        200
    } else {
        404
    };
    assert_eq!(resp.status(), expected);
}

#[actix_web::test]
async fn rpm_metadata_and_packages() {
    let repo = repo_with_packages().await;
    publish(&repo).await;
    let app = common::app(repo.clone()).await;

    let resp = test::call_service(&app, get("/rpm/stable/repodata/repomd.xml")).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(header(&resp, "content-type"), "application/xml");
    let repomd = body(resp).await;
    let href = repomd
        .split("<location href=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let resp = test::call_service(&app, get(&format!("/rpm/stable/{href}"))).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(header(&resp, "content-type"), "application/gzip");
    let resp = test::call_service(&app, get("/rpm/stable/repodata/repomd.xml.asc")).await;
    assert_eq!(resp.status(), 200);

    // Packages redirect to the forge, by content.
    let sha = RPM_SHA.to_string().repeat(64);
    let resp = test::call_service(
        &app,
        get(&format!("/rpm/stable/pool/bb/{sha}/gh-1.x86_64.rpm")),
    )
    .await;
    assert_eq!(resp.status(), 302);
    assert_eq!(
        header(&resp, "location"),
        "https://github.com/cli/cli/releases/download/v1/gh-1.x86_64.rpm"
    );
    let deb = DEB_SHA.to_string().repeat(64);
    let resp = test::call_service(&app, get(&format!("/apt/pool/aa/{deb}/gh_1_amd64.deb"))).await;
    assert_eq!(resp.status(), 302);
    // A deb is not an rpm; a wrong prefix or hash is not found.
    for bad in [
        format!("/rpm/stable/pool/aa/{deb}/gh_1_amd64.deb"),
        format!("/apt/pool/bb/{deb}/x.deb"),
        "/apt/pool/aa/aaaa/x.deb".to_owned(),
        format!("/apt/pool//{deb}/gh_1_amd64.deb"),
    ] {
        assert_eq!(
            test::call_service(&app, get(&bad)).await.status(),
            404,
            "{bad}"
        );
    }
}

#[actix_web::test]
async fn private_shelves_ask_for_credentials() {
    let repo = repo_with_packages().await;
    publish(&repo).await;
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let mut row = shelf_persistence::entity::shelf::Entity::find_by_id(apt.id)
        .one(repo.connection())
        .await
        .unwrap()
        .unwrap()
        .into_active_model();
    row.visibility = Set(Visibility::Private.as_str().into());
    row.update(repo.connection()).await.unwrap();

    let app = common::app(repo.clone()).await;
    let resp = test::call_service(&app, get("/apt/dists/stable/InRelease")).await;
    assert_eq!(resp.status(), 401);
    assert_eq!(
        header(&resp, "www-authenticate"),
        r#"Basic realm="Forgeshelf", charset="UTF-8""#
    );
    // The public key stays public: clients fetch it before any credential.
    let resp = test::call_service(&app, get("/apt/public.key")).await;
    assert_eq!(resp.status(), 200);
    // The rpm shelf stays public.
    let resp = test::call_service(&app, get("/rpm/stable/repodata/repomd.xml")).await;
    assert_eq!(resp.status(), 200);
}
