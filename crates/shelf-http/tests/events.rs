mod common;

use actix_web::test;
use chrono::Utc;
use serde_json::Value;
use shelf_core::event::{EventPayload, NewEvent, ReleasePublished};
use shelf_core::model::Role;
use shelf_core::repository::EventRepository;

fn get(uri: &str, token: Option<&str>) -> actix_http::Request {
    let mut r = test::TestRequest::get().uri(uri);
    if let Some(token) = token {
        r = r.insert_header(("Authorization", format!("Bearer {token}")));
    }
    r.to_request()
}

#[actix_web::test]
async fn the_feed_lists_recent_events_for_readers() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let nobody = common::create_user(&repo, "nobody", Role::User).await;
    let events = (1..=3)
        .map(|n| NewEvent {
            source_id: None,
            payload: EventPayload::ReleasePublished(ReleasePublished {
                owner: "sharkdp".into(),
                repo: "bat".into(),
                tag: format!("v0.{n}"),
                name: None,
                prerelease: n == 3,
                published_at: Utc::now(),
                packages: 8,
                url: None,
            }),
        })
        .collect();
    repo.record_events(events).await.unwrap();
    let app = common::app(repo).await;

    let resp = test::call_service(
        &app,
        get("/api/v1/events?limit=2", Some(&common::token(&admin))),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    let list = body.as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["kind"], "release_published");
    assert_eq!(list[0]["tag"], "v0.3");
    assert_eq!(list[0]["prerelease"], true);
    assert_eq!(list[0]["repo"], "bat");
    assert!(list[0].get("publishedAt").is_some());

    // The summary counts every release of the period, beyond any page size.
    let resp = test::call_service(
        &app,
        get(
            "/api/v1/events/summary?days=7",
            Some(&common::token(&admin)),
        ),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["days"], 7);
    assert_eq!(body["releasesPublished"], 3);
    let resp = test::call_service(
        &app,
        get(
            "/api/v1/events/summary?days=9999",
            Some(&common::token(&admin)),
        ),
    )
    .await;
    assert_eq!(test::read_body_json::<Value, _>(resp).await["days"], 365);

    // Without any grant: nothing to see.
    let resp = test::call_service(&app, get("/api/v1/events", Some(&common::token(&nobody)))).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        test::read_body_json::<Value, _>(resp).await,
        Value::Array(vec![])
    );
    let resp = test::call_service(
        &app,
        get("/api/v1/events/summary", Some(&common::token(&nobody))),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        test::read_body_json::<Value, _>(resp).await["releasesPublished"],
        0
    );
    let resp = test::call_service(&app, get("/api/v1/events", None)).await;
    assert_eq!(resp.status(), 401);
}
