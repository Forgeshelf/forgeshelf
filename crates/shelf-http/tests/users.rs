//! User administration: accounts and permission grants.

mod common;

use actix_web::http::Method;
use actix_web::test;
use serde_json::{Value, json};
use shelf_core::model::{Role, ShelfFormat};
use shelf_core::repository::ShelfRepository;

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

#[actix_web::test]
async fn admins_create_edit_and_disable_users() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let viewer = common::create_user(&repo, "viewer", Role::User).await;
    let (admin_t, viewer_t) = (common::token(&admin), common::token(&viewer));
    let app = common::app(repo.clone()).await;

    // Users only see the list if they are administrators.
    let resp = test::call_service(&app, req(Method::GET, "/api/v1/users", &viewer_t, None)).await;
    assert_eq!(resp.status(), 403);

    let created =
        json!({"username": "bob", "displayName": "Bob", "password": "long enough", "role": "user"});
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/users",
            &admin_t,
            Some(created.clone()),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let bob: Value = test::read_body_json(resp).await;
    assert_eq!(bob["role"], "user");
    assert!(bob.get("passwordHash").is_none(), "never the hash");
    let resp = test::call_service(
        &app,
        req(Method::POST, "/api/v1/users", &admin_t, Some(created)),
    )
    .await;
    assert_eq!(resp.status(), 409);
    for bad in [
        json!({"username": "a b", "password": "long enough", "role": "user"}),
        json!({"username": "carol", "password": "short", "role": "user"}),
        json!({"username": "carol", "password": "long enough", "role": "root"}),
    ] {
        let resp = test::call_service(
            &app,
            req(Method::POST, "/api/v1/users", &admin_t, Some(bad)),
        )
        .await;
        assert_eq!(resp.status(), 400);
    }

    // New password: the old one stops working, the new one logs in.
    let bob_id = bob["id"].as_str().unwrap();
    let uri = format!("/api/v1/users/{bob_id}");
    let resp = test::call_service(
        &app,
        req(Method::PUT, &uri, &admin_t, Some(json!({"displayName": "Bobby", "role": "user", "disabled": false, "password": "another one"}))),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let login = |password: &str| {
        test::TestRequest::post()
            .uri("/api/v1/auth/login")
            .set_json(json!({"username": "bob", "password": password}))
            .to_request()
    };
    assert_eq!(
        test::call_service(&app, login("long enough"))
            .await
            .status(),
        401
    );
    assert_eq!(
        test::call_service(&app, login("another one"))
            .await
            .status(),
        200
    );

    // Disabled: no more login, kept in the list.
    let resp = test::call_service(
        &app,
        req(
            Method::PUT,
            &uri,
            &admin_t,
            Some(json!({"displayName": "Bobby", "role": "user", "disabled": true})),
        ),
    )
    .await;
    let bob: Value = test::read_body_json(resp).await;
    assert!(bob["disabledAt"].is_string());
    assert_eq!(
        test::call_service(&app, login("another one"))
            .await
            .status(),
        401
    );
    let resp = test::call_service(&app, req(Method::GET, "/api/v1/users", &admin_t, None)).await;
    let users: Value = test::read_body_json(resp).await;
    assert_eq!(users.as_array().unwrap().len(), 3);
}

#[actix_web::test]
async fn the_last_administrator_stays() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let other = common::create_user(&repo, "other", Role::Admin).await;
    let token = common::token(&admin);
    let app = common::app(repo.clone()).await;

    // Not on oneself.
    let me = format!("/api/v1/users/{}", admin.id);
    let demote = json!({"displayName": "x", "role": "user", "disabled": false});
    let resp = test::call_service(&app, req(Method::PUT, &me, &token, Some(demote.clone()))).await;
    assert_eq!(resp.status(), 400);
    // Another administrator, while one remains: fine.
    let them = format!("/api/v1/users/{}", other.id);
    let resp = test::call_service(&app, req(Method::PUT, &them, &token, Some(demote))).await;
    assert_eq!(resp.status(), 200);
}

#[actix_web::test]
async fn grants_are_replaced_and_apply_at_once() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let viewer = common::create_user(&repo, "viewer", Role::User).await;
    let (admin_t, viewer_t) = (common::token(&admin), common::token(&viewer));
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let app = common::app(repo.clone()).await;
    let grants = format!("/api/v1/users/{}/grants", viewer.id);

    // Instance maintainer: may list read tokens.
    let resp = test::call_service(
        &app,
        req(Method::GET, "/api/v1/read-tokens", &viewer_t, None),
    )
    .await;
    assert_eq!(resp.status(), 403);
    let body = json!([
        {"object": "instance", "level": "maintain"},
        {"object": "shelf", "id": apt.id, "level": "read"},
        {"object": "shelf", "id": apt.id, "level": "admin"},
    ]);
    let resp = test::call_service(&app, req(Method::PUT, &grants, &admin_t, Some(body))).await;
    assert_eq!(resp.status(), 200);
    let user: Value = test::read_body_json(resp).await;
    let mut got: Vec<String> = user["grants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            format!(
                "{}:{}",
                g["object"].as_str().unwrap(),
                g["level"].as_str().unwrap()
            )
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        ["instance:maintain", "shelf:admin"],
        "highest level per object"
    );
    let resp = test::call_service(
        &app,
        req(Method::GET, "/api/v1/read-tokens", &viewer_t, None),
    )
    .await;
    assert_eq!(resp.status(), 200);

    // Replaced by nothing: access goes.
    let resp = test::call_service(&app, req(Method::PUT, &grants, &admin_t, Some(json!([])))).await;
    assert_eq!(resp.status(), 200);
    let resp = test::call_service(
        &app,
        req(Method::GET, "/api/v1/read-tokens", &viewer_t, None),
    )
    .await;
    assert_eq!(resp.status(), 403);

    for bad in [
        json!([{"object": "shelf", "level": "read"}]),
        json!([{"object": "source", "id": uuid::Uuid::now_v7(), "level": "read"}]),
        json!([{"object": "instance", "level": "owner"}]),
    ] {
        let resp = test::call_service(&app, req(Method::PUT, &grants, &admin_t, Some(bad))).await;
        assert_eq!(resp.status(), 400);
    }
    // Viewers cannot grant themselves anything.
    let resp =
        test::call_service(&app, req(Method::PUT, &grants, &viewer_t, Some(json!([])))).await;
    assert_eq!(resp.status(), 403);
}

#[actix_web::test]
async fn administrators_link_and_unlink_external_identities() {
    use shelf_core::repository::UserRepository;
    use shelf_core::user::{ExternalIdentity, NewExternalUser};
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let bob = common::create_user(&repo, "bob", Role::User).await;
    let sso = repo
        .create_external_user(NewExternalUser {
            username: "sso".into(),
            display_name: "SSO".into(),
            role: Role::User,
            identity: ExternalIdentity {
                provider: "oidc".into(),
                subject: "taken".into(),
            },
        })
        .await
        .unwrap();
    let (admin_t, bob_t) = (common::token(&admin), common::token(&bob));
    let app = common::app(repo.clone()).await;
    let uri = format!("/api/v1/users/{}/identity", bob.id);
    let link = |subject: &str| json!({"provider": "oidc", "subject": subject});

    let resp = test::call_service(&app, req(Method::PUT, &uri, &bob_t, Some(link("s1")))).await;
    assert_eq!(resp.status(), 403);
    let resp = test::call_service(&app, req(Method::PUT, &uri, &admin_t, Some(link(" s1 ")))).await;
    assert_eq!(resp.status(), 200);
    let user: Value = test::read_body_json(resp).await;
    assert_eq!(
        (user["provider"].as_str(), user["externalSubject"].as_str()),
        (Some("oidc"), Some("s1"))
    );
    assert_eq!(user["hasPassword"], true);

    for (body, status) in [
        (link("taken"), 409),
        (link(""), 400),
        (json!({"provider": "saml", "subject": "x"}), 400),
    ] {
        let resp =
            test::call_service(&app, req(Method::PUT, &uri, &admin_t, Some(body.clone()))).await;
        assert_eq!(resp.status(), status, "{body}");
    }

    let resp = test::call_service(&app, req(Method::DELETE, &uri, &admin_t, None)).await;
    assert_eq!(resp.status(), 200);
    let user: Value = test::read_body_json(resp).await;
    assert_eq!(user["provider"], Value::Null);

    // Without a password, unlinking would lock the account.
    let uri = format!("/api/v1/users/{}/identity", sso.id);
    let resp = test::call_service(&app, req(Method::DELETE, &uri, &admin_t, None)).await;
    assert_eq!(resp.status(), 400);
}
