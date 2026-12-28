//! The shelf managed for each source, at /gh/{owner}/{repo}/{format}.

mod common;

use std::sync::Arc;

use actix_web::http::Method;
use actix_web::test;
use chrono::Utc;
use serde_json::{Value, json};
use shelf_core::model::{ForgeKind, PackageFormat, Role, ShelfFormat, Visibility};
use shelf_core::package::{PackageSummary, ParsedMeta};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    ForgeRepository, PackageMetaRepository, ReleaseRepository, ShelfRepository, SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

fn rules(formats: Vec<PackageFormat>) -> SelectionRules {
    SelectionRules {
        formats,
        architectures: vec![],
        include_pattern: None,
        exclude_pattern: None,
        keep_releases: None,
        include_prereleases: false,
    }
}

async fn source(repo: &SeaOrmRepository) -> Uuid {
    source_with(repo, false).await
}

fn input(private: bool) -> SourceInput {
    SourceInput {
        owner: "Cli".into(),
        repo: "gh".into(),
        enabled: true,
        private,
        rules: rules(vec![PackageFormat::Deb, PackageFormat::Rpm]),
        poll_interval_secs: 3600,
    }
}

async fn source_with(repo: &SeaOrmRepository, private: bool) -> Uuid {
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let source = repo.create_source(github.id, input(private)).await.unwrap();
    let sha = "a".repeat(64);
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
                name: "gh_1_amd64.deb".into(),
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
    let control = shelf_formats::deb::DebControl::parse(
        "Package: gh\nVersion: 1\nArchitecture: amd64\nDescription: d\n",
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

fn publisher(repo: &SeaOrmRepository, on: bool) -> shelf_sync::Publisher<SeaOrmRepository> {
    let key = common::test_key();
    shelf_sync::Publisher::new(Arc::new(repo.clone()), key.signer)
        .with_jar_signer(key.jar)
        .with_public_url(Some("https://pkg.example".into()))
        .with_source_shelves(on)
}

fn get(uri: &str) -> actix_http::Request {
    test::TestRequest::get().uri(uri).to_request()
}

#[actix_web::test]
async fn a_private_source_is_only_in_the_shelves_that_list_it() {
    let repo = common::repo().await;
    let id = source_with(&repo, true).await;
    let publisher = publisher(&repo, true);
    let default_apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let managed = || async {
        repo.list_shelves()
            .await
            .unwrap()
            .into_iter()
            .filter(|s| s.source_id == Some(id))
            .count()
    };
    let in_default = || async {
        shelf_core::shelf::shelf_sources(&default_apt, &repo, &repo)
            .await
            .unwrap()
            .iter()
            .any(|s| s.id == id)
    };

    publisher.publish_all(Utc::now()).await.unwrap();
    assert_eq!(managed().await, 0, "no /gh/ shelf");
    assert!(!in_default().await);
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(&app, get("/gh/cli/gh/apt/dists/stable/InRelease")).await;
    assert_eq!(resp.status(), 404);

    let shelf = repo
        .create_shelf(
            ShelfFormat::Apt,
            "team",
            shelf_core::shelf::ShelfInput {
                name: "Team".into(),
                visibility: Visibility::Private,
                auto_include: false,
                source_ids: vec![id],
            },
        )
        .await
        .unwrap();
    assert!(
        shelf_core::shelf::shelf_sources(&shelf, &repo, &repo)
            .await
            .unwrap()
            .iter()
            .any(|s| s.id == id),
        "a shelf listing it publishes it"
    );

    repo.set_source_private(id, false).await.unwrap();
    publisher.publish_all(Utc::now()).await.unwrap();
    assert_eq!(managed().await, 2);
    assert!(in_default().await);

    repo.set_source_private(id, true).await.unwrap();
    publisher.publish_all(Utc::now()).await.unwrap();
    assert_eq!(managed().await, 0, "made private, its /gh/ shelves go");
    assert!(!in_default().await);
}

#[actix_web::test]
async fn a_source_made_private_leaves_the_shared_shelves_at_once() {
    let repo = common::repo().await;
    let id = source(&repo).await;
    publisher(&repo, true)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let managed = || async {
        repo.list_shelves()
            .await
            .unwrap()
            .into_iter()
            .filter(|s| s.source_id == Some(id))
            .count()
    };
    assert_eq!(managed().await, 2);
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::put()
            .uri(&format!("/api/v1/sources/{id}"))
            .insert_header(("Authorization", format!("Bearer {}", common::token(&admin))))
            .set_json(
                json!({"owner": "Cli", "repo": "gh", "formats": ["deb", "rpm"], "private": true}),
            )
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(managed().await, 0, "no wait for the next round");
    let resp = test::call_service(&app, get("/apt/dists/stable/main/binary-amd64/Packages")).await;
    let packages = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    assert!(!packages.contains("Package: gh"), "{packages}");
}

#[actix_web::test]
async fn each_source_gets_its_own_shelves_that_follow_it() {
    let repo = common::repo().await;
    let github = repo.find_forge(ForgeKind::Github).await.unwrap().id;
    // New source shelves take the visibility of the default one.
    let default_rpm = repo
        .find_shelf(ShelfFormat::Rpm, "default")
        .await
        .unwrap()
        .unwrap();
    repo.set_shelf_visibility(default_rpm.id, Visibility::Private)
        .await
        .unwrap();
    let id = source(&repo).await;
    publisher(&repo, true)
        .publish_all(Utc::now())
        .await
        .unwrap();

    let managed: Vec<_> = repo
        .list_shelves()
        .await
        .unwrap()
        .into_iter()
        .filter(|s| s.source_id == Some(id))
        .collect();
    assert_eq!(managed.len(), 2, "apt and rpm, the formats it publishes");
    let slug = shelf_core::shelf::source_shelf_slug(github, "Cli", "gh");
    assert!(slug.starts_with("gh-cli-gh-"), "{slug}");
    assert!(managed.iter().all(|s| s.slug == slug && s.name == "cli-gh"));
    assert_eq!(
        managed
            .iter()
            .find(|s| s.format == ShelfFormat::Rpm)
            .unwrap()
            .visibility,
        Visibility::Private
    );

    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(
        &app,
        get("/gh/cli/gh/apt/dists/stable/main/binary-amd64/Packages"),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert!(String::from_utf8_lossy(&test::read_body(resp).await).contains("Package: gh"));
    assert_eq!(
        test::call_service(&app, get("/gh/cli/gh/rpm/stable/repodata/repomd.xml"))
            .await
            .status(),
        401
    );
    assert_eq!(
        test::call_service(&app, get("/gh/cli/gh/fdroid/repo/entry.jar"))
            .await
            .status(),
        404
    );
    assert_eq!(
        test::call_service(&app, get("/gh/cli/other/apt/dists/stable/InRelease"))
            .await
            .status(),
        404
    );

    // Managed: the visibility may change, the rest follows the source.
    let apt = managed
        .iter()
        .find(|s| s.format == ShelfFormat::Apt)
        .unwrap();
    let uri = format!("/api/v1/shelves/{}", apt.id);
    let auth = ("Authorization", format!("Bearer {admin}"));
    let resp = test::call_service(
        &app,
        test::TestRequest::default()
            .method(Method::PUT)
            .uri(&uri)
            .insert_header(auth.clone())
            .set_json(json!({"name": "renamed", "visibility": "private", "autoInclude": true}))
            .to_request(),
    )
    .await;
    let edited: Value = test::read_body_json(resp).await;
    assert_eq!(edited["visibility"], "private");
    assert_eq!(edited["name"], "cli-gh");
    assert_eq!(edited["sourceId"], id.to_string());
    let resp = test::call_service(
        &app,
        test::TestRequest::default()
            .method(Method::DELETE)
            .uri(&uri)
            .insert_header(auth)
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 400);

    // The source drops rpm: its rpm shelf goes; turned off: all go.
    let source = repo.find_source(id).await.unwrap().unwrap();
    let mut input = SourceInput {
        owner: source.owner.clone(),
        repo: source.repo.clone(),
        enabled: true,
        private: false,
        rules: rules(vec![PackageFormat::Deb]),
        poll_interval_secs: 3600,
    };
    repo.update_source(id, input.clone()).await.unwrap();
    publisher(&repo, true)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let count = |shelves: Vec<shelf_core::shelf::Shelf>| {
        shelves.iter().filter(|s| s.source_id == Some(id)).count()
    };
    assert_eq!(count(repo.list_shelves().await.unwrap()), 1);
    input.enabled = false;
    repo.update_source(id, input).await.unwrap();
    publisher(&repo, true)
        .publish_all(Utc::now())
        .await
        .unwrap();
    assert_eq!(
        count(repo.list_shelves().await.unwrap()),
        0,
        "a disabled source has none"
    );
}

#[actix_web::test]
async fn source_shelves_can_be_turned_off() {
    let repo = common::repo().await;
    let id = source(&repo).await;
    publisher(&repo, true)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let fdroid_free = |shelves: &[shelf_core::shelf::Shelf]| {
        shelves.iter().filter(|s| s.source_id == Some(id)).count()
    };
    assert_eq!(fdroid_free(&repo.list_shelves().await.unwrap()), 2);
    publisher(&repo, false)
        .publish_all(Utc::now())
        .await
        .unwrap();
    assert_eq!(fdroid_free(&repo.list_shelves().await.unwrap()), 0);
}

#[actix_web::test]
async fn a_source_shelf_that_cannot_be_created_does_not_stop_the_others() {
    let repo = common::repo().await;
    let github = repo.find_forge(ForgeKind::Github).await.unwrap().id;
    let id = source(&repo).await;
    // An existing shelf already holds the slug the apt one would get.
    repo.create_shelf(
        ShelfFormat::Apt,
        &shelf_core::shelf::source_shelf_slug(github, "Cli", "gh"),
        shelf_core::shelf::ShelfInput {
            name: "taken".into(),
            visibility: Visibility::Public,
            auto_include: true,
            source_ids: vec![],
        },
    )
    .await
    .unwrap();
    let outcomes = publisher(&repo, true)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let managed: Vec<_> = repo
        .list_shelves()
        .await
        .unwrap()
        .into_iter()
        .filter(|s| s.source_id == Some(id))
        .collect();
    assert_eq!(managed.len(), 1);
    assert_eq!(managed[0].format, ShelfFormat::Rpm);
    assert!(
        outcomes
            .iter()
            .any(|(s, _, o)| s.slug == "default" && s.format == ShelfFormat::Apt && o.is_ok()),
        "the other shelves are still published"
    );
}

/// The package file the shelf at `base` lists for `gh`.
async fn pool_file(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    base: &str,
) -> String {
    let resp = test::call_service(
        app,
        get(&format!("{base}/dists/stable/main/binary-amd64/Packages")),
    )
    .await;
    let packages = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    let filename = packages
        .lines()
        .find_map(|l| l.strip_prefix("Filename: "))
        .unwrap_or_else(|| panic!("no file in {packages}"))
        .to_owned();
    format!("{base}/{filename}")
}

#[actix_web::test]
async fn the_files_of_a_private_source_are_refused_before_any_publication() {
    let repo = common::repo().await;
    let id = source(&repo).await;
    publisher(&repo, true)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let app = common::app(repo.clone()).await;
    let own = pool_file(&app, "/gh/cli/gh/apt").await;
    let shared = pool_file(&app, "/apt").await;
    for uri in [&own, &shared] {
        let status = test::call_service(&app, get(uri)).await.status();
        assert_ne!(status, 404, "{uri} is served while public");
    }

    repo.set_source_private(id, true).await.unwrap();
    for uri in [&own, &shared] {
        let status = test::call_service(&app, get(uri)).await.status();
        assert_eq!(status, 404, "{uri}: refused at once, still listed");
    }
}

#[actix_web::test]
async fn the_startup_check_republishes_the_shared_indexes_before_serving() {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
    use shelf_persistence::entity::source as source_row;

    let repo = common::repo().await;
    let id = source(&repo).await;
    let mut row: source_row::ActiveModel = source_row::Entity::find_by_id(id)
        .one(repo.connection())
        .await
        .unwrap()
        .unwrap()
        .into();
    row.visibility_checked = Set(false);
    row.update(repo.connection()).await.unwrap();
    let publisher = publisher(&repo, true);
    publisher.publish_all(Utc::now()).await.unwrap();
    let app = common::app(repo.clone()).await;
    let packages = || async {
        let resp =
            test::call_service(&app, get("/apt/dists/stable/main/binary-amd64/Packages")).await;
        String::from_utf8(test::read_body(resp).await.to_vec()).unwrap()
    };
    assert!(packages().await.contains("Package: gh"));

    let forge = Arc::new(common::FileForge::default());
    *forge.repos.lock().unwrap() = vec![shelf_forge::RepoSummary {
        owner: "Cli".into(),
        repo: "gh".into(),
        description: None,
        stars: 0,
        private: true,
    }];
    let github = repo.find_forge(ForgeKind::Github).await.unwrap().id;
    let forges = shelf_forge::ForgeSet::single(github, "GitHub", forge);
    let switched =
        shelf_http::visibility::check_existing_sources_and_publish(&repo, &forges, &publisher)
            .await
            .unwrap();
    assert_eq!(switched, 1);
    assert!(!packages().await.contains("Package: gh"));
}

#[actix_web::test]
async fn making_private_a_source_a_public_shelf_lists_succeeds() {
    let repo = common::repo().await;
    let id = source(&repo).await;
    repo.create_shelf(
        ShelfFormat::Apt,
        "team",
        shelf_core::shelf::ShelfInput {
            name: "Team".into(),
            visibility: Visibility::Public,
            auto_include: false,
            source_ids: vec![id],
        },
    )
    .await
    .unwrap();
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::put()
            .uri(&format!("/api/v1/sources/{id}"))
            .insert_header(("Authorization", format!("Bearer {}", common::token(&admin))))
            .set_json(
                json!({"owner": "Cli", "repo": "gh", "formats": ["deb", "rpm"], "private": true}),
            )
            .to_request(),
    )
    .await;
    assert_eq!(
        resp.status(),
        200,
        "the listing shelf is warned about, not an error"
    );
    assert_eq!(
        shelf_http::visibility::public_shelves_listing(&repo, id)
            .await
            .unwrap()
            .len(),
        1
    );
}

fn admin_req(method: Method, uri: &str, token: &str, body: Option<Value>) -> actix_http::Request {
    let mut r = test::TestRequest::default()
        .method(method)
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")));
    if let Some(body) = body {
        r = r.set_json(body);
    }
    r.to_request()
}

#[actix_web::test]
async fn every_start_deletes_the_gh_shelves_of_private_sources() {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
    use shelf_persistence::entity::source as source_row;

    let repo = common::repo().await;
    let id = source(&repo).await;
    let publisher = publisher(&repo, true);
    publisher.publish_all(Utc::now()).await.unwrap();
    // Made private, then stopped before any publication.
    let mut row: source_row::ActiveModel = source_row::Entity::find_by_id(id)
        .one(repo.connection())
        .await
        .unwrap()
        .unwrap()
        .into();
    row.private = Set(true);
    row.update(repo.connection()).await.unwrap();
    let managed = || async {
        repo.list_shelves()
            .await
            .unwrap()
            .into_iter()
            .filter(|s| s.source_id == Some(id))
            .count()
    };
    assert_eq!(managed().await, 2);

    let forges = shelf_forge::ForgeSet::single(
        repo.find_forge(ForgeKind::Github).await.unwrap().id,
        "GitHub",
        Arc::new(common::FileForge::default()),
    );
    let switched =
        shelf_http::visibility::check_existing_sources_and_publish(&repo, &forges, &publisher)
            .await
            .unwrap();
    assert_eq!(switched, 0, "nothing left to check");
    assert_eq!(managed().await, 0);
}

#[actix_web::test]
async fn a_public_shelf_listing_a_private_source_by_hand_still_serves_it() {
    let repo = common::repo().await;
    let id = source(&repo).await;
    repo.create_shelf(
        ShelfFormat::Apt,
        "team",
        shelf_core::shelf::ShelfInput {
            name: "Team".into(),
            visibility: Visibility::Public,
            auto_include: false,
            source_ids: vec![id],
        },
    )
    .await
    .unwrap();
    publisher(&repo, true)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let app = common::app(repo.clone()).await;
    let listed = pool_file(&app, "/s/team/apt").await;
    repo.set_source_private(id, true).await.unwrap();
    let status = test::call_service(&app, get(&listed)).await.status();
    assert_ne!(status, 404, "listing it was a choice");
}

#[actix_web::test]
async fn an_environment_of_the_default_shelf_refuses_a_private_source() {
    let repo = common::repo().await;
    let id = source(&repo).await;
    publisher(&repo, true)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(
        &app,
        admin_req(
            Method::POST,
            &format!("/api/v1/shelves/{}/environments", apt.id),
            &admin,
            Some(json!({"name": "prod", "channel": "stable"})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let resp = test::call_service(&app, get("/apt/dists/prod/main/binary-amd64/Packages")).await;
    let packages = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    let file = packages
        .lines()
        .find_map(|l| l.strip_prefix("Filename: "))
        .expect("prod lists the package")
        .to_owned();

    repo.set_source_private(id, true).await.unwrap();
    let resp = test::call_service(&app, get("/apt/dists/prod/main/binary-amd64/Packages")).await;
    let packages = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    assert!(
        packages.contains("Package: gh"),
        "pinned until promoted again"
    );
    let status = test::call_service(&app, get(&format!("/apt/{file}")))
        .await
        .status();
    assert_eq!(status, 404, "its file is refused all the same");
}

#[actix_web::test]
async fn sources_made_private_are_republished_until_every_public_index_is_complete() {
    let repo = common::repo().await;
    let id = source(&repo).await;
    let publisher = publisher(&repo, true);
    publisher.publish_all(Utc::now()).await.unwrap();
    // Another source of the default shelf with a header still to index:
    // its publication waits.
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let other = repo
        .create_source(
            github.id,
            SourceInput {
                owner: "acme".into(),
                repo: "late".into(),
                enabled: true,
                private: false,
                rules: rules(vec![PackageFormat::Deb]),
                poll_interval_secs: 3600,
            },
        )
        .await
        .unwrap();
    let sha = "c".repeat(64);
    repo.sync_releases(
        other.id,
        vec![ReleaseData {
            forge_release_id: "late".into(),
            tag: "v1".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![AssetData {
                forge_asset_id: "late".into(),
                name: "late_1_amd64.deb".into(),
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

    repo.set_source_private(id, true).await.unwrap();
    assert_eq!(marked(&repo).await, vec![id]);
    shelf_http::visibility::publish_for_private_sources(&repo, &publisher, "in a test", false)
        .await;
    assert_eq!(
        marked(&repo).await,
        vec![id],
        "the default shelf waits: its index still lists the source"
    );

    // As after a crash: the next start publishes again, and completes.
    let control = shelf_formats::deb::DebControl::parse(
        "Package: late\nVersion: 1\nArchitecture: amd64\nDescription: d\n",
    )
    .unwrap();
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Deb, &sha, other.id)
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: "late".into(),
                version: "1".into(),
                arch: "amd64".into(),
            },
            data: serde_json::to_string(&control).unwrap(),
        },
    )
    .await
    .unwrap();
    let forges =
        shelf_forge::ForgeSet::single(github.id, "GitHub", Arc::new(common::FileForge::default()));
    shelf_http::visibility::check_existing_sources_and_publish(&repo, &forges, &publisher)
        .await
        .unwrap();
    assert!(marked(&repo).await.is_empty());
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(&app, get("/apt/dists/stable/main/binary-amd64/Packages")).await;
    let packages = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    assert!(
        !packages.contains("Package: gh") && packages.contains("Package: late"),
        "{packages}"
    );
}

/// A source of the default apt shelf whose header is not indexed yet: that
/// shelf's publication waits. Returns the asset's SHA-256.
async fn unindexed_source(repo: &SeaOrmRepository) -> (String, Uuid) {
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let late = repo
        .create_source(
            github.id,
            SourceInput {
                owner: "acme".into(),
                repo: "slow".into(),
                enabled: true,
                private: false,
                rules: rules(vec![PackageFormat::Deb]),
                poll_interval_secs: 3600,
            },
        )
        .await
        .unwrap();
    let sha = "d".repeat(64);
    repo.sync_releases(
        late.id,
        vec![ReleaseData {
            forge_release_id: "slow".into(),
            tag: "v1".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![AssetData {
                forge_asset_id: "slow".into(),
                name: "slow_1_amd64.deb".into(),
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
    (sha, late.id)
}

async fn index(repo: &SeaOrmRepository, name: &str, sha: &str, source_id: Uuid) {
    let control = shelf_formats::deb::DebControl::parse(&format!(
        "Package: {name}\nVersion: 1\nArchitecture: amd64\nDescription: d\n"
    ))
    .unwrap();
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Deb, sha, source_id)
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
}

#[actix_web::test]
async fn a_put_marks_the_source_and_a_complete_worker_round_clears_it() {
    let repo = common::repo().await;
    let id = source(&repo).await;
    let (sha, late) = unindexed_source(&repo).await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let resp = test::call_service(
        &app,
        admin_req(
            Method::PUT,
            &format!("/api/v1/sources/{id}"),
            &admin,
            Some(json!({"owner": "Cli", "repo": "gh", "formats": ["deb", "rpm"], "private": true})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(marked(&repo).await, vec![id], "the default shelf waits");

    index(&repo, "slow", &sha, late).await;
    let publisher = publisher(&repo, true);
    let hub = shelf_http::task_hub::TaskHub::new(Arc::new(repo.clone()));
    let task = hub.begin("publish", None);
    shelf_http::worker::publish_round(&publisher, &task)
        .await
        .unwrap();
    assert!(marked(&repo).await.is_empty());
}

#[actix_web::test]
async fn only_public_shelves_decide_and_a_failure_keeps_the_mark() {
    let repo = common::repo().await;
    let id = source(&repo).await;
    repo.set_source_private(id, true).await.unwrap();
    let shelves = repo.list_shelves().await.unwrap();
    let apt = shelves
        .iter()
        .find(|s| s.format == ShelfFormat::Apt && s.slug == "default")
        .unwrap()
        .clone();
    let alpine = shelves
        .iter()
        .find(|s| s.format == ShelfFormat::Alpine && s.slug == "default")
        .unwrap()
        .clone();
    assert_eq!(alpine.visibility, Visibility::Private);
    let channel = shelf_core::model::Channel::Stable;

    let failed: Vec<shelf_sync::ChannelOutcome> = vec![(
        apt,
        channel,
        Err(shelf_sync::PublishError::Meta("x".into(), "y".into())),
    )];
    assert!(
        !shelf_http::visibility::settle_private_sources(
            &repo,
            &repo.sources_pending_republish().await.unwrap(),
            &failed
        )
        .await
    );
    assert_eq!(marked(&repo).await, vec![id]);

    let private_waiting: Vec<shelf_sync::ChannelOutcome> = vec![(
        alpine,
        channel,
        Ok(shelf_sync::PublishOutcome::Waiting {
            pending: 1,
            resigned: false,
        }),
    )];
    assert!(
        shelf_http::visibility::settle_private_sources(
            &repo,
            &repo.sources_pending_republish().await.unwrap(),
            &private_waiting
        )
        .await
    );
    assert!(marked(&repo).await.is_empty());
}

#[actix_web::test]
async fn a_mark_written_again_after_it_was_read_is_kept() {
    let repo = common::repo().await;
    let id = source(&repo).await;
    repo.set_source_private(id, true).await.unwrap();
    let read = repo.sources_pending_republish().await.unwrap();
    // Made private again while the round publishes.
    repo.set_source_private(id, false).await.unwrap();
    repo.set_source_private(id, true).await.unwrap();
    repo.clear_republish_pending(&read).await.unwrap();
    assert_eq!(marked(&repo).await, vec![id]);
    let again = repo.sources_pending_republish().await.unwrap();
    repo.clear_republish_pending(&again).await.unwrap();
    assert!(marked(&repo).await.is_empty());
}

#[actix_web::test]
async fn a_mark_written_again_by_the_startup_check_is_kept() {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
    use shelf_persistence::entity::source as source_row;

    let repo = common::repo().await;
    let id = source(&repo).await;
    repo.set_source_private(id, true).await.unwrap();
    let read = repo.sources_pending_republish().await.unwrap();
    // The startup check marks it again, without touching updated_at.
    let mut row: source_row::ActiveModel = source_row::Entity::find_by_id(id)
        .one(repo.connection())
        .await
        .unwrap()
        .unwrap()
        .into();
    row.visibility_checked = Set(false);
    row.update(repo.connection()).await.unwrap();
    repo.record_visibility_check(id, true).await.unwrap();
    repo.clear_republish_pending(&read).await.unwrap();
    assert_eq!(marked(&repo).await, vec![id]);
}

/// The sources marked for a republication.
async fn marked(repo: &SeaOrmRepository) -> Vec<Uuid> {
    repo.sources_pending_republish()
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect()
}
