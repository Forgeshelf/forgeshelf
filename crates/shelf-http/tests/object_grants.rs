//! Grants on one source or shelf: the lists the interface loads show what
//! they reach, without read on the whole instance.

mod common;

use actix_web::test;
use chrono::Utc;
use sea_orm::{ActiveModelTrait, ActiveValue::Set};
use serde_json::Value;
use shelf_core::access::{Object, Subject};
use shelf_core::event::{EventPayload, NewEvent, ReleasePublished};
use shelf_core::model::{ForgeKind, GrantLevel, PackageFormat, Role, ShelfFormat, Visibility};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    EventRepository, ForgeRepository, ReleaseRepository, ShelfRepository, SourceRepository,
};
use shelf_core::shelf::source_shelves;
use shelf_core::source::{SelectionRules, Source, SourceInput};
use shelf_persistence::SeaOrmRepository;
use shelf_persistence::entity::grant;
use uuid::Uuid;

async fn give(repo: &SeaOrmRepository, user: Uuid, object: Object, level: GrantLevel) {
    grant::ActiveModel {
        id: Set(Uuid::now_v7()),
        subject_kind: Set(Subject::User(user).kind().as_str().into()),
        subject_id: Set(user),
        object_kind: Set(object.kind().as_str().into()),
        object_id: Set(object.id()),
        level: Set(level.as_str().into()),
        created_by: Set(None),
        origin: Set("local".into()),
        created_at: Set(Utc::now()),
    }
    .insert(repo.connection())
    .await
    .unwrap();
}

async fn source(repo: &SeaOrmRepository, name: &str) -> Source {
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    source_on(repo, github.id, name, false).await
}

async fn source_on(repo: &SeaOrmRepository, forge: Uuid, name: &str, private: bool) -> Source {
    repo.create_source(
        forge,
        SourceInput {
            owner: "sharkdp".into(),
            repo: name.into(),
            enabled: true,
            private,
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
    .unwrap()
}

fn published(source: Option<Uuid>, tag: &str) -> NewEvent {
    NewEvent {
        source_id: source,
        payload: EventPayload::ReleasePublished(ReleasePublished {
            owner: "sharkdp".into(),
            repo: "bat".into(),
            tag: tag.into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            packages: 1,
            url: None,
        }),
    }
}

async fn get_json(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    uri: &str,
    token: &str,
) -> Value {
    let req = test::TestRequest::get()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    let resp = test::call_service(app, req).await;
    assert_eq!(resp.status(), 200, "{uri}");
    test::read_body_json(resp).await
}

fn field<'a>(list: &'a Value, key: &str) -> Vec<&'a str> {
    let mut out: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v[key].as_str().unwrap())
        .collect();
    out.sort_unstable();
    out
}

#[actix_web::test]
async fn lists_show_what_object_grants_reach() {
    let repo = common::repo().await;
    let bat = source(&repo, "bat").await;
    let fd = source(&repo, "fd").await;
    repo.sync_source_shelves(&source_shelves(std::slice::from_ref(&bat)), &|_| {
        Visibility::Private
    })
    .await
    .unwrap();
    let shelves = repo.list_shelves().await.unwrap();
    let bat_shelf = shelves
        .iter()
        .find(|s| s.source_id == Some(bat.id))
        .unwrap();
    let apt = shelves
        .iter()
        .find(|s| s.slug == "default" && s.format == ShelfFormat::Apt)
        .unwrap();
    repo.record_events(vec![
        published(Some(bat.id), "bat"),
        published(Some(fd.id), "fd"),
        published(None, "instance"),
    ])
    .await
    .unwrap();

    let maintainer = common::create_user(&repo, "maintainer", Role::User).await;
    give(
        &repo,
        maintainer.id,
        Object::Source(bat.id),
        GrantLevel::Maintain,
    )
    .await;
    let shelf_admin = common::create_user(&repo, "shelf-admin", Role::User).await;
    give(
        &repo,
        shelf_admin.id,
        Object::Shelf(apt.id),
        GrantLevel::Admin,
    )
    .await;
    let reader = common::create_user(&repo, "reader", Role::User).await;
    give(&repo, reader.id, Object::Instance, GrantLevel::Read).await;
    let nobody = common::create_user(&repo, "nobody", Role::User).await;
    let app = common::app(repo.clone()).await;
    let (maintainer, shelf_admin, reader, nobody) = (
        common::token(&maintainer),
        common::token(&shelf_admin),
        common::token(&reader),
        common::token(&nobody),
    );

    let sources = get_json(&app, "/api/v1/sources", &maintainer).await;
    assert_eq!(field(&sources, "repo"), ["bat"]);
    assert_eq!(
        field(&get_json(&app, "/api/v1/sources", &reader).await, "repo"),
        ["bat", "fd"]
    );
    for token in [&shelf_admin, &nobody] {
        assert_eq!(
            get_json(&app, "/api/v1/sources", token).await,
            Value::Array(vec![])
        );
    }

    let bat_shelf_id = bat_shelf.id.to_string();
    assert_eq!(
        field(&get_json(&app, "/api/v1/shelves", &maintainer).await, "id"),
        [bat_shelf_id.as_str()],
        "the shelf managed for the source"
    );
    let apt_id = apt.id.to_string();
    assert_eq!(
        field(&get_json(&app, "/api/v1/shelves", &shelf_admin).await, "id"),
        [apt_id.as_str()]
    );
    assert_eq!(
        get_json(&app, "/api/v1/shelves", &reader)
            .await
            .as_array()
            .unwrap()
            .len(),
        shelves.len()
    );
    assert_eq!(
        get_json(&app, "/api/v1/shelves", &nobody).await,
        Value::Array(vec![])
    );

    assert_eq!(
        field(&get_json(&app, "/api/v1/forges", &maintainer).await, "kind"),
        ["github"]
    );
    assert_eq!(
        get_json(&app, "/api/v1/forges", &nobody).await,
        Value::Array(vec![])
    );

    assert_eq!(
        field(&get_json(&app, "/api/v1/events", &maintainer).await, "tag"),
        ["bat"]
    );
    assert_eq!(
        field(&get_json(&app, "/api/v1/events", &reader).await, "tag"),
        ["bat", "fd", "instance"]
    );
    assert_eq!(
        get_json(&app, "/api/v1/events", &nobody).await,
        Value::Array(vec![])
    );
    let summary = |token| {
        let app = &app;
        async move { get_json(app, "/api/v1/events/summary", token).await["releasesPublished"].clone() }
    };
    assert_eq!(summary(&maintainer).await, 1);
    assert_eq!(summary(&reader).await, 3);
    assert_eq!(summary(&nobody).await, 0);
}

#[actix_web::test]
async fn a_moved_source_keeps_its_former_history_from_its_readers() {
    let repo = common::repo().await;
    let bat = source(&repo, "bat").await;
    repo.record_events(vec![published(Some(bat.id), "former")])
        .await
        .unwrap();
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let maintainer = common::create_user(&repo, "maintainer", Role::User).await;
    give(
        &repo,
        maintainer.id,
        Object::Source(bat.id),
        GrantLevel::Maintain,
    )
    .await;
    let maintainer = common::token(&maintainer);
    let app = common::app(repo.clone()).await;
    assert_eq!(
        field(&get_json(&app, "/api/v1/events", &maintainer).await, "tag"),
        ["former"]
    );

    let moved = test::TestRequest::put()
        .uri(&format!("/api/v1/sources/{}", bat.id))
        .insert_header(("Authorization", format!("Bearer {admin}")))
        .set_json(serde_json::json!({
            "owner": "acme",
            "repo": "private-tool",
            "formats": ["deb"],
            "private": true
        }))
        .to_request();
    assert_eq!(test::call_service(&app, moved).await.status(), 200);

    assert_eq!(
        get_json(&app, "/api/v1/events", &maintainer).await,
        Value::Array(vec![])
    );
    assert_eq!(
        get_json(&app, "/api/v1/events/summary", &maintainer).await["releasesPublished"],
        0
    );
    assert_eq!(
        field(&get_json(&app, "/api/v1/events", &admin).await, "tag"),
        ["former"]
    );
}

/// An APK release of `source`, whose package has `sha` as digest.
async fn apk(repo: &SeaOrmRepository, source: Uuid, sha: char) -> String {
    let sha = sha.to_string().repeat(64);
    repo.sync_releases(
        source,
        vec![ReleaseData {
            forge_release_id: "1".into(),
            tag: "v1".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![AssetData {
                forge_asset_id: format!("{source}"),
                name: "app.apk".into(),
                size: 1000,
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
    sha
}

#[actix_web::test]
async fn forges_private_sources_shelf_readers_and_scoped_tokens() {
    let repo = common::repo().await;
    let codeberg = repo
        .upsert_forge(ForgeKind::Forgejo, "codeberg", "https://codeberg.org")
        .await
        .unwrap();
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let bat = source(&repo, "bat").await;
    let fd = source_on(&repo, codeberg.id, "fd", false).await;
    let secret = source_on(&repo, github.id, "secret", true).await;
    let bat_apk = apk(&repo, bat.id, 'a').await;
    let fd_apk = apk(&repo, fd.id, 'b').await;
    repo.record_events(vec![
        published(Some(bat.id), "bat"),
        published(Some(fd.id), "fd"),
        published(Some(secret.id), "secret"),
    ])
    .await
    .unwrap();
    let apt = repo
        .list_shelves()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.slug == "default" && s.format == ShelfFormat::Apt)
        .unwrap();

    let fd_maintainer = common::create_user(&repo, "fd-maintainer", Role::User).await;
    give(
        &repo,
        fd_maintainer.id,
        Object::Source(fd.id),
        GrantLevel::Maintain,
    )
    .await;
    let secret_reader = common::create_user(&repo, "secret-reader", Role::User).await;
    give(
        &repo,
        secret_reader.id,
        Object::Source(secret.id),
        GrantLevel::Read,
    )
    .await;
    let shelf_reader = common::create_user(&repo, "shelf-reader", Role::User).await;
    give(
        &repo,
        shelf_reader.id,
        Object::Shelf(apt.id),
        GrantLevel::Read,
    )
    .await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let (fd_maintainer, secret_reader, shelf_reader) = (
        common::token(&fd_maintainer),
        common::token(&secret_reader),
        common::token(&shelf_reader),
    );

    // Each forge is shown to the readers of its sources only.
    assert_eq!(
        field(&get_json(&app, "/api/v1/forges", &admin).await, "name"),
        ["GitHub", "codeberg"]
    );
    assert_eq!(
        field(
            &get_json(&app, "/api/v1/forges", &fd_maintainer).await,
            "name"
        ),
        ["codeberg"]
    );

    // A private source: its readers see it, nobody else.
    assert_eq!(
        field(
            &get_json(&app, "/api/v1/sources", &secret_reader).await,
            "repo"
        ),
        ["secret"]
    );
    assert_eq!(
        field(
            &get_json(&app, "/api/v1/events", &secret_reader).await,
            "tag"
        ),
        ["secret"]
    );
    assert_eq!(
        field(
            &get_json(&app, "/api/v1/sources", &fd_maintainer).await,
            "repo"
        ),
        ["fd"]
    );

    // A shelf reader sees the shelf, not the sources it gathers.
    let apt_id = apt.id.to_string();
    assert_eq!(
        field(
            &get_json(&app, "/api/v1/shelves", &shelf_reader).await,
            "id"
        ),
        [apt_id.as_str()]
    );
    for uri in ["/api/v1/sources", "/api/v1/events", "/api/v1/forges"] {
        assert_eq!(
            get_json(&app, uri, &shelf_reader).await,
            Value::Array(vec![]),
            "{uri}"
        );
    }

    // An admin's API token reads what its scope reaches, and no more.
    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/api-tokens")
            .insert_header(("Authorization", format!("Bearer {admin}")))
            .set_json(serde_json::json!({
                "name": "ci",
                "scopes": [{"object": "source", "id": fd.id, "level": "read"}]
            }))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let scoped = test::read_body_json::<Value, _>(resp).await["secret"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        field(&get_json(&app, "/api/v1/sources", &scoped).await, "repo"),
        ["fd"]
    );
    assert_eq!(
        field(&get_json(&app, "/api/v1/events", &scoped).await, "tag"),
        ["fd"]
    );
    assert_eq!(
        field(&get_json(&app, "/api/v1/forges", &scoped).await, "name"),
        ["codeberg"]
    );
    assert_eq!(
        get_json(&app, "/api/v1/shelves", &scoped).await,
        Value::Array(vec![])
    );
    let icon = |sha: &str| {
        let req = test::TestRequest::get()
            .uri(&format!("/api/v1/assets/{sha}/icon"))
            .insert_header(("Authorization", format!("Bearer {scoped}")))
            .to_request();
        let app = &app;
        async move {
            let body: Value = test::read_body_json(test::call_service(app, req).await).await;
            body.to_string()
        }
    };
    assert!(icon(&fd_apk).await.contains("not indexed yet"));
    assert!(icon(&bat_apk).await.contains("no such Android package"));
}
