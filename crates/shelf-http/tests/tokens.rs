//! Shelf visibility and read tokens, end to end through the repository
//! routes.

mod common;

use std::sync::Arc;

use actix_web::http::Method;
use actix_web::test;
use base64::Engine;
use chrono::Utc;
use serde_json::{Value, json};
use shelf_core::model::{Role, ShelfFormat};
use shelf_core::repository::ShelfRepository;

fn req(method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> actix_http::Request {
    let mut r = test::TestRequest::default().method(method).uri(uri);
    if let Some(token) = token {
        r = r.insert_header(("Authorization", format!("Bearer {token}")));
    }
    if let Some(body) = body {
        r = r.set_json(body);
    }
    r.to_request()
}

fn basic(uri: &str, password: &str) -> actix_http::Request {
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("apt:{password}"));
    test::TestRequest::get()
        .uri(uri)
        .insert_header(("Authorization", format!("Basic {encoded}")))
        .to_request()
}

#[actix_web::test]
async fn private_shelves_are_read_with_tokens_until_revoked() {
    let repo = common::repo().await;
    shelf_sync::Publisher::new(Arc::new(repo.clone()), common::test_key().signer)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let viewer = common::create_user(&repo, "viewer", Role::User).await;
    let (admin, viewer) = (common::token(&admin), common::token(&viewer));
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let app = common::app(repo.clone()).await;
    let in_release = "/apt/dists/stable/InRelease";
    let visibility = format!("/api/v1/shelves/{}/visibility", apt.id);

    // Only shelf or instance admins change the visibility.
    let resp = test::call_service(
        &app,
        req(
            Method::PUT,
            &visibility,
            Some(&viewer),
            Some(json!({"visibility": "private"})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 403);
    let resp = test::call_service(
        &app,
        req(
            Method::PUT,
            &visibility,
            Some(&admin),
            Some(json!({"visibility": "secret"})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 400);
    let resp = test::call_service(
        &app,
        req(
            Method::PUT,
            &visibility,
            Some(&admin),
            Some(json!({"visibility": "private"})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["visibility"], "private");
    assert_eq!(
        test::call_service(&app, req(Method::GET, in_release, None, None))
            .await
            .status(),
        401
    );

    // A token: shown once, then listed without its secret.
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/read-tokens",
            Some(&admin),
            Some(json!({"name": "ci", "expiresInDays": 30})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    let secret = created["secret"].as_str().unwrap().to_owned();
    assert!(secret.starts_with("fsr_"));
    assert!(created["expiresAt"].is_string());
    let resp = test::call_service(
        &app,
        req(Method::GET, "/api/v1/read-tokens", Some(&admin), None),
    )
    .await;
    let listed: Value = test::read_body_json(resp).await;
    assert_eq!(listed[0]["name"], "ci");
    assert_eq!(listed[0]["active"], true);
    assert!(listed[0].get("secret").is_none());
    assert!(listed[0]["lastUsedAt"].is_null());

    // Basic credentials: the token is the password, any user name.
    assert_eq!(
        test::call_service(&app, basic(in_release, &secret))
            .await
            .status(),
        200
    );
    assert_eq!(
        test::call_service(&app, basic(in_release, "fsr_wrong"))
            .await
            .status(),
        401
    );
    let resp = test::call_service(
        &app,
        req(Method::GET, "/api/v1/read-tokens", Some(&admin), None),
    )
    .await;
    let listed: Value = test::read_body_json(resp).await;
    assert!(listed[0]["lastUsedAt"].is_string());

    // Revoked: access is gone at once.
    let id = created["id"].as_str().unwrap();
    let resp = test::call_service(
        &app,
        req(
            Method::DELETE,
            &format!("/api/v1/read-tokens/{id}"),
            Some(&admin),
            None,
        ),
    )
    .await;
    assert_eq!(resp.status(), 204);
    assert_eq!(
        test::call_service(&app, basic(in_release, &secret))
            .await
            .status(),
        401
    );

    // Public again: anonymous clients read it.
    test::call_service(
        &app,
        req(
            Method::PUT,
            &visibility,
            Some(&admin),
            Some(json!({"visibility": "public"})),
        ),
    )
    .await;
    assert_eq!(
        test::call_service(&app, req(Method::GET, in_release, None, None))
            .await
            .status(),
        200
    );
}

#[actix_web::test]
async fn token_requests_are_validated_and_restricted() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let viewer = common::create_user(&repo, "viewer", Role::User).await;
    let (admin, viewer) = (common::token(&admin), common::token(&viewer));
    let app = common::app(repo).await;

    for body in [
        json!({"name": " "}),
        json!({"name": "x", "expiresInDays": 0}),
        json!({"name": "x", "expiresInDays": 99999}),
    ] {
        let resp = test::call_service(
            &app,
            req(
                Method::POST,
                "/api/v1/read-tokens",
                Some(&admin),
                Some(body.clone()),
            ),
        )
        .await;
        assert_eq!(resp.status(), 400, "{body}");
    }
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/read-tokens",
            Some(&viewer),
            Some(json!({"name": "x"})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 403);
    assert_eq!(
        test::call_service(&app, req(Method::GET, "/api/v1/read-tokens", None, None))
            .await
            .status(),
        401
    );
    let missing = format!("/api/v1/read-tokens/{}", uuid::Uuid::now_v7());
    assert_eq!(
        test::call_service(&app, req(Method::DELETE, &missing, Some(&admin), None))
            .await
            .status(),
        404
    );
}

#[actix_web::test]
async fn tokens_of_a_disabled_account_stop_working() {
    use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait, IntoActiveModel};

    let repo = common::repo().await;
    shelf_sync::Publisher::new(Arc::new(repo.clone()), common::test_key().signer)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let maintainer = common::create_user(&repo, "ops", Role::Admin).await;
    let session = common::token(&maintainer);
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let app = common::app(repo.clone()).await;
    test::call_service(
        &app,
        req(
            Method::PUT,
            &format!("/api/v1/shelves/{}/visibility", apt.id),
            Some(&session),
            Some(json!({"visibility": "private"})),
        ),
    )
    .await;
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/read-tokens",
            Some(&session),
            Some(json!({"name": "ci"})),
        ),
    )
    .await;
    let secret = test::read_body_json::<Value, _>(resp).await["secret"]
        .as_str()
        .unwrap()
        .to_owned();
    let in_release = "/apt/dists/stable/InRelease";
    assert_eq!(
        test::call_service(&app, basic(in_release, &secret))
            .await
            .status(),
        200
    );

    let mut row = shelf_persistence::entity::user::Entity::find_by_id(maintainer.id)
        .one(repo.connection())
        .await
        .unwrap()
        .unwrap()
        .into_active_model();
    row.disabled_at = Set(Some(Utc::now()));
    row.update(repo.connection()).await.unwrap();
    assert_eq!(
        test::call_service(&app, basic(in_release, &secret))
            .await
            .status(),
        401
    );
}

#[actix_web::test]
async fn a_token_limited_to_shelves_reads_those_only() {
    use shelf_core::model::Visibility;
    use shelf_core::shelf::ShelfInput;
    let repo = common::repo().await;
    let team = repo
        .create_shelf(
            ShelfFormat::Apt,
            "team",
            ShelfInput {
                name: "Team".into(),
                visibility: Visibility::Private,
                auto_include: true,
                source_ids: vec![],
            },
        )
        .await
        .unwrap();
    let default_apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    repo.set_shelf_visibility(default_apt.id, Visibility::Private)
        .await
        .unwrap();
    shelf_sync::Publisher::new(Arc::new(repo.clone()), common::test_key().signer)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let app = common::app(repo.clone()).await;

    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/read-tokens",
            Some(&admin),
            Some(json!({"name": "team-ci", "shelfIds": [team.id]})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    assert_eq!(created["shelfIds"], json!([team.id]));
    let secret = created["secret"].as_str().unwrap().to_owned();
    assert_eq!(
        test::call_service(&app, basic("/s/team/apt/dists/stable/InRelease", &secret))
            .await
            .status(),
        200
    );
    assert_eq!(
        test::call_service(&app, basic("/apt/dists/stable/InRelease", &secret))
            .await
            .status(),
        401
    );

    let list: Value = test::read_body_json(
        test::call_service(
            &app,
            req(Method::GET, "/api/v1/read-tokens", Some(&admin), None),
        )
        .await,
    )
    .await;
    assert_eq!(list[0]["shelfIds"], json!([team.id]));
    assert_eq!(list[0]["scope"], "shelves");
    // Its only shelf deleted: it reads nothing, and says so.
    {
        use shelf_core::repository::ShelfRepository;
        repo.delete_shelf(team.id).await.unwrap();
    }
    let list: Value = test::read_body_json(
        test::call_service(
            &app,
            req(Method::GET, "/api/v1/read-tokens", Some(&admin), None),
        )
        .await,
    )
    .await;
    assert_eq!(
        (list[0]["scope"].as_str(), list[0]["shelfIds"].clone()),
        (Some("none"), json!([]))
    );
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/read-tokens",
            Some(&admin),
            Some(json!({"name": "x", "shelfIds": [uuid::Uuid::now_v7()]})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 400);
}

#[actix_web::test]
async fn tokens_follow_their_creator_down() {
    use shelf_core::access::Object;
    use shelf_core::model::GrantLevel;
    use shelf_core::repository::AccessRepository;

    let repo = common::repo().await;
    shelf_sync::Publisher::new(Arc::new(repo.clone()), common::test_key().signer)
        .publish_all(Utc::now())
        .await
        .unwrap();
    let root = common::create_user(&repo, "root", Role::Admin).await;
    let ops = common::create_user(&repo, "ops", Role::User).await;
    repo.replace_user_grants(
        ops.id,
        vec![(Object::Instance, GrantLevel::Maintain)],
        root.id,
    )
    .await
    .unwrap();
    let (admin, session) = (common::token(&root), common::token(&ops));
    let [apt, rpm] = [ShelfFormat::Apt, ShelfFormat::Rpm].map(|format| {
        let repo = repo.clone();
        async move { repo.find_shelf(format, "default").await.unwrap().unwrap() }
    });
    let (apt, rpm) = (apt.await, rpm.await);
    let app = common::app(repo.clone()).await;
    for shelf in [&apt, &rpm] {
        test::call_service(
            &app,
            req(
                Method::PUT,
                &format!("/api/v1/shelves/{}/visibility", shelf.id),
                Some(&admin),
                Some(json!({"visibility": "private"})),
            ),
        )
        .await;
    }
    // Every shelf, created while ops maintains the instance.
    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/read-tokens",
            Some(&session),
            Some(json!({"name": "ci"})),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let secret = test::read_body_json::<Value, _>(resp).await["secret"]
        .as_str()
        .unwrap()
        .to_owned();
    let (apt_uri, rpm_uri) = (
        "/apt/dists/stable/InRelease",
        "/rpm/stable/repodata/repomd.xml",
    );
    let status = |uri: &'static str| {
        let req = basic(uri, &secret);
        let app = &app;
        async move { test::call_service(app, req).await.status().as_u16() }
    };
    assert_eq!((status(apt_uri).await, status(rpm_uri).await), (200, 200));

    // ops now reads the rpm shelf only: so does the token.
    let resp = test::call_service(
        &app,
        req(
            Method::PUT,
            &format!("/api/v1/users/{}/grants", ops.id),
            Some(&admin),
            Some(json!([{"object": "shelf", "id": rpm.id, "level": "read"}])),
        ),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!((status(apt_uri).await, status(rpm_uri).await), (401, 200));

    // Given the instance back, the token reads every shelf again.
    test::call_service(
        &app,
        req(
            Method::PUT,
            &format!("/api/v1/users/{}/grants", ops.id),
            Some(&admin),
            Some(json!([{"object": "instance", "level": "read"}])),
        ),
    )
    .await;
    assert_eq!((status(apt_uri).await, status(rpm_uri).await), (200, 200));
}

#[actix_web::test]
async fn maintainers_see_and_revoke_their_own_tokens_only() {
    use shelf_core::access::Object;
    use shelf_core::model::GrantLevel;
    use shelf_core::repository::AccessRepository;
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let alice = common::create_user(&repo, "alice", Role::User).await;
    let bob = common::create_user(&repo, "bob", Role::User).await;
    for user in [&alice, &bob] {
        repo.replace_user_grants(
            user.id,
            vec![(Object::Instance, GrantLevel::Maintain)],
            admin.id,
        )
        .await
        .unwrap();
    }
    let (admin, alice, bob) = (
        common::token(&admin),
        common::token(&alice),
        common::token(&bob),
    );
    let app = common::app(repo).await;
    let mut ids = Vec::new();
    for token in [&alice, &bob] {
        let resp = test::call_service(
            &app,
            req(
                Method::POST,
                "/api/v1/read-tokens",
                Some(token),
                Some(json!({"name": "ci"})),
            ),
        )
        .await;
        assert_eq!(resp.status(), 201);
        let body: Value = test::read_body_json(resp).await;
        ids.push(body["id"].as_str().unwrap().to_owned());
    }
    let listed = |token: &str| {
        let token = token.to_owned();
        let app = &app;
        async move {
            let resp = test::call_service(
                app,
                req(Method::GET, "/api/v1/read-tokens", Some(&token), None),
            )
            .await;
            let body: Vec<Value> = test::read_body_json(resp).await;
            body.into_iter()
                .map(|t| t["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(listed(&alice).await, [ids[0].clone()]);
    assert_eq!(listed(&admin).await.len(), 2);

    let bobs = format!("/api/v1/read-tokens/{}", ids[1]);
    let revoke = |token: &str| req(Method::DELETE, &bobs, Some(token), None);
    assert_eq!(test::call_service(&app, revoke(&alice)).await.status(), 404);
    assert_eq!(test::call_service(&app, revoke(&admin)).await.status(), 204);
    let alices = format!("/api/v1/read-tokens/{}", ids[0]);
    assert_eq!(
        test::call_service(&app, req(Method::DELETE, &alices, Some(&alice), None))
            .await
            .status(),
        204
    );
}
