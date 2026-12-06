//! Background tasks: history, details and the live stream.

mod common;

use std::pin::Pin;

use actix_web::body::MessageBody;
use actix_web::test;
use serde_json::Value;
use shelf_core::model::Role;
use shelf_http::task_hub::TaskHub;

fn get(uri: &str, token: &str) -> actix_http::Request {
    test::TestRequest::get()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request()
}

#[actix_web::test]
async fn only_tasks_that_did_something_are_kept_with_their_logs() {
    let repo = common::repo().await;
    let viewer = common::create_user(&repo, "viewer", Role::User).await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let hub = TaskHub::new(std::sync::Arc::new(repo.clone()));
    let app = common::app_with_hub(repo.clone(), hub.clone()).await;

    let resp = test::call_service(&app, get("/api/v1/tasks", &common::token(&viewer))).await;
    assert_eq!(resp.status(), 403, "needs read on the instance");

    let idle = hub.begin("index", None);
    let busy = hub.begin("publish", None);
    busy.info("published apt/default stable: 3 packages");
    // Running: listed, details from memory.
    let tasks: Value =
        test::read_body_json(test::call_service(&app, get("/api/v1/tasks", &admin)).await).await;
    assert_eq!(tasks["running"].as_array().unwrap().len(), 2);
    let id = tasks["running"][1]["id"].as_str().unwrap().to_owned();
    let detail: Value = test::read_body_json(
        test::call_service(&app, get(&format!("/api/v1/tasks/{id}"), &admin)).await,
    )
    .await;
    assert_eq!(detail["status"], "running");
    assert_eq!(
        detail["logs"][0]["message"],
        "published apt/default stable: 3 packages"
    );

    idle.finish(Ok(None)).await;
    busy.finish(Ok(Some("1 channels published, 0 failed".into())))
        .await;
    let failing = hub.begin("poll", None);
    failing.finish(Err("polling failed: boom".into())).await;

    let tasks: Value =
        test::read_body_json(test::call_service(&app, get("/api/v1/tasks", &admin)).await).await;
    assert_eq!(tasks["running"].as_array().unwrap().len(), 0);
    let recent = tasks["recent"].as_array().unwrap();
    assert_eq!(recent.len(), 2, "the idle round is not kept");
    assert_eq!(recent[0]["status"], "failed");
    assert_eq!(recent[0]["error"], "polling failed: boom");
    assert_eq!(recent[1]["summary"], "1 channels published, 0 failed");
    assert!(recent[1].get("logs").is_none(), "logs only in the details");
    let detail: Value = test::read_body_json(
        test::call_service(&app, get(&format!("/api/v1/tasks/{id}"), &admin)).await,
    )
    .await;
    assert_eq!(detail["status"], "succeeded");
    assert_eq!(detail["logs"].as_array().unwrap().len(), 1);

    let resp = test::call_service(
        &app,
        get(&format!("/api/v1/tasks/{}", uuid::Uuid::now_v7()), &admin),
    )
    .await;
    assert_eq!(resp.status(), 404);
}

#[actix_web::test]
async fn the_live_stream_sends_task_and_log_events() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let hub = TaskHub::new(std::sync::Arc::new(repo.clone()));
    let app = common::app_with_hub(repo, hub.clone()).await;

    let resp = test::call_service(&app, get("/api/v1/tasks/events", &admin)).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        resp.headers().get("content-type").unwrap(),
        "text/event-stream"
    );
    let mut body = resp.into_body();
    let mut next = async || {
        let chunk = std::future::poll_fn(|cx| Pin::new(&mut body).poll_next(cx))
            .await
            .unwrap()
            .unwrap();
        String::from_utf8(chunk.to_vec()).unwrap()
    };

    assert_eq!(next().await, "retry: 5000\n: connected\n\n");
    let task = hub.begin("poll", None);
    task.warn("cli/cli: quota low");
    task.finish(Ok(Some("1 changed".into()))).await;

    let started = next().await;
    assert!(started.starts_with("event: task\ndata: "), "{started}");
    assert!(started.contains("\"status\":\"running\""));
    let log = next().await;
    assert!(log.starts_with("event: log\n"));
    assert!(log.contains("\"level\":\"warn\"") && log.contains("cli/cli: quota low"));
    let finished = next().await;
    assert!(finished.contains("\"status\":\"succeeded\"") && finished.contains("1 changed"));
    assert!(finished.ends_with("\n\n"));
}

#[actix_web::test]
async fn an_interrupted_task_ends_as_failed() {
    let repo = common::repo().await;
    let hub = TaskHub::new(std::sync::Arc::new(repo));
    let mut events = hub.subscribe();
    drop(hub.begin("janitor", None));
    assert!(hub.running().is_empty());
    let _started = events.recv().await.unwrap();
    match events.recv().await.unwrap() {
        shelf_http::task_hub::TaskEvent::Task(t) => {
            assert_eq!(t.status.as_str(), "failed");
            assert_eq!(t.error.as_deref(), Some("interrupted"));
        }
        other => panic!("unexpected {other:?}"),
    }
}
