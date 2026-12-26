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
    assert_eq!(user["hasPassword"], false, "someone else may know it");
    let resp = test::call_service(&app, req(Method::GET, "/api/v1/auth/me", &bob_t, None)).await;
    assert_eq!(resp.status(), 401, "linking ends the account's sessions");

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
    assert_eq!(resp.status(), 400, "no password left");
    let password =
        json!({"displayName": "Bob", "role": "user", "disabled": false, "password": "long enough"});
    let account = format!("/api/v1/users/{}", bob.id);
    let resp = test::call_service(&app, req(Method::PUT, &account, &admin_t, Some(password))).await;
    assert_eq!(resp.status(), 200);
    let resp = test::call_service(&app, req(Method::DELETE, &uri, &admin_t, None)).await;
    assert_eq!(resp.status(), 200);
    let user: Value = test::read_body_json(resp).await;
    assert_eq!(user["provider"], Value::Null);

    // Without a password, unlinking would lock the account.
    let uri = format!("/api/v1/users/{}/identity", sso.id);
    let resp = test::call_service(&app, req(Method::DELETE, &uri, &admin_t, None)).await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
async fn an_instance_admin_grant_does_not_reach_the_admin_role() {
    use shelf_core::access::Object;
    use shelf_core::model::GrantLevel;
    use shelf_core::repository::{AccessRepository, UserRepository};
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let deputy = common::create_user(&repo, "deputy", Role::User).await;
    let other = common::create_user(&repo, "other", Role::User).await;
    repo.replace_user_grants(
        deputy.id,
        vec![(Object::Instance, GrantLevel::Admin)],
        admin.id,
    )
    .await
    .unwrap();
    let (admin_t, deputy_t) = (common::token(&admin), common::token(&deputy));
    let repo_handle = repo.clone();
    let app = common::app(repo).await;
    let put = |token: &str, id: uuid::Uuid, role: &str| {
        req(
            Method::PUT,
            &format!("/api/v1/users/{id}"),
            token,
            Some(json!({"displayName": "x", "role": role, "disabled": false})),
        )
    };
    let app = &app;
    let status = |r| async move { test::call_service(app, r).await.status() };

    assert_eq!(status(put(&deputy_t, deputy.id, "admin")).await, 403);
    assert_eq!(status(put(&deputy_t, other.id, "admin")).await, 403);
    assert_eq!(status(put(&deputy_t, admin.id, "admin")).await, 403);
    let create = json!({"username": "boss", "password": "long enough", "role": "admin"});
    assert_eq!(
        status(req(Method::POST, "/api/v1/users", &deputy_t, Some(create))).await,
        403
    );
    for target in [admin.id, deputy.id, other.id] {
        let uri = format!("/api/v1/users/{target}/identity");
        for provider in ["oidc", "ldap"] {
            let link = json!({"provider": provider, "subject": "alice"});
            assert_eq!(
                status(req(Method::PUT, &uri, &deputy_t, Some(link))).await,
                403,
                "{provider} link"
            );
        }
        assert_eq!(
            status(req(Method::DELETE, &uri, &deputy_t, None)).await,
            403
        );
    }
    let rule = json!({"provider": "oidc", "group": "g", "role": "admin"});
    assert_eq!(
        status(req(
            Method::POST,
            "/api/v1/group-rules",
            &deputy_t,
            Some(rule.clone())
        ))
        .await,
        403
    );

    // A password on an account from a provider: its rules may promote it.
    let linked = repo_handle
        .create_external_user(shelf_core::user::NewExternalUser {
            username: "sso".into(),
            display_name: "SSO".into(),
            role: Role::User,
            identity: shelf_core::user::ExternalIdentity {
                provider: "oidc".into(),
                subject: "sso".into(),
            },
        })
        .await
        .unwrap();
    let with_password = |token: &str| {
        req(
            Method::PUT,
            &format!("/api/v1/users/{}", linked.id),
            token,
            Some(
                json!({"displayName": "SSO", "role": "user", "disabled": false, "password": "long enough"}),
            ),
        )
    };
    assert_eq!(status(with_password(&deputy_t)).await, 403);
    assert_eq!(status(with_password(&admin_t)).await, 200);
    let local = req(
        Method::PUT,
        &format!("/api/v1/users/{}", other.id),
        &deputy_t,
        Some(
            json!({"displayName": "x", "role": "user", "disabled": false, "password": "long enough"}),
        ),
    );
    assert_eq!(
        status(local).await,
        200,
        "a local account stays theirs to manage"
    );

    // Unpinning a role pinned by an administrator would let provider rules
    // give the admin role.
    let pin = |token: &str, pinned: bool| {
        req(
            Method::PUT,
            &format!("/api/v1/users/{}", other.id),
            token,
            Some(
                json!({"displayName": "x", "role": "user", "disabled": false, "rolePinned": pinned}),
            ),
        )
    };
    assert_eq!(status(pin(&admin_t, true)).await, 200);
    assert_eq!(status(pin(&deputy_t, false)).await, 403);
    assert_eq!(status(pin(&deputy_t, true)).await, 200, "unchanged");

    // Ordinary accounts stay theirs to manage, and administrators keep it all.
    assert_eq!(status(put(&deputy_t, other.id, "user")).await, 200);
    assert_eq!(status(put(&admin_t, other.id, "admin")).await, 200);
    let resp = test::call_service(
        app,
        req(Method::POST, "/api/v1/group-rules", &admin_t, Some(rule)),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let rule: Value = test::read_body_json(resp).await;
    let uri = format!("/api/v1/group-rules/{}", rule["id"].as_str().unwrap());
    assert_eq!(
        status(req(Method::DELETE, &uri, &deputy_t, None)).await,
        403
    );
    assert_eq!(status(req(Method::DELETE, &uri, &admin_t, None)).await, 204);
}

#[actix_web::test]
async fn linking_one_s_own_identity_opens_a_new_session() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let old = common::token(&admin);
    let app = common::app(repo).await;
    let uri = format!("/api/v1/users/{}/identity", admin.id);
    let mut token = old.clone();
    for (method, body) in [
        (
            Method::PUT,
            Some(json!({"provider": "oidc", "subject": "me"})),
        ),
        (Method::DELETE, None),
    ] {
        let resp = test::call_service(&app, req(method, &uri, &token, body)).await;
        assert_eq!(resp.status(), 200);
        let cookie = resp
            .response()
            .cookies()
            .find(|c| c.name() == "forgeshelf_session")
            .expect("a new session")
            .value()
            .to_owned();
        let me = |t: &str| req(Method::GET, "/api/v1/auth/me", t, None);
        assert_eq!(test::call_service(&app, me(&token)).await.status(), 401);
        assert_eq!(test::call_service(&app, me(&cookie)).await.status(), 200);
        token = cookie;
    }
}
