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

fn login_from(username: &str, password: &str, address: &str) -> actix_http::Request {
    test::TestRequest::post()
        .uri("/api/v1/auth/login")
        .peer_addr(format!("{address}:40000").parse().unwrap())
        .set_json(json!({ "username": username, "password": password }))
        .to_request()
}

/// The session cookie set by a login response.
fn session_cookie(resp: &actix_web::dev::ServiceResponse) -> actix_web::cookie::Cookie<'static> {
    resp.response()
        .cookies()
        .find(|c| c.name() == "forgeshelf_session")
        .expect("session cookie")
        .into_owned()
}

fn me(token: Option<&str>) -> actix_http::Request {
    let mut req = test::TestRequest::get().uri("/api/v1/auth/me");
    if let Some(token) = token {
        req = req.insert_header(("Authorization", format!("Bearer {token}")));
    }
    req.to_request()
}

#[actix_web::test]
async fn login_sets_an_http_only_session_cookie_that_opens_me() {
    let repo = common::repo().await;
    common::create_user(&repo, "alice", Role::Admin).await;
    let app = common::app(repo).await;

    let resp = test::call_service(&app, login("alice", common::PASSWORD)).await;
    assert_eq!(resp.status(), 200);
    let cookie = session_cookie(&resp);
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(
        cookie.same_site(),
        Some(actix_web::cookie::SameSite::Strict)
    );
    assert_eq!(cookie.path(), Some("/api"));
    // Plain HTTP and no https public URL: not Secure.
    assert_ne!(cookie.secure(), Some(true));
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["user"]["username"], "alice");
    assert_eq!(body["user"]["role"], "admin");
    assert!(body["user"].get("passwordHash").is_none());
    assert!(body.get("token").is_none(), "scripts never see the session");
    assert_eq!(body["user"]["permissions"]["instance"], "admin");

    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/v1/auth/me")
            .cookie(cookie)
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["username"], "alice");
}

#[actix_web::test]
async fn cookie_sessions_need_the_csrf_header_to_change_anything() {
    let repo = common::repo().await;
    common::create_user(&repo, "alice", Role::Admin).await;
    let app = common::app(repo).await;
    let cookie = session_cookie(&test::call_service(&app, login("alice", common::PASSWORD)).await);
    let create = |csrf: bool| {
        let mut r = test::TestRequest::post()
            .uri("/api/v1/read-tokens")
            .cookie(cookie.clone())
            .set_json(json!({"name": "ci"}));
        if csrf {
            r = r.insert_header(("X-Forgeshelf-Csrf", "1"));
        }
        r.to_request()
    };
    // A forged cross-site form carries the cookie but not the header.
    assert_eq!(test::call_service(&app, create(false)).await.status(), 403);
    assert_eq!(test::call_service(&app, create(true)).await.status(), 201);
}

#[actix_web::test]
async fn logout_clears_the_cookie() {
    let app = common::app(common::repo().await).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/auth/logout")
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 204);
    let cookie = session_cookie(&resp);
    assert_eq!(cookie.value(), "");
    assert_eq!(
        cookie.max_age(),
        Some(actix_web::cookie::time::Duration::ZERO)
    );
}

fn update_user(token: &str, id: uuid::Uuid, body: Value) -> actix_http::Request {
    test::TestRequest::put()
        .uri(&format!("/api/v1/users/{id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_json(body)
        .to_request()
}

#[actix_web::test]
async fn logout_ends_every_session_of_the_account() {
    let repo = common::repo().await;
    common::create_user(&repo, "alice", Role::User).await;
    let app = common::app(repo).await;

    let first = session_cookie(&test::call_service(&app, login("alice", common::PASSWORD)).await);
    let second = session_cookie(&test::call_service(&app, login("alice", common::PASSWORD)).await);
    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/auth/logout")
            .cookie(first.clone())
            .insert_header(("X-Forgeshelf-Csrf", "1"))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 204);
    for cookie in [first, second] {
        assert_eq!(
            test::call_service(&app, me(Some(cookie.value())))
                .await
                .status(),
            401
        );
    }
    let again = session_cookie(&test::call_service(&app, login("alice", common::PASSWORD)).await);
    assert_eq!(
        test::call_service(&app, me(Some(again.value())))
            .await
            .status(),
        200
    );
}

#[actix_web::test]
async fn a_logout_without_the_csrf_header_ends_no_session() {
    let repo = common::repo().await;
    common::create_user(&repo, "alice", Role::User).await;
    let app = common::app(repo).await;

    let cookie = session_cookie(&test::call_service(&app, login("alice", common::PASSWORD)).await);
    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/auth/logout")
            .cookie(cookie.clone())
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 204);
    assert_eq!(
        test::call_service(&app, me(Some(cookie.value())))
            .await
            .status(),
        200
    );
}

#[actix_web::test]
async fn a_password_reset_or_a_disable_ends_the_sessions_for_good() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let alice = common::create_user(&repo, "alice", Role::User).await;
    let admin_token = common::token(&admin);
    let app = common::app(repo).await;
    let alice_session = || async {
        session_cookie(&test::call_service(&app, login("alice", common::PASSWORD)).await)
            .value()
            .to_owned()
    };
    let edit = |disabled: bool, password: Option<&str>| {
        let mut body = json!({ "displayName": "Alice", "role": "user", "disabled": disabled });
        if let Some(p) = password {
            body["password"] = json!(p);
        }
        update_user(&admin_token, alice.id, body)
    };

    let stolen = alice_session().await;
    assert_eq!(
        test::call_service(&app, edit(true, None)).await.status(),
        200
    );
    assert_eq!(
        test::call_service(&app, edit(false, None)).await.status(),
        200
    );
    assert_eq!(
        test::call_service(&app, me(Some(&stolen))).await.status(),
        401,
        "re-enabling the account brings back no session"
    );

    let stolen = alice_session().await;
    let resp = test::call_service(&app, edit(false, Some(common::PASSWORD))).await;
    assert_eq!(resp.status(), 200);
    assert!(
        resp.response().cookies().next().is_none(),
        "the administrator keeps their own session"
    );
    assert_eq!(
        test::call_service(&app, me(Some(&stolen))).await.status(),
        401
    );
    assert_eq!(
        test::call_service(&app, me(Some(&admin_token)))
            .await
            .status(),
        200
    );

    let kept = alice_session().await;
    let rename = update_user(
        &admin_token,
        alice.id,
        json!({ "displayName": "Alice L.", "role": "user", "disabled": false }),
    );
    assert_eq!(test::call_service(&app, rename).await.status(), 200);
    assert_eq!(
        test::call_service(&app, me(Some(&kept))).await.status(),
        200,
        "other changes keep the sessions"
    );
}

#[actix_web::test]
async fn changing_one_s_own_password_opens_a_new_session() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let app = common::app(repo).await;

    let old = session_cookie(&test::call_service(&app, login("admin", common::PASSWORD)).await);
    let resp = test::call_service(
        &app,
        update_user(
            old.value(),
            admin.id,
            json!({
                "displayName": "Admin", "role": "admin", "disabled": false,
                "password": "another password",
            }),
        ),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let new = session_cookie(&resp);
    assert_eq!(
        test::call_service(&app, me(Some(old.value())))
            .await
            .status(),
        401
    );
    assert_eq!(
        test::call_service(&app, me(Some(new.value())))
            .await
            .status(),
        200
    );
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
    let token = session_cookie(&resp).value().to_owned();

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
    for _ in 0..shelf_http::throttle::PER_ACCOUNT_ADDRESS {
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

#[actix_web::test]
async fn failures_from_other_addresses_do_not_lock_the_owner_out() {
    use shelf_http::throttle::{PER_ACCOUNT_ADDRESS, PER_ACCOUNT_MAX};
    let repo = common::repo().await;
    common::create_user(&repo, "admin", Role::Admin).await;
    let app = common::app(repo).await;
    let status = async |req| test::call_service(&app, req).await.status();

    for _ in 0..PER_ACCOUNT_ADDRESS {
        assert_eq!(
            status(login_from("admin", "wrong", "198.51.100.1")).await,
            401
        );
    }
    assert_eq!(
        status(login_from("admin", common::PASSWORD, "198.51.100.1")).await,
        429
    );
    // The owner, elsewhere, signs in with the right password.
    assert_eq!(
        status(login_from("admin", common::PASSWORD, "203.0.113.1")).await,
        200
    );

    for i in PER_ACCOUNT_ADDRESS..PER_ACCOUNT_MAX {
        let address = format!("198.51.{}.{}", 101 + i / 250, i % 250);
        assert_eq!(status(login_from("admin", "wrong", &address)).await, 401);
    }
    // Past the maximum, a new address is refused even the right password...
    assert_eq!(
        status(login_from("admin", common::PASSWORD, "203.0.113.2")).await,
        429
    );
    // ...but not the address the owner signed in from.
    assert_eq!(
        status(login_from("admin", common::PASSWORD, "203.0.113.1")).await,
        200
    );
}

#[actix_web::test]
async fn an_https_public_url_makes_the_session_cookie_secure_over_plain_http() {
    use actix_web::web;
    let repo = common::repo().await;
    common::create_user(&repo, "alice", Role::Admin).await;
    let mut settings = shelf_http::auth::AuthSettings::new(common::JWT_SECRET, 1).unwrap();
    settings.public_https = true;
    let app = test::init_service(
        actix_web::App::new()
            .app_data(web::Data::new(repo.clone()))
            .app_data(web::Data::new(settings))
            .app_data(web::Data::new(
                shelf_http::throttle::LoginThrottle::default(),
            ))
            .app_data(web::Data::new(
                shelf_http::rbac::Rbac::bootstrap(&repo).await.unwrap(),
            ))
            .configure(shelf_http::configure),
    )
    .await;
    // The proxy in front says plain HTTP.
    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/auth/login")
            .insert_header(("X-Forwarded-Proto", "http"))
            .set_json(json!({ "username": "alice", "password": common::PASSWORD }))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(session_cookie(&resp).secure(), Some(true));
    let resp = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/api/v1/auth/logout")
            .to_request(),
    )
    .await;
    assert_eq!(session_cookie(&resp).secure(), Some(true));
}

#[actix_web::test]
async fn overlong_user_names_are_refused_without_being_counted() {
    let repo = common::repo().await;
    common::create_user(&repo, "alice", Role::User).await;
    let app = common::app(repo).await;
    let long = "a".repeat(257);
    for _ in 0..=shelf_http::throttle::PER_ADDRESS {
        let resp = test::call_service(&app, login(&long, "wrong")).await;
        assert_eq!(resp.status(), 401);
        let body: Value = test::read_body_json(resp).await;
        assert_eq!(body["error"], "invalid username or password");
    }
    assert_eq!(
        test::call_service(&app, login("alice", common::PASSWORD))
            .await
            .status(),
        200
    );
}

#[actix_web::test]
async fn an_administrator_unlocks_an_account_kept_out_by_others() {
    use shelf_http::throttle::PER_ACCOUNT_MAX;
    let repo = common::repo().await;
    let root = common::token(&common::create_user(&repo, "root", Role::Admin).await);
    let alice = common::create_user(&repo, "alice", Role::User).await;
    let bob = common::token(&common::create_user(&repo, "bob", Role::User).await);
    let app = common::app(repo).await;
    let status = async |req| test::call_service(&app, req).await.status();
    for i in 0..PER_ACCOUNT_MAX {
        let address = format!("198.51.100.{i}");
        assert_eq!(status(login_from("alice", "wrong", &address)).await, 401);
    }
    assert_eq!(
        status(login_from("alice", common::PASSWORD, "203.0.113.1")).await,
        429
    );
    let unlock = |token: &str| {
        test::TestRequest::post()
            .uri(&format!("/api/v1/users/{}/unlock", alice.id))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request()
    };
    assert_eq!(status(unlock(&bob)).await, 403);
    assert_eq!(status(unlock(&root)).await, 204);
    assert_eq!(
        status(login_from("alice", common::PASSWORD, "203.0.113.1")).await,
        200
    );
}

#[actix_web::test]
async fn unlocking_clears_the_directory_entry_and_needs_the_csrf_header() {
    use actix_web::web;
    use shelf_core::repository::UserRepository;
    use shelf_core::user::ExternalIdentity;
    use shelf_http::throttle::{LoginThrottle, PER_ACCOUNT_MAX};
    let repo = common::repo().await;
    common::create_user(&repo, "root", Role::Admin).await;
    let carol = common::create_user(&repo, "carol", Role::User).await;
    repo.link_external_identity(
        carol.id,
        Some(ExternalIdentity {
            provider: "ldap".into(),
            subject: "s-1".into(),
        }),
        false,
    )
    .await
    .unwrap();
    let throttle = web::Data::new(LoginThrottle::default());
    let app = test::init_service(
        actix_web::App::new()
            .app_data(web::Data::new(repo.clone()))
            .app_data(web::Data::new(
                shelf_http::auth::AuthSettings::new(common::JWT_SECRET, 1).unwrap(),
            ))
            .app_data(throttle.clone())
            .app_data(web::Data::new(
                shelf_http::rbac::Rbac::bootstrap(&repo).await.unwrap(),
            ))
            .configure(shelf_http::configure),
    )
    .await;
    for i in 0..PER_ACCOUNT_MAX {
        assert!(
            throttle
                .check_directory("s-1", "carol", &format!("198.51.100.{i}"))
                .is_ok()
        );
    }
    assert!(
        throttle
            .check_directory("s-1", "carol", "203.0.113.1")
            .is_err()
    );

    let cookie = session_cookie(&test::call_service(&app, login("root", common::PASSWORD)).await);
    let unlock = |id: uuid::Uuid, csrf: bool| {
        let mut req = test::TestRequest::post()
            .uri(&format!("/api/v1/users/{id}/unlock"))
            .cookie(cookie.clone());
        if csrf {
            req = req.insert_header(("X-Forgeshelf-Csrf", "1"));
        }
        req.to_request()
    };
    let status = async |req| test::call_service(&app, req).await.status();
    assert_eq!(status(unlock(carol.id, false)).await, 403);
    assert!(
        throttle
            .check_directory("s-1", "carol", "203.0.113.1")
            .is_err()
    );
    assert_eq!(status(unlock(uuid::Uuid::now_v7(), true)).await, 404);
    assert_eq!(status(unlock(carol.id, true)).await, 204);
    assert!(
        throttle
            .check_directory("s-1", "carol", "203.0.113.1")
            .is_ok()
    );
}

#[actix_web::test]
async fn me_lists_the_permissions_of_the_user() {
    use shelf_core::access::{Object, Subject};
    use shelf_core::model::GrantLevel;

    let repo = common::repo().await;
    let bob = common::create_user(&repo, "bob", Role::User).await;
    let source = uuid::Uuid::now_v7();
    shelf_persistence::entity::grant::ActiveModel {
        id: Set(uuid::Uuid::now_v7()),
        subject_kind: Set(Subject::User(bob.id).kind().as_str().into()),
        subject_id: Set(bob.id),
        object_kind: Set(Object::Source(source).kind().as_str().into()),
        object_id: Set(source),
        level: Set(GrantLevel::Maintain.as_str().into()),
        created_by: Set(None),
        origin: sea_orm::ActiveValue::Set("local".into()),
        created_at: Set(Utc::now()),
    }
    .insert(repo.connection())
    .await
    .unwrap();
    let app = common::app(repo).await;
    let token = common::token(&bob);
    let body: Value = test::read_body_json(test::call_service(&app, me(Some(&token))).await).await;
    assert_eq!(body["permissions"]["instance"], Value::Null);
    assert_eq!(
        body["permissions"]["sources"][source.to_string()],
        "maintain"
    );
    assert_eq!(body["permissions"]["shelves"], json!({}));
}

#[actix_web::test]
async fn accounts_without_password_cannot_sign_in_locally() {
    use shelf_core::repository::UserRepository;
    use shelf_core::user::{ExternalIdentity, NewExternalUser};
    let repo = common::repo().await;
    repo.create_external_user(NewExternalUser {
        username: "sso".into(),
        display_name: "SSO".into(),
        role: shelf_core::model::Role::Admin,
        identity: ExternalIdentity {
            provider: "oidc".into(),
            subject: "s".into(),
        },
    })
    .await
    .unwrap();
    let app = common::app(repo).await;
    for password in ["", "anything"] {
        let resp = actix_web::test::call_service(
            &app,
            actix_web::test::TestRequest::post()
                .uri("/api/v1/auth/login")
                .set_json(serde_json::json!({"username": "sso", "password": password}))
                .to_request(),
        )
        .await;
        assert_eq!(resp.status(), 401, "{password:?}");
    }
}

#[actix_web::test]
async fn the_session_endpoint_returns_the_session_of_the_cookie() {
    let repo = common::repo().await;
    common::create_user(&repo, "alice", Role::User).await;
    let app = common::app(repo).await;
    let cookie = session_cookie(&test::call_service(&app, login("alice", common::PASSWORD)).await);
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/v1/auth/session")
            .cookie(cookie)
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["user"]["username"], "alice");
    assert_eq!(body["user"]["provider"], Value::Null);
    let expires: chrono::DateTime<Utc> = body["expiresAt"].as_str().unwrap().parse().unwrap();
    assert!(expires > Utc::now() + chrono::Duration::minutes(50));
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/v1/auth/session")
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
async fn local_login_may_be_kept_for_administrators() {
    use actix_web::web;
    let repo = common::repo().await;
    common::create_user(&repo, "root", Role::Admin).await;
    common::create_user(&repo, "bob", Role::User).await;
    let mut settings = shelf_http::auth::AuthSettings::new(common::JWT_SECRET, 1).unwrap();
    settings.local_login_admins_only = true;
    let app = test::init_service(
        actix_web::App::new()
            .app_data(web::Data::new(repo.clone()))
            .app_data(web::Data::new(settings))
            .app_data(web::Data::new(
                shelf_http::throttle::LoginThrottle::default(),
            ))
            .app_data(web::Data::new(
                shelf_http::rbac::Rbac::bootstrap(&repo).await.unwrap(),
            ))
            .configure(shelf_http::configure),
    )
    .await;
    assert_eq!(
        test::call_service(&app, login("root", common::PASSWORD))
            .await
            .status(),
        200
    );
    let resp = test::call_service(&app, login("bob", common::PASSWORD)).await;
    assert_eq!(resp.status(), 401, "the same answer as a wrong password");
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/v1/auth/providers")
            .to_request(),
    )
    .await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(
        body,
        json!({"providers": [], "localLogin": "admins", "directory": null})
    );
}

#[actix_web::test]
async fn accounts_from_a_provider_get_shorter_sessions_and_expiring_tokens() {
    use actix_web::web;
    use shelf_core::repository::UserRepository;
    use shelf_core::user::ExternalIdentity;
    let repo = common::repo().await;
    common::create_user(&repo, "local", Role::Admin).await;
    let linked = common::create_user(&repo, "linked", Role::Admin).await;
    repo.link_external_identity(
        linked.id,
        Some(ExternalIdentity {
            provider: "oidc".into(),
            subject: "s".into(),
        }),
        false,
    )
    .await
    .unwrap();
    let mut settings = shelf_http::auth::AuthSettings::new(common::JWT_SECRET, 24).unwrap();
    settings.external_ttl = chrono::Duration::hours(2);
    settings.external_token_max_days = 30;
    let app = test::init_service(
        actix_web::App::new()
            .app_data(web::Data::new(repo.clone()))
            .app_data(web::Data::new(settings))
            .app_data(web::Data::new(
                shelf_http::throttle::LoginThrottle::default(),
            ))
            .app_data(web::Data::new(
                shelf_http::rbac::Rbac::bootstrap(&repo).await.unwrap(),
            ))
            .configure(shelf_http::configure),
    )
    .await;

    let max_age = |resp: &actix_web::dev::ServiceResponse| {
        session_cookie(resp).max_age().unwrap().whole_hours()
    };
    let resp = test::call_service(&app, login("local", common::PASSWORD)).await;
    assert_eq!(max_age(&resp), 24);
    let resp = test::call_service(&app, login("linked", common::PASSWORD)).await;
    assert_eq!(max_age(&resp), 2);
    let cookie = session_cookie(&resp);
    let body: Value = test::read_body_json(resp).await;
    let expires: chrono::DateTime<Utc> = body["expiresAt"].as_str().unwrap().parse().unwrap();
    assert!(expires < Utc::now() + chrono::Duration::hours(3));
    assert_eq!(body["user"]["tokenMaxDays"], 30);

    let token = |days: Value| {
        test::TestRequest::post()
            .uri("/api/v1/read-tokens")
            .cookie(cookie.clone())
            .insert_header(("X-Forgeshelf-Csrf", "1"))
            .set_json(json!({"name": "ci", "expiresInDays": days}))
            .to_request()
    };
    assert_eq!(
        test::call_service(&app, token(Value::Null)).await.status(),
        400
    );
    assert_eq!(
        test::call_service(&app, token(json!(31))).await.status(),
        400
    );
    assert_eq!(
        test::call_service(&app, token(json!(30))).await.status(),
        201
    );
}

#[actix_web::test]
async fn local_accounts_go_first_and_an_unreachable_directory_says_so() {
    use actix_web::web;
    let repo = common::repo().await;
    common::create_user(&repo, "alice", Role::User).await;
    let ldap = shelf_http::ldap::LdapAuth::new(shelf_http::ldap::LdapConfig {
        // Nothing listens there.
        url: "ldap://127.0.0.1:9".into(),
        insecure: true,
        bind_dn: "cn=svc".into(),
        bind_password: "x".into(),
        user_base: "dc=example".into(),
        user_filter: "(uid={username})".into(),
        subject_attribute: "entryUUID".into(),
        username_attribute: "uid".into(),
        name_attribute: "cn".into(),
        email_attribute: "mail".into(),
        group_attribute: "memberOf".into(),
        name: "Corp".into(),
        auto_create: true,
        required_group: None,
    });
    let app = test::init_service(
        actix_web::App::new()
            .app_data(web::Data::new(repo.clone()))
            .app_data(web::Data::new(
                shelf_http::auth::AuthSettings::new(common::JWT_SECRET, 1).unwrap(),
            ))
            .app_data(web::Data::new(
                shelf_http::throttle::LoginThrottle::default(),
            ))
            .app_data(web::Data::new(
                shelf_http::rbac::Rbac::bootstrap(&repo).await.unwrap(),
            ))
            .app_data(web::Data::new(ldap))
            .configure(shelf_http::configure),
    )
    .await;
    // A local account never asks the directory.
    assert_eq!(
        test::call_service(&app, login("alice", common::PASSWORD))
            .await
            .status(),
        200
    );
    assert_eq!(
        test::call_service(&app, login("alice", "wrong"))
            .await
            .status(),
        401
    );
    // Unknown here: the directory decides, and it is down. That is no
    // failed attempt: retrying is never throttled for it.
    for _ in 0..=shelf_http::throttle::PER_ACCOUNT_ADDRESS {
        assert_eq!(
            test::call_service(&app, login("bob", "secret"))
                .await
                .status(),
            503
        );
    }
    // An empty password never reaches it.
    assert_eq!(
        test::call_service(&app, login("bob", "")).await.status(),
        401
    );
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/v1/auth/providers")
            .to_request(),
    )
    .await;
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["directory"], "Corp");
}
