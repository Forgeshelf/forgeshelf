//! Sign-in with GitHub (OAuth app), against GitHub simulated here.

mod common;

use std::sync::Arc;

use actix_web::cookie::Cookie;
use actix_web::test;
use actix_web::web;
use serde_json::{Value, json};
use shelf_core::access::Object;
use shelf_core::group_rule::RuleGives;
use shelf_core::model::{GrantLevel, Role};
use shelf_core::repository::UserRepository;
use shelf_core::user::ExternalIdentity;
use shelf_http::github_login::{GithubLogin, GithubLoginConfig};
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// GitHub answering for user 4242 (`octo`), member of `acme` and `acme/ops`.
async fn github() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .and(body_partial_json(
            json!({"client_id": "Iv1.test", "client_secret": "secret", "code": "c0de"}),
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"access_token": "gho_x", "token_type": "bearer"})),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"error": "bad_verification_code"})),
        )
        .mount(&server)
        .await;
    Mock::given(path("/user"))
        .and(header("authorization", "Bearer gho_x"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                json!({"id": 4242, "login": "octo", "name": "Octo Cat", "email": null}),
            ),
        )
        .mount(&server)
        .await;
    Mock::given(path("/user/orgs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"login": "acme"}])))
        .mount(&server)
        .await;
    Mock::given(path("/user/teams"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([{"slug": "ops", "organization": {"login": "acme"}}])),
        )
        .mount(&server)
        .await;
    server
}

fn config(
    server: &MockServer,
    auto_create: bool,
    required_group: Option<&str>,
) -> GithubLoginConfig {
    GithubLoginConfig {
        client_id: "Iv1.test".into(),
        client_secret: "secret".into(),
        auto_create,
        required_group: required_group.map(Into::into),
        web_url: server.uri(),
        api_url: server.uri(),
    }
}

macro_rules! app_with {
    ($repo:expr, $config:expr) => {{
        let login = web::Data::new(GithubLogin::new($config, "https://pkg.example").unwrap());
        test::init_service(
            actix_web::App::new()
                .app_data(web::Data::new($repo.clone()))
                .app_data(web::Data::new(
                    shelf_http::auth::AuthSettings::new(common::JWT_SECRET, 1).unwrap(),
                ))
                .app_data(web::Data::from(Arc::new(
                    shelf_http::rbac::Rbac::bootstrap(&$repo).await.unwrap(),
                )))
                .app_data(login)
                .configure(shelf_http::configure),
        )
        .await
    }};
}

/// Starts a sign-in; returns the state and its cookie.
async fn start(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    server: &MockServer,
) -> (String, Cookie<'static>) {
    let resp = test::call_service(
        app,
        test::TestRequest::get()
            .uri("/api/v1/auth/github/start?redirect=/sources")
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 302);
    let url =
        reqwest::Url::parse(resp.headers().get("location").unwrap().to_str().unwrap()).unwrap();
    assert!(
        url.as_str()
            .starts_with(&format!("{}/login/oauth/authorize", server.uri()))
    );
    let param = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .unwrap()
    };
    assert_eq!(param("scope"), "read:user read:org");
    assert_eq!(
        param("redirect_uri"),
        "https://pkg.example/api/v1/auth/github/callback"
    );
    let cookie = resp
        .response()
        .cookies()
        .find(|c| c.name() == "forgeshelf_github_state")
        .unwrap()
        .into_owned();
    assert_eq!(cookie.value(), param("state"));
    (param("state"), cookie)
}

async fn callback(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    state: &str,
    cookie: Cookie<'static>,
    code: &str,
) -> (String, bool) {
    let resp = test::call_service(
        app,
        test::TestRequest::get()
            .uri(&format!(
                "/api/v1/auth/github/callback?code={code}&state={state}"
            ))
            .cookie(cookie)
            .to_request(),
    )
    .await;
    let location = resp
        .headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let session = resp
        .response()
        .cookies()
        .any(|c| c.name() == "forgeshelf_session" && !c.value().is_empty());
    (location, session)
}

#[actix_web::test]
async fn a_team_member_signs_in_with_github_and_gets_what_the_rules_give() {
    let server = github().await;
    let repo = common::repo().await;
    repo.create_group_rule(
        "github",
        "acme/ops",
        RuleGives::Grant(Object::Instance, GrantLevel::Maintain),
    )
    .await
    .unwrap();
    let app = app_with!(repo, config(&server, true, Some("acme")));

    let (state, cookie) = start(&app, &server).await;
    assert_eq!(
        callback(&app, &state, cookie, "c0de").await,
        ("/login?sso=done&redirect=/sources".into(), true)
    );
    let user = repo
        .find_user_by_external(&ExternalIdentity {
            provider: "github".into(),
            subject: "4242".into(),
        })
        .await
        .unwrap()
        .expect("account created, linked by id");
    assert_eq!(
        (
            user.username.as_str(),
            user.display_name.as_str(),
            user.role
        ),
        ("octo", "Octo Cat", Role::User)
    );
    let grants: Vec<String> = repo
        .list_grants_with_origin()
        .await
        .unwrap()
        .into_iter()
        .map(|(g, o)| format!("{o}:{}", g.level.as_str()))
        .collect();
    assert_eq!(grants, ["github:maintain"]);

    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/v1/auth/providers")
            .to_request(),
    )
    .await;
    let providers: Value = test::read_body_json(resp).await;
    assert_eq!(
        providers["providers"][0]["startUrl"],
        "/api/v1/auth/github/start"
    );
}

#[actix_web::test]
async fn github_sign_ins_are_refused_when_they_should_be() {
    let server = github().await;
    let repo = common::repo().await;

    // Not in the required organization.
    let app = app_with!(repo, config(&server, true, Some("other-org")));
    let (state, cookie) = start(&app, &server).await;
    assert_eq!(
        callback(&app, &state, cookie, "c0de").await,
        ("/login?error=sso_no_account".into(), false)
    );

    // A code GitHub refuses.
    let app = app_with!(repo, config(&server, true, None));
    let (state, cookie) = start(&app, &server).await;
    assert_eq!(
        callback(&app, &state, cookie, "stale").await.0,
        "/login?error=sso_failed"
    );

    // Another browser's state.
    let (state, _) = start(&app, &server).await;
    let other = Cookie::new("forgeshelf_github_state", "not-it");
    assert_eq!(
        callback(&app, &state, other, "c0de").await.0,
        "/login?error=sso_failed"
    );

    // No account creation: unknown ids stay out.
    let closed = app_with!(repo, config(&server, false, None));
    let (state, cookie) = start(&closed, &server).await;
    assert_eq!(
        callback(&closed, &state, cookie, "c0de").await.0,
        "/login?error=sso_no_account"
    );
    assert!(repo.list_users().await.unwrap().is_empty());
}

#[actix_web::test]
async fn the_state_cookie_is_secure_behind_an_https_public_url() {
    let server = github().await;
    let repo = common::repo().await;
    let app = app_with!(repo, config(&server, true, None));
    let (_, cookie) = start(&app, &server).await;
    assert_ne!(cookie.secure(), Some(true));

    let mut settings = shelf_http::auth::AuthSettings::new(common::JWT_SECRET, 1).unwrap();
    settings.public_https = true;
    let login = web::Data::new(
        GithubLogin::new(config(&server, true, None), "https://pkg.example").unwrap(),
    );
    let app = test::init_service(
        actix_web::App::new()
            .app_data(web::Data::new(repo.clone()))
            .app_data(web::Data::new(settings))
            .app_data(web::Data::from(Arc::new(
                shelf_http::rbac::Rbac::bootstrap(&repo).await.unwrap(),
            )))
            .app_data(login)
            .configure(shelf_http::configure),
    )
    .await;
    let (_, cookie) = start(&app, &server).await;
    assert_eq!(cookie.secure(), Some(true));
}
