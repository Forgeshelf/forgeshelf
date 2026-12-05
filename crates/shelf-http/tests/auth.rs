mod common;

use actix_web::test;
use chrono::Utc;
use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
use serde_json::{Value, json};
use shelf_core::model::Role;
use shelf_persistence::entity::user;

fn login(username: &str, password: &str) -> actix_http::Request {
    test::TestRequest::post()
        .uri("/api/v1/auth/login")
        .set_json(json!({ "username": username, "password": password }))
        .to_request()
}

fn me(token: Option<&str>) -> actix_http::Request {
    let mut req = test::TestRequest::get().uri("/api/v1/auth/me");
    if let Some(token) = token {
        req = req.insert_header(("Authorization", format!("Bearer {token}")));
    }
    req.to_request()
}

#[actix_web::test]
async fn login_returns_a_token_that_opens_me() {
    let repo = common::repo().await;
    common::create_user(&repo, "alice", Role::Admin).await;
    let app = common::app(repo).await;

    let resp = test::call_service(&app, login("alice", common::PASSWORD)).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["user"]["username"], "alice");
    assert_eq!(body["user"]["role"], "admin");
    assert!(body["user"].get("passwordHash").is_none());
    let token = body["token"].as_str().unwrap();

    let resp = test::call_service(&app, me(Some(token))).await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["username"], "alice");
}

#[actix_web::test]
async fn wrong_password_and_unknown_user_get_the_same_answer() {
    let repo = common::repo().await;
    common::create_user(&repo, "alice", Role::User).await;
    let app = common::app(repo).await;

    for (username, password) in [("alice", "wrong"), ("nobody", common::PASSWORD)] {
        let resp = test::call_service(&app, login(username, password)).await;
        assert_eq!(resp.status(), 401);
        let body: Value = test::read_body_json(resp).await;
        assert_eq!(body["error"], "invalid username or password");
    }
}

#[actix_web::test]
async fn me_requires_a_valid_token() {
    let app = common::app(common::repo().await).await;
    for token in [None, Some("garbage")] {
        let resp = test::call_service(&app, me(token)).await;
        assert_eq!(resp.status(), 401);
    }
}

#[actix_web::test]
async fn disabled_accounts_can_neither_log_in_nor_use_a_token() {
    let repo = common::repo().await;
    let alice = common::create_user(&repo, "alice", Role::User).await;
    let app = common::app(repo.clone()).await;

    let resp = test::call_service(&app, login("alice", common::PASSWORD)).await;
    let body: Value = test::read_body_json(resp).await;
    let token = body["token"].as_str().unwrap().to_owned();

    let mut row: user::ActiveModel = user::Entity::find_by_id(alice.id)
        .one(repo.connection())
        .await
        .unwrap()
        .unwrap()
        .into();
    row.disabled_at = Set(Some(Utc::now()));
    row.update(repo.connection()).await.unwrap();

    assert_eq!(
        test::call_service(&app, me(Some(&token))).await.status(),
        401
    );
    assert_eq!(
        test::call_service(&app, login("alice", common::PASSWORD))
            .await
            .status(),
        401
    );
}

#[actix_web::test]
async fn repeated_failures_lock_the_account_for_a_while() {
    let repo = common::repo().await;
    common::create_user(&repo, "alice", Role::User).await;
    let app = common::app(repo).await;
    for _ in 0..shelf_http::throttle::PER_ACCOUNT {
        let resp = test::call_service(&app, login("alice", "wrong password")).await;
        assert_eq!(resp.status(), 401);
    }
    // Even the right password is refused now, before any password check.
    let resp = test::call_service(&app, login("alice", common::PASSWORD)).await;
    assert_eq!(resp.status(), 429);
    let retry: u64 = resp
        .headers()
        .get("retry-after")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(retry > 0 && retry <= 15 * 60, "{retry}");
}
