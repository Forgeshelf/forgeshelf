mod common;

use actix_web::test;
use serde_json::Value;

#[actix_web::test]
async fn health_reports_ok_the_version_and_the_database() {
    let app = common::app(common::repo().await).await;
    let resp = test::call_service(&app, test::TestRequest::get().uri("/health").to_request()).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["status"], "ok");
    assert_eq!(body["database"], "up");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
}

#[actix_web::test]
async fn health_is_degraded_when_the_database_is_gone() {
    let repo = common::repo().await;
    let app = common::app(repo.clone()).await;
    repo.connection().clone().close().await.unwrap();
    let resp = test::call_service(&app, test::TestRequest::get().uri("/health").to_request()).await;
    assert_eq!(resp.status(), 503);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["status"], "degraded");
    assert_eq!(body["database"], "down");
}

#[actix_web::test]
async fn unknown_api_routes_answer_json_404() {
    let app = common::app(common::repo().await).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri("/api/v1/nope").to_request(),
    )
    .await;
    assert_eq!(resp.status(), 404);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["error"], "resource not found");
}
