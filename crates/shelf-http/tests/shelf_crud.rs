//! Shelves created, edited and deleted through the API.

mod common;

use actix_web::http::Method;
use actix_web::test;
use chrono::Utc;
use serde_json::{Value, json};
use shelf_core::model::{ForgeKind, PackageFormat, Role};
use shelf_core::package::{PackageSummary, ParsedMeta};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    ForgeRepository, PackageMetaRepository, ReleaseRepository, SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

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

/// A source with one indexed .deb named `package`.
async fn source(repo: &SeaOrmRepository, name: &str, sha: char) -> Uuid {
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let source = repo
        .create_source(
            github.id,
            SourceInput {
                owner: "o".into(),
                repo: name.into(),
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
    let sha = sha.to_string().repeat(64);
    repo.sync_releases(
        source.id,
        vec![ReleaseData {
            forge_release_id: name.into(),
            tag: "v1".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![AssetData {
                forge_asset_id: name.into(),
                name: format!("{name}_1_amd64.deb"),
                size: 10,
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
    let control = shelf_formats::deb::DebControl::parse(&format!(
        "Package: {name}\nVersion: 1\nArchitecture: amd64\nDescription: d\n"
    ))
    .unwrap();
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Deb, &sha, source.id)
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: name.into(),
                version: "1".into(),
                arch: "amd64".into(),
            },
            data: serde_json::to_string(&control).unwrap(),
        },
    )
    .await
    .unwrap();
    source.id
}

async fn get(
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

#[actix_web::test]
async fn a_shelf_of_chosen_sources_is_created_served_edited_and_deleted() {
    let repo = common::repo().await;
    let gh = source(&repo, "gh", 'a').await;
    let bat = source(&repo, "bat", 'b').await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let viewer = common::token(&common::create_user(&repo, "viewer", Role::User).await);
    let app = common::app(repo.clone()).await;

    let body = json!({"format": "apt", "slug": "team", "name": "Team", "visibility": "public", "autoInclude": false, "sourceIds": [gh]});
    assert_eq!(
        test::call_service(
            &app,
            req(Method::POST, "/api/v1/shelves", &viewer, Some(body.clone()))
        )
        .await
        .status(),
        403
    );
    let resp = test::call_service(
        &app,
        req(Method::POST, "/api/v1/shelves", &admin, Some(body.clone())),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let team: Value = test::read_body_json(resp).await;
    assert_eq!(team["sources"].as_array().unwrap().len(), 1);
    assert!(
        team["channels"]["stable"]["published"].is_object(),
        "published at once"
    );
    let id = team["id"].as_str().unwrap().to_owned();

    let (status, packages) = get(&app, "/s/team/apt/dists/stable/main/binary-amd64/Packages").await;
    assert_eq!(status, 200);
    assert!(packages.contains("Package: gh") && !packages.contains("Package: bat"));

    for (bad, status) in [
        (body.clone(), 409),
        (
            json!({"format": "apt", "slug": "Team!", "name": "x", "visibility": "public", "autoInclude": true}),
            400,
        ),
        (
            json!({"format": "apt", "slug": "gh-cli-cli", "name": "x", "visibility": "public", "autoInclude": true}),
            400,
        ),
        (
            json!({"format": "deb", "slug": "x", "name": "x", "visibility": "public", "autoInclude": true}),
            400,
        ),
        (
            json!({"format": "apt", "slug": "x", "name": "x", "visibility": "public", "autoInclude": false}),
            400,
        ),
        (
            json!({"format": "apt", "slug": "x", "name": "x", "visibility": "public", "autoInclude": false, "sourceIds": [Uuid::now_v7()]}),
            400,
        ),
    ] {
        let resp = test::call_service(
            &app,
            req(Method::POST, "/api/v1/shelves", &admin, Some(bad.clone())),
        )
        .await;
        assert_eq!(resp.status(), status, "{bad}");
    }

    // Edit: both sources, private.
    let uri = format!("/api/v1/shelves/{id}");
    let edit = json!({"name": "Team tools", "visibility": "private", "autoInclude": false, "sourceIds": [gh, bat]});
    let resp = test::call_service(&app, req(Method::PUT, &uri, &admin, Some(edit))).await;
    assert_eq!(resp.status(), 200);
    let edited: Value = test::read_body_json(resp).await;
    assert_eq!(edited["visibility"], "private");
    assert_eq!(edited["sources"].as_array().unwrap().len(), 2);
    assert_eq!(
        get(&app, "/s/team/apt/dists/stable/InRelease").await.0,
        401,
        "private now"
    );
    let rename = json!({"slug": "other", "name": "x", "visibility": "public", "autoInclude": true});
    assert_eq!(
        test::call_service(&app, req(Method::PUT, &uri, &admin, Some(rename)))
            .await
            .status(),
        400
    );

    // The default shelves stay; others go, with their address.
    let list: Value = test::read_body_json(
        test::call_service(&app, req(Method::GET, "/api/v1/shelves", &admin, None)).await,
    )
    .await;
    let default_apt = list
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slug"] == "default" && s["format"] == "apt")
        .unwrap();
    let resp = test::call_service(
        &app,
        req(
            Method::DELETE,
            &format!("/api/v1/shelves/{}", default_apt["id"].as_str().unwrap()),
            &admin,
            None,
        ),
    )
    .await;
    assert_eq!(resp.status(), 400);
    assert_eq!(
        test::call_service(&app, req(Method::DELETE, &uri, &admin, None))
            .await
            .status(),
        204
    );
    assert_eq!(get(&app, "/s/team/apt/dists/stable/InRelease").await.0, 404);
}

#[actix_web::test]
async fn a_shelf_admin_adds_only_sources_they_can_read() {
    use shelf_core::access::Object;
    use shelf_core::model::{GrantLevel, ShelfFormat, Visibility};
    use shelf_core::repository::{AccessRepository, ShelfRepository};
    use shelf_core::shelf::ShelfInput;

    let repo = common::repo().await;
    let gh = source(&repo, "gh", 'a').await;
    let bat = source(&repo, "bat", 'b').await;
    let root = common::create_user(&repo, "admin", Role::Admin).await;
    let keeper = common::create_user(&repo, "keeper", Role::User).await;
    let team = repo
        .create_shelf(
            ShelfFormat::Apt,
            "team",
            ShelfInput {
                name: "Team".into(),
                visibility: Visibility::Private,
                auto_include: false,
                source_ids: vec![gh],
            },
        )
        .await
        .unwrap();
    repo.replace_user_grants(
        keeper.id,
        vec![
            (Object::Shelf(team.id), GrantLevel::Admin),
            (Object::Source(gh), GrantLevel::Read),
        ],
        root.id,
    )
    .await
    .unwrap();
    let keeper = common::token(&keeper);
    let app = common::app(repo.clone()).await;
    let uri = format!("/api/v1/shelves/{}", team.id);
    let put = |body: Value| req(Method::PUT, &uri, &keeper, Some(body));
    for (body, status) in [
        // bat is not theirs to publish, nor every source of the format.
        (
            json!({"name": "Team", "visibility": "private", "autoInclude": false, "sourceIds": [gh, bat]}),
            403,
        ),
        (
            json!({"name": "Team", "visibility": "private", "autoInclude": true}),
            403,
        ),
        // A source already on the shelf, or one they read, is fine.
        (
            json!({"name": "Team tools", "visibility": "private", "autoInclude": false, "sourceIds": [gh]}),
            200,
        ),
    ] {
        let resp = test::call_service(&app, put(body.clone())).await;
        assert_eq!(resp.status(), status, "{body}");
    }
}
