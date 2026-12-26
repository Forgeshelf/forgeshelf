//! API tokens (`fsa_…`): authentication, scope, intersection with the
//! creator's grants, no escalation, lifecycle.

mod common;

use actix_web::dev::{Service, ServiceResponse};
use actix_web::http::Method;
use actix_web::test;
use chrono::{Duration, Utc};
use serde_json::{Value, json};
use shelf_core::api_token::{ApiScope, NewApiToken};
use shelf_core::model::{GrantLevel, Role};
use shelf_core::repository::ApiTokenRepository;

fn req(method: Method, uri: &str, bearer: &str, body: Option<Value>) -> actix_http::Request {
    let mut r = test::TestRequest::default()
        .method(method)
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {bearer}")));
    if let Some(body) = body {
        r = r.set_json(body);
    }
    r.to_request()
}

async fn status<S>(app: &S, method: Method, uri: &str, bearer: &str, body: Option<Value>) -> u16
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    test::call_service(app, req(method, uri, bearer, body))
        .await
        .status()
        .as_u16()
}

/// A token created over the API by the holder of `session`; its secret.
async fn create<S>(app: &S, session: &str, scopes: Value) -> String
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let resp = test::call_service(
        app,
        req(
            Method::POST,
            "/api/v1/api-tokens",
            session,
            Some(json!({"name": "ci-ansible", "scopes": scopes})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let body: Value = test::read_body_json(resp).await;
    body["secret"].as_str().unwrap().to_owned()
}

fn source(repo: &str) -> Value {
    json!({"owner": "cli", "repo": repo, "formats": ["deb"]})
}

/// A new source; its id.
async fn new_source<S>(app: &S, bearer: &str, repo: &str) -> String
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let resp = test::call_service(
        app,
        req(Method::POST, "/api/v1/sources", bearer, Some(source(repo))),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let body: Value = test::read_body_json(resp).await;
    body["id"].as_str().unwrap().to_owned()
}

#[actix_web::test]
async fn tokens_authenticate_until_revoked_and_are_stored_hashed() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;

    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/api-tokens",
            &admin,
            Some(json!({
                "name": "ci-ansible",
                "scopes": [{"object": "instance", "level": "maintain"}],
                "expiresAt": (Utc::now() + Duration::days(30)).to_rfc3339(),
            })),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    let secret = created["secret"].as_str().unwrap().to_owned();
    assert!(secret.starts_with("fsa_") && secret.len() == 47);
    assert_eq!(
        created["scopes"],
        json!([{"object": "instance", "level": "maintain"}])
    );
    assert_eq!(created["createdBy"]["username"], "admin");

    // Only the hash is stored, and the list never shows the secret.
    let stored = repo
        .find_api_token_by_hash(&shelf_http::tokens::hash(&secret))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.name, "ci-ansible");
    let resp = test::call_service(&app, req(Method::GET, "/api/v1/api-tokens", &admin, None)).await;
    let listed: Value = test::read_body_json(resp).await;
    assert_eq!(listed[0]["id"], created["id"]);
    assert!(listed[0].get("secret").is_none());
    assert!(listed[0]["lastUsedAt"].is_null());
    assert!(!listed.to_string().contains(&secret));

    // Maintain on the instance: create, update and delete sources.
    assert_eq!(
        status(&app, Method::GET, "/api/v1/sources", &secret, None).await,
        200
    );
    let id = new_source(&app, &secret, "cli").await;
    let one = format!("/api/v1/sources/{id}");
    assert_eq!(
        status(&app, Method::PUT, &one, &secret, Some(source("cli"))).await,
        200
    );
    assert_eq!(status(&app, Method::DELETE, &one, &secret, None).await, 204);
    let used = repo.find_api_token(stored.id).await.unwrap().unwrap();
    assert!(used.last_used_at.is_some());

    // Revoked: 401 from then on.
    let revoke = format!("/api/v1/api-tokens/{}", stored.id);
    assert_eq!(
        status(&app, Method::DELETE, &revoke, &admin, None).await,
        204
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/sources", &secret, None).await,
        401
    );
    let resp = test::call_service(&app, req(Method::GET, "/api/v1/api-tokens", &admin, None)).await;
    let listed: Value = test::read_body_json(resp).await;
    assert!(listed[0]["revokedAt"].is_string());
    assert_eq!(listed[0]["active"], false);

    // Unknown and expired: 401 too.
    assert_eq!(
        status(&app, Method::GET, "/api/v1/sources", "fsa_unknown", None).await,
        401
    );
    let expired = shelf_http::tokens::generate_api();
    repo.create_api_token(NewApiToken {
        name: "old".into(),
        created_by: stored.created_by,
        token_hash: shelf_http::tokens::hash(&expired),
        scopes: vec![ApiScope {
            object: shelf_core::access::Object::Instance,
            level: GrantLevel::Read,
        }],
        expires_at: Some(Utc::now() - Duration::seconds(1)),
    })
    .await
    .unwrap();
    assert_eq!(
        status(&app, Method::GET, "/api/v1/sources", &expired, None).await,
        401
    );
}

#[actix_web::test]
async fn the_scope_limits_every_token_even_an_admins() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let (a, b) = (
        new_source(&app, &admin, "a").await,
        new_source(&app, &admin, "b").await,
    );

    // Read on the instance: no write, though its creator is an admin.
    let read = create(
        &app,
        &admin,
        json!([{"object": "instance", "level": "read"}]),
    )
    .await;
    assert_eq!(
        status(&app, Method::GET, "/api/v1/sources", &read, None).await,
        200
    );
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/sources",
            &read,
            Some(source("c"))
        )
        .await,
        403
    );
    let on_a = format!("/api/v1/sources/{a}");
    assert_eq!(status(&app, Method::DELETE, &on_a, &read, None).await, 403);

    // Maintain on one source: that source only.
    let one = create(
        &app,
        &admin,
        json!([{"object": "source", "id": a, "level": "maintain"}]),
    )
    .await;
    assert_eq!(
        status(&app, Method::PUT, &on_a, &one, Some(source("a"))).await,
        200
    );
    let on_b = format!("/api/v1/sources/{b}");
    assert_eq!(
        status(&app, Method::PUT, &on_b, &one, Some(source("b"))).await,
        403
    );
    // The list holds what the scope reads: that source.
    let resp = test::call_service(&app, req(Method::GET, "/api/v1/sources", &one, None)).await;
    assert_eq!(resp.status(), 200);
    let listed: Value = test::read_body_json(resp).await;
    let ids: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [a.as_str()]);
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/sources",
            &one,
            Some(source("c"))
        )
        .await,
        403
    );
}

#[actix_web::test]
async fn tokens_follow_their_creators_grants_and_account() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let ops = common::create_user(&repo, "ops", Role::User).await;
    let ops_session = common::token(&ops);
    let app = common::app(repo.clone()).await;
    let grants = format!("/api/v1/users/{}/grants", ops.id);
    let maintain = json!([{"object": "instance", "level": "maintain"}]);

    // Beyond the creator's grants: refused.
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/api-tokens",
            &ops_session,
            Some(json!({"name": "ci", "scopes": maintain})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 403);

    assert_eq!(
        status(&app, Method::PUT, &grants, &admin, Some(maintain.clone())).await,
        200
    );
    let token = create(&app, &ops_session, maintain.clone()).await;
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/sources",
            &token,
            Some(source("a"))
        )
        .await,
        201
    );

    // The creator loses the grant, then gets it back: so does the token.
    assert_eq!(
        status(&app, Method::PUT, &grants, &admin, Some(json!([]))).await,
        200
    );
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/sources",
            &token,
            Some(source("b"))
        )
        .await,
        403
    );
    assert_eq!(
        status(&app, Method::PUT, &grants, &admin, Some(maintain.clone())).await,
        200
    );
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/sources",
            &token,
            Some(source("b"))
        )
        .await,
        201
    );

    // A disabled account: its tokens stop working, and work again after.
    let account = format!("/api/v1/users/{}", ops.id);
    let update =
        |disabled: bool| Some(json!({"displayName": "ops", "role": "user", "disabled": disabled}));
    assert_eq!(
        status(&app, Method::PUT, &account, &admin, update(true)).await,
        200
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/sources", &token, None).await,
        401
    );
    assert_eq!(
        status(&app, Method::PUT, &account, &admin, update(false)).await,
        200
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/sources", &token, None).await,
        200
    );
}

#[actix_web::test]
async fn tokens_never_manage_tokens_accounts_or_grants() {
    let repo = common::repo().await;
    let admin_user = common::create_user(&repo, "admin", Role::Admin).await;
    let admin = common::token(&admin_user);
    let app = common::app(repo.clone()).await;
    let maintain = create(
        &app,
        &admin,
        json!([{"object": "instance", "level": "maintain"}]),
    )
    .await;
    let scopes = json!({"name": "x", "scopes": [{"object": "instance", "level": "read"}]});
    let grants = format!("/api/v1/users/{}/grants", admin_user.id);

    for (method, uri, body) in [
        (Method::GET, "/api/v1/api-tokens", None),
        (Method::POST, "/api/v1/api-tokens", Some(scopes.clone())),
        (Method::GET, "/api/v1/read-tokens", None),
        (
            Method::POST,
            "/api/v1/read-tokens",
            Some(json!({"name": "x"})),
        ),
        (Method::GET, "/api/v1/users", None),
        (Method::PUT, grants.as_str(), Some(json!([]))),
        (Method::GET, "/api/v1/group-rules", None),
    ] {
        assert_eq!(
            status(&app, method.clone(), uri, &maintain, body).await,
            403,
            "{method} {uri}"
        );
    }

    // Admin of the instance, explicitly: manages, but mints no token.
    let root = create(
        &app,
        &admin,
        json!([{"object": "instance", "level": "admin"}]),
    )
    .await;
    assert_eq!(
        status(&app, Method::GET, "/api/v1/api-tokens", &root, None).await,
        200
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/users", &root, None).await,
        200
    );
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/api-tokens",
            &root,
            Some(scopes)
        )
        .await,
        403
    );
    // Nor turns itself into a session.
    assert_eq!(
        status(&app, Method::GET, "/api/v1/auth/session", &root, None).await,
        401
    );
}

#[actix_web::test]
async fn creation_checks_the_request_and_revocation_its_owner() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let (alice_user, bob_user) = (
        common::create_user(&repo, "alice", Role::User).await,
        common::create_user(&repo, "bob", Role::User).await,
    );
    let (alice, bob) = (common::token(&alice_user), common::token(&bob_user));
    let app = common::app(repo.clone()).await;

    let bad = |body: Value| req(Method::POST, "/api/v1/api-tokens", &admin, Some(body));
    for body in [
        json!({"name": " ", "scopes": [{"object": "instance", "level": "read"}]}),
        json!({"name": "x", "scopes": []}),
        json!({"name": "x", "scopes": [{"object": "planet", "level": "read"}]}),
        json!({"name": "x", "scopes": [{"object": "instance", "level": "god"}]}),
        json!({"name": "x", "scopes": [{"object": "instance", "id": uuid::Uuid::now_v7(), "level": "read"}]}),
        json!({"name": "x", "scopes": [{"object": "source", "level": "read"}]}),
        json!({"name": "x", "scopes": [{"object": "source", "id": uuid::Uuid::now_v7(), "level": "read"}]}),
        json!({"name": "x", "scopes": [{"object": "instance", "level": "read"}],
               "expiresAt": (Utc::now() - Duration::hours(1)).to_rfc3339()}),
    ] {
        let resp = test::call_service(&app, bad(body.clone())).await;
        assert_eq!(resp.status(), 400, "{body}");
    }

    // Each sees their own tokens; the admin sees every one, with its creator.
    let read = json!([{"object": "instance", "level": "read"}]);
    for user in [&alice_user, &bob_user] {
        let grants = format!("/api/v1/users/{}/grants", user.id);
        assert_eq!(
            status(&app, Method::PUT, &grants, &admin, Some(read.clone())).await,
            200
        );
    }
    create(&app, &alice, read.clone()).await;
    create(&app, &bob, read).await;
    let list = |bearer: &str| req(Method::GET, "/api/v1/api-tokens", bearer, None);
    let mine: Value = test::read_body_json(test::call_service(&app, list(&alice)).await).await;
    assert_eq!(mine.as_array().unwrap().len(), 1);
    assert_eq!(mine[0]["createdBy"]["username"], "alice");
    let all: Value = test::read_body_json(test::call_service(&app, list(&admin)).await).await;
    assert_eq!(all.as_array().unwrap().len(), 2);
    let alices = mine[0]["id"].as_str().unwrap();

    // Bob cannot revoke Alice's token, nor learn it exists; the admin can.
    let revoke = format!("/api/v1/api-tokens/{alices}");
    assert_eq!(status(&app, Method::DELETE, &revoke, &bob, None).await, 404);
    assert_eq!(
        status(&app, Method::DELETE, &revoke, &admin, None).await,
        204
    );
}

#[actix_web::test]
async fn wrong_tokens_slow_their_address_but_lock_nothing_else() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let valid = create(
        &app,
        &admin,
        json!([{"object": "instance", "level": "read"}]),
    )
    .await;
    for _ in 0..shelf_http::throttle::PER_ADDRESS {
        assert_eq!(
            status(&app, Method::GET, "/api/v1/sources", "fsa_wrong", None).await,
            401
        );
    }
    assert_eq!(
        status(&app, Method::GET, "/api/v1/sources", "fsa_wrong", None).await,
        429
    );
    // A valid token from the same address still gets through.
    assert_eq!(
        status(&app, Method::GET, "/api/v1/sources", &valid, None).await,
        200
    );
    // Nor are the account or sign-in from that address locked.
    let login = test::TestRequest::post()
        .uri("/api/v1/auth/login")
        .set_json(json!({"username": "admin", "password": common::PASSWORD}))
        .to_request();
    assert_eq!(test::call_service(&app, login).await.status(), 200);
}

#[actix_web::test]
async fn an_admin_token_gets_no_lasting_credential() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let ops = common::create_user(&repo, "ops", Role::User).await;
    let app = common::app(repo.clone()).await;
    let root = create(
        &app,
        &admin,
        json!([{"object": "instance", "level": "admin"}]),
    )
    .await;
    let account = format!("/api/v1/users/{}", ops.id);

    for (method, uri, body) in [
        // A read token would outlive the API token.
        (
            Method::POST,
            "/api/v1/read-tokens".to_owned(),
            json!({"name": "x"}),
        ),
        // A password or an identity opens a session.
        (
            Method::POST,
            "/api/v1/users".to_owned(),
            json!({"username": "eve", "password": "a long enough password", "role": "admin"}),
        ),
        (
            Method::PUT,
            account.clone(),
            json!({"displayName": "ops", "role": "user", "disabled": false, "password": "a long enough password"}),
        ),
        (
            Method::PUT,
            format!("{account}/identity"),
            json!({"provider": "oidc", "subject": "eve"}),
        ),
    ] {
        assert_eq!(
            status(&app, method.clone(), &uri, &root, Some(body)).await,
            403,
            "{method} {uri}"
        );
    }
    // What leaves no credential stays possible with that scope.
    assert_eq!(
        status(
            &app,
            Method::PUT,
            &account,
            &root,
            Some(json!({"displayName": "Ops", "role": "user", "disabled": false}))
        )
        .await,
        200
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/read-tokens", &root, None).await,
        200
    );
}

#[actix_web::test]
async fn tokens_come_as_a_bearer_only() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let secret = create(
        &app,
        &admin,
        json!([{"object": "instance", "level": "read"}]),
    )
    .await;
    let cookie = test::TestRequest::get()
        .uri("/api/v1/sources")
        .cookie(actix_web::cookie::Cookie::new(
            shelf_http::auth::SESSION_COOKIE,
            secret.clone(),
        ))
        .to_request();
    assert_eq!(test::call_service(&app, cookie).await.status(), 401);
}

#[actix_web::test]
async fn expiry_is_a_date_or_a_number_of_days() {
    let repo = common::repo().await;
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;
    let scopes = json!([{"object": "instance", "level": "read"}]);
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/api-tokens",
            &admin,
            Some(json!({"name": "ci", "scopes": scopes, "expiresInDays": 30})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let body: Value = test::read_body_json(resp).await;
    let at = chrono::DateTime::parse_from_rfc3339(body["expiresAt"].as_str().unwrap()).unwrap();
    let days = (at.with_timezone(&Utc) - Utc::now()).num_hours();
    assert!((29 * 24..=30 * 24).contains(&days), "{days} hours");
    let at = (Utc::now() + Duration::days(1)).to_rfc3339();
    for body in [
        json!({"name": "x", "scopes": scopes, "expiresInDays": 0}),
        json!({"name": "x", "scopes": scopes, "expiresInDays": 4_000_000_000u32}),
        json!({"name": "x", "scopes": scopes, "expiresInDays": 3, "expiresAt": at}),
    ] {
        assert_eq!(
            status(
                &app,
                Method::POST,
                "/api/v1/api-tokens",
                &admin,
                Some(body.clone())
            )
            .await,
            400,
            "{body}"
        );
    }
}
