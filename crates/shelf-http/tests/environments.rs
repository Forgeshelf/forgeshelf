//! Environments: promotion, rollback and the repository paths.

mod common;

use std::sync::Arc;

use actix_web::http::Method;
use actix_web::test;
use chrono::Utc;
use serde_json::{Value, json};
use shelf_core::model::{ForgeKind, PackageFormat, Role, ShelfFormat};
use shelf_core::package::{PackageSummary, ParsedMeta};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    ForgeRepository, PackageMetaRepository, ReleaseRepository, ShelfRepository, SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};
use shelf_persistence::SeaOrmRepository;

fn req(method: Method, uri: &str, token: &str, body: Option<Value>) -> actix_http::Request {
    let mut r = test::TestRequest::default()
        .method(method)
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")));
    if let Some(body) = body {
        r = r.set_json(body);
    }
    r.to_request()
}

async fn publish(repo: &SeaOrmRepository) {
    let key = common::test_key();
    shelf_sync::Publisher::new(Arc::new(repo.clone()), key.signer)
        .with_jar_signer(key.jar)
        .publish_all(Utc::now())
        .await
        .unwrap();
}

/// A source with one indexed .deb: the next publication lists it.
async fn add_package(repo: &SeaOrmRepository) {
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
                    include_prereleases: false,
                },
                poll_interval_secs: 3600,
            },
        )
        .await
        .unwrap();
    let sha = "a".repeat(64);
    repo.sync_releases(
        source.id,
        vec![ReleaseData {
            forge_release_id: "1".into(),
            tag: "v2".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![AssetData {
                forge_asset_id: "a".into(),
                name: "gh_2_amd64.deb".into(),
                size: 100,
                sha256: sha.clone(),
                sha256_claimed: false,
                download_url: String::new(),
                content_type: None,
                format: PackageFormat::Deb,
            }],
        }],
    )
    .await
    .unwrap();
    let control = shelf_formats::deb::DebControl::parse(
        "Package: gh\nVersion: 2\nArchitecture: amd64\nDescription: d\n",
    )
    .unwrap();
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Deb, &sha, source.id)
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: "gh".into(),
                version: "2".into(),
                arch: "amd64".into(),
            },
            data: serde_json::to_string(&control).unwrap(),
        },
    )
    .await
    .unwrap();
}

async fn text(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    uri: &str,
) -> (u16, String) {
    let resp = test::call_service(app, test::TestRequest::get().uri(uri).to_request()).await;
    let status = resp.status().as_u16();
    (
        status,
        String::from_utf8_lossy(&test::read_body(resp).await).into_owned(),
    )
}

fn date(release: &str) -> String {
    release
        .lines()
        .find(|l| l.starts_with("Date: "))
        .unwrap()
        .to_owned()
}

#[actix_web::test]
async fn environments_are_promoted_rolled_back_and_served() {
    let repo = common::repo().await;
    publish(&repo).await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let viewer = common::token(&common::create_user(&repo, "viewer", Role::User).await);
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let app = common::app(repo.clone()).await;
    let envs = format!("/api/v1/shelves/{}/environments", apt.id);

    let prod_body = json!({"name": "prod", "channel": "stable"});
    let resp = test::call_service(
        &app,
        req(Method::POST, &envs, &viewer, Some(prod_body.clone())),
    )
    .await;
    assert_eq!(resp.status(), 403);
    let resp = test::call_service(
        &app,
        req(Method::POST, &envs, &admin, Some(prod_body.clone())),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let prod: Value = test::read_body_json(resp).await;
    assert_eq!(
        prod["versions"].as_array().unwrap().len(),
        1,
        "promoted at once"
    );
    assert_eq!(prod["versions"][0]["source"], "snapshot");
    assert_eq!(prod["versions"][0]["packages"], 0);
    let id = prod["id"].as_str().unwrap().to_owned();
    for (body, status) in [
        (prod_body, 409),
        (json!({"name": "stable", "channel": "stable"}), 400),
        (json!({"name": "Prod", "channel": "stable"}), 400),
        (json!({"name": "beta", "channel": "nightly"}), 400),
    ] {
        let resp =
            test::call_service(&app, req(Method::POST, &envs, &admin, Some(body.clone()))).await;
        assert_eq!(resp.status(), status, "{body}");
    }

    // Served under its own suite, signed again.
    let (status, first) = text(&app, "/apt/dists/prod/Release").await;
    assert_eq!(status, 200);
    assert!(first.contains("Suite: prod\nCodename: prod\n"));
    let (status, in_release) = text(&app, "/apt/dists/prod/InRelease").await;
    assert_eq!(status, 200);
    assert!(in_release.contains("BEGIN PGP SIGNED MESSAGE") && in_release.contains("Suite: prod"));

    // The channel moves on; prod stays until promoted.
    add_package(&repo).await;
    publish(&repo).await;
    let (_, packages) = text(&app, "/apt/dists/prod/main/binary-amd64/Packages").await;
    assert!(!packages.contains("Package: gh"), "prod is pinned");
    let (_, stable) = text(&app, "/apt/dists/stable/main/binary-amd64/Packages").await;
    assert!(stable.contains("Package: gh"));
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let promote = format!("/api/v1/environments/{id}/promote");
    let resp = test::call_service(&app, req(Method::POST, &promote, &admin, None)).await;
    let promoted: Value = test::read_body_json(resp).await;
    assert_eq!(promoted["versions"][0]["packages"], 1);
    assert_eq!(promoted["canRollBack"], true);
    let (_, packages) = text(&app, "/apt/dists/prod/main/binary-amd64/Packages").await;
    assert!(packages.contains("Package: gh"));
    let (_, second) = text(&app, "/apt/dists/prod/Release").await;

    // Rollback: the earlier content, with a newer date than both.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let rollback = format!("/api/v1/environments/{id}/rollback");
    let resp = test::call_service(&app, req(Method::POST, &rollback, &admin, None)).await;
    let rolled: Value = test::read_body_json(resp).await;
    assert_eq!(rolled["versions"][0]["source"], "rollback");
    assert_eq!(rolled["versions"][0]["packages"], 0);
    // Back at the first promotion: a second rollback has nowhere to go,
    // rather than bringing back the version just rolled back.
    assert_eq!(rolled["canRollBack"], false);
    let resp = test::call_service(&app, req(Method::POST, &rollback, &admin, None)).await;
    assert_eq!(resp.status(), 409);
    let (_, packages) = text(&app, "/apt/dists/prod/main/binary-amd64/Packages").await;
    assert!(!packages.contains("Package: gh"));
    let (_, third) = text(&app, "/apt/dists/prod/Release").await;
    assert_ne!(date(&third), date(&first));
    assert_ne!(date(&third), date(&second));

    let resp = test::call_service(&app, req(Method::GET, &envs, &viewer, None)).await;
    assert_eq!(resp.status(), 403, "no read on the shelf");
    let list: Value =
        test::read_body_json(test::call_service(&app, req(Method::GET, &envs, &admin, None)).await)
            .await;
    assert_eq!(list[0]["versions"].as_array().unwrap().len(), 3);

    let resp = test::call_service(
        &app,
        req(
            Method::DELETE,
            &format!("/api/v1/environments/{id}"),
            &admin,
            None,
        ),
    )
    .await;
    assert_eq!(resp.status(), 204);
    assert_eq!(text(&app, "/apt/dists/prod/Release").await.0, 404);
}

#[actix_web::test]
async fn rpm_and_fdroid_environments_have_their_paths() {
    let repo = common::repo().await;
    publish(&repo).await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    for format in [ShelfFormat::Rpm, ShelfFormat::Fdroid] {
        let shelf = repo.find_shelf(format, "default").await.unwrap().unwrap();
        let uri = format!("/api/v1/shelves/{}/environments", shelf.id);
        let resp = test::call_service(
            &app,
            req(
                Method::POST,
                &uri,
                &admin,
                Some(json!({"name": "prod", "channel": "stable"})),
            ),
        )
        .await;
        assert_eq!(resp.status(), 201);
        let env: Value = test::read_body_json(resp).await;
        // A single version: nothing to roll back to.
        let rollback = format!(
            "/api/v1/environments/{}/rollback",
            env["id"].as_str().unwrap()
        );
        assert_eq!(
            test::call_service(&app, req(Method::POST, &rollback, &admin, None))
                .await
                .status(),
            409
        );
    }
    let (status, repomd) = text(&app, "/rpm/prod/repodata/repomd.xml").await;
    assert_eq!(status, 200);
    assert!(repomd.contains("<revision>"));
    assert_eq!(text(&app, "/rpm/prod/repodata/repomd.xml.asc").await.0, 200);
    assert_eq!(text(&app, "/fdroid/prod/repo/entry.jar").await.0, 200);
    let (_, index) = text(&app, "/fdroid/prod/repo/index-v2.json").await;
    let index: Value = serde_json::from_str(&index).unwrap();
    assert_eq!(index["repo"]["address"], "/fdroid/prod/repo");
    assert_eq!(text(&app, "/fdroid/staging/repo/entry.jar").await.0, 404);
}

#[actix_web::test]
async fn metadata_signed_again_is_served_as_modified() {
    use actix_web::http::header;
    use shelf_core::model::Channel;
    use shelf_core::repository::EnvironmentRepository;
    let repo = common::repo().await;
    let key = common::test_key();
    let publisher = shelf_sync::Publisher::new(Arc::new(repo.clone()), key.signer)
        .with_jar_signer(key.jar)
        .with_apt_valid_days(Some(8));
    let now = Utc::now();
    publisher.publish_all(now).await.unwrap();
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let env = repo
        .create_environment(apt.id, "prod", Channel::Stable)
        .await
        .unwrap();
    publisher.promote(&apt, &env, None, now).await.unwrap();
    let app = common::app(repo.clone()).await;
    let get = |path: &str, since: Option<&str>| {
        let mut r = test::TestRequest::get().uri(path);
        if let Some(since) = since {
            r = r.insert_header((header::IF_MODIFIED_SINCE, since.to_owned()));
        }
        r.to_request()
    };

    let paths = ["/apt/dists/prod/InRelease", "/apt/dists/stable/InRelease"];
    let mut modified = Vec::new();
    for path in paths {
        let resp = test::call_service(&app, get(path, None)).await;
        assert_eq!(resp.status(), 200, "{path}");
        let last = resp
            .headers()
            .get(header::LAST_MODIFIED)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let resp = test::call_service(&app, get(path, Some(&last))).await;
        assert_eq!(resp.status(), 304, "{path}: unchanged");
        modified.push(last);
    }

    // Halfway through the validity, both are signed again in place.
    let later = now + chrono::Duration::days(5);
    publisher.publish_all(later).await.unwrap();
    publisher.refresh_environments(later).await.unwrap();
    let until = format!(
        "Valid-Until: {}",
        shelf_formats::apt::release_date(later + chrono::Duration::days(8))
    );
    for (path, last) in paths.into_iter().zip(&modified) {
        let resp = test::call_service(&app, get(path, Some(last))).await;
        assert_eq!(resp.status(), 200, "{path}: signed again since");
        let body = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
        assert!(body.contains(&until), "{path}: {body}");
    }
}
