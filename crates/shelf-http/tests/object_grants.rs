//! Grants on one source or shelf: the lists the interface loads show what
//! they reach, without read on the whole instance.

mod common;

use actix_web::test;
use chrono::Utc;
use sea_orm::{ActiveModelTrait, ActiveValue::Set};
use serde_json::Value;
use shelf_core::access::{Object, Subject};
use shelf_core::event::{EventPayload, NewEvent, ReleasePublished};
use shelf_core::model::{ForgeKind, GrantLevel, PackageFormat, Role, Visibility};
use shelf_core::repository::{EventRepository, ForgeRepository, ShelfRepository, SourceRepository};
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
    repo.create_source(
        github.id,
        SourceInput {
            owner: "sharkdp".into(),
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
        .find(|s| s.slug == "default" && s.source_id.is_none())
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
