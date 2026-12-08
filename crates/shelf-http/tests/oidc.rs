//! Sign-in with an OpenID Connect provider, against a provider simulated
//! here: discovery, JWKS, token endpoint issuing RS256-signed ID tokens.

mod common;

use std::sync::{Arc, OnceLock};

use actix_web::cookie::Cookie;
use actix_web::test;
use actix_web::web;
use base64::Engine;
use rsa::pkcs1v15::SigningKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::traits::PublicKeyParts;
use serde_json::{Value, json};
use sha2::Sha256;
use shelf_core::repository::UserRepository;
use shelf_core::user::ExternalIdentity;
use shelf_http::oidc::{OidcConfig, OidcService};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CLIENT_ID: &str = "forgeshelf";

fn key() -> &'static rsa::PrivateKey {
    static KEY: OnceLock<rsa::PrivateKey> = OnceLock::new();
    KEY.get_or_init(|| rsa::PrivateKey::new(&mut rand10::rng(), 2048).unwrap())
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn jwt(claims: &Value) -> String {
    let header = b64(br#"{"alg":"RS256","typ":"JWT","kid":"k1"}"#);
    let payload = b64(claims.to_string().as_bytes());
    let signing = format!("{header}.{payload}");
    let signature = SigningKey::<Sha256>::new(key().clone())
        .sign(signing.as_bytes())
        .to_vec();
    format!("{signing}.{}", b64(&signature))
}

/// A provider at `server`, with its discovery document and keys.
async fn provider() -> MockServer {
    let server = MockServer::start().await;
    provider_mocks(&server).await;
    server
}

fn config(server: &MockServer, auto_create: bool, required_group: Option<&str>) -> OidcConfig {
    OidcConfig {
        issuer: server.uri(),
        client_id: CLIENT_ID.into(),
        client_secret: "secret".into(),
        name: "Example SSO".into(),
        groups_claim: "groups".into(),
        auto_create,
        required_group: required_group.map(Into::into),
        scopes: vec!["profile".into(), "email".into()],
    }
}

/// The token endpoint answers with an ID token for `nonce`.
async fn issue(server: &MockServer, nonce: &str, sub: &str, groups: &[&str]) {
    let now = chrono::Utc::now().timestamp();
    let id_token = jwt(&json!({
        "iss": server.uri(), "aud": CLIENT_ID, "sub": sub, "iat": now, "exp": now + 300,
        "nonce": nonce, "preferred_username": "alice", "name": "Alice Liddell",
        "email": "alice@example.org", "groups": groups,
    }));
    // A new token for each sign-in: reset drops every mock, so mount the
    // provider again, then the token endpoint.
    server.reset().await;
    provider_mocks(server).await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "at", "token_type": "Bearer", "expires_in": 300, "id_token": id_token,
        })))
        .mount(server)
        .await;
}

async fn provider_mocks(server: &MockServer) {
    let base = server.uri();
    Mock::given(path("/.well-known/openid-configuration"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "issuer": base,
            "authorization_endpoint": format!("{base}/auth"),
            "token_endpoint": format!("{base}/token"),
            "jwks_uri": format!("{base}/jwks"),
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["RS256"],
        })))
        .mount(server)
        .await;
    let public = rsa::PublicKey::from(key());
    Mock::given(path("/jwks"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "keys": [{"kty": "RSA", "kid": "k1", "use": "sig", "alg": "RS256",
                      "n": b64(&public.n_bytes()), "e": b64(&public.e_bytes())}]
        })))
        .mount(server)
        .await;
}

struct Started {
    state: String,
    nonce: String,
    cookie: Cookie<'static>,
}

async fn start(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
) -> Started {
    let resp = test::call_service(
        app,
        test::TestRequest::get()
            .uri("/api/v1/auth/oidc/start?redirect=/sources")
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 302);
    let location = resp
        .headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let url = reqwest::Url::parse(&location).unwrap();
    let param = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .unwrap()
    };
    assert_eq!(param("code_challenge_method"), "S256");
    assert_eq!(
        param("redirect_uri"),
        "https://pkg.example/api/v1/auth/oidc/callback"
    );
    let cookie = resp
        .response()
        .cookies()
        .find(|c| c.name() == "forgeshelf_oidc_state")
        .unwrap()
        .into_owned();
    assert_eq!(cookie.value(), param("state"));
    Started {
        state: param("state"),
        nonce: param("nonce"),
        cookie,
    }
}

async fn callback(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    started: &Started,
    with_cookie: bool,
) -> (String, Option<String>) {
    let mut req = test::TestRequest::get().uri(&format!(
        "/api/v1/auth/oidc/callback?code=c0de&state={}",
        started.state
    ));
    if with_cookie {
        req = req.cookie(started.cookie.clone());
    }
    let resp = test::call_service(app, req.to_request()).await;
    assert_eq!(resp.status(), 302);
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
        .find(|c| c.name() == "forgeshelf_session")
        .map(|c| c.value().to_owned());
    (location, session.filter(|s| !s.is_empty()))
}

macro_rules! app_with {
    ($repo:expr, $config:expr) => {{
        let service = web::Data::new(OidcService::new($config, "https://pkg.example".into()));
        test::init_service(
            actix_web::App::new()
                .app_data(web::Data::new($repo.clone()))
                .app_data(web::Data::new(
                    shelf_http::auth::AuthSettings::new(common::JWT_SECRET, 1).unwrap(),
                ))
                .app_data(web::Data::from(Arc::new(
                    shelf_http::rbac::Rbac::bootstrap(&$repo).await.unwrap(),
                )))
                .app_data(service)
                .configure(shelf_http::configure),
        )
        .await
    }};
}

#[actix_web::test]
async fn a_new_user_signs_in_and_gets_an_account() {
    let server = provider().await;
    let repo = common::repo().await;
    let app = app_with!(repo, config(&server, true, Some("forgeshelf")));

    let started = start(&app).await;
    issue(&server, &started.nonce, "sub-1", &["forgeshelf", "dev"]).await;
    let (location, session) = callback(&app, &started, true).await;
    assert_eq!(location, "/login?sso=done&redirect=/sources");
    let session = session.expect("a session");

    let user = repo
        .find_user_by_external(&ExternalIdentity {
            provider: "oidc".into(),
            subject: "sub-1".into(),
        })
        .await
        .unwrap()
        .expect("account created");
    assert_eq!(
        (user.username.as_str(), user.display_name.as_str()),
        ("alice", "Alice Liddell")
    );
    assert!(!user.has_password());
    let me = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/v1/auth/me")
            .insert_header(("Authorization", format!("Bearer {session}")))
            .to_request(),
    )
    .await;
    assert_eq!(me.status(), 200);

    // A second sign-in finds the same account.
    let again = start(&app).await;
    issue(&server, &again.nonce, "sub-1", &["forgeshelf"]).await;
    assert!(callback(&app, &again, true).await.1.is_some());
    assert_eq!(repo.list_users().await.unwrap().len(), 1);
}

#[actix_web::test]
async fn sign_ins_are_refused_when_they_should_be() {
    let server = provider().await;
    let repo = common::repo().await;

    // Not in the required group.
    let app = app_with!(repo, config(&server, true, Some("forgeshelf")));
    let started = start(&app).await;
    issue(&server, &started.nonce, "sub-2", &["other"]).await;
    assert_eq!(
        callback(&app, &started, true).await,
        ("/login?error=sso_no_account".into(), None)
    );

    // A callback in another browser (no state cookie): refused, and the
    // started sign-in stays usable.
    let started = start(&app).await;
    issue(&server, &started.nonce, "sub-2", &["forgeshelf"]).await;
    assert_eq!(
        callback(&app, &started, false).await.0,
        "/login?error=sso_failed"
    );
    // Replayed: the state is used once.
    assert!(callback(&app, &started, true).await.1.is_some());
    assert_eq!(
        callback(&app, &started, true).await.0,
        "/login?error=sso_failed"
    );

    // An ID token for another nonce.
    let started = start(&app).await;
    issue(&server, "not-the-nonce", "sub-2", &["forgeshelf"]).await;
    assert_eq!(
        callback(&app, &started, true).await.0,
        "/login?error=sso_failed"
    );

    // No account creation: unknown subjects stay out.
    let closed = app_with!(repo, config(&server, false, None));
    let started = start(&closed).await;
    issue(&server, &started.nonce, "sub-3", &[]).await;
    assert_eq!(
        callback(&closed, &started, true).await.0,
        "/login?error=sso_no_account"
    );

    // The provider refused.
    let resp = test::call_service(
        &closed,
        test::TestRequest::get()
            .uri("/api/v1/auth/oidc/callback?error=access_denied")
            .to_request(),
    )
    .await;
    assert_eq!(
        resp.headers().get("location").unwrap(),
        "/login?error=sso_denied"
    );

    // The sign-in buttons.
    let resp = test::call_service(
        &closed,
        test::TestRequest::get()
            .uri("/api/v1/auth/providers")
            .to_request(),
    )
    .await;
    let providers: Value = test::read_body_json(resp).await;
    assert_eq!(providers["providers"][0]["name"], "Example SSO");
}

#[actix_web::test]
async fn group_rules_apply_at_each_sign_in() {
    use shelf_core::access::Object;
    use shelf_core::group_rule::RuleGives;
    use shelf_core::model::{GrantLevel, Role};
    let server = provider().await;
    let repo = common::repo().await;
    // Another administrator, so the rules may demote.
    common::create_user(&repo, "root", Role::Admin).await;
    repo.create_group_rule("oidc", "admins", RuleGives::Admin)
        .await
        .unwrap();
    repo.create_group_rule(
        "oidc",
        "ops",
        RuleGives::Grant(Object::Instance, GrantLevel::Maintain),
    )
    .await
    .unwrap();
    let app = app_with!(repo, config(&server, true, None));
    let subject = ExternalIdentity {
        provider: "oidc".into(),
        subject: "sub-7".into(),
    };
    let grants = |repo: shelf_persistence::SeaOrmRepository| async move {
        repo.list_grants_with_origin()
            .await
            .unwrap()
            .into_iter()
            .map(|(g, o)| format!("{o}:{}", g.level.as_str()))
            .collect::<Vec<_>>()
    };

    let started = start(&app).await;
    issue(&server, &started.nonce, "sub-7", &["admins", "ops"]).await;
    assert!(callback(&app, &started, true).await.1.is_some());
    let user = repo.find_user_by_external(&subject).await.unwrap().unwrap();
    assert_eq!(user.role, Role::Admin);
    assert_eq!(grants(repo.clone()).await, ["oidc:maintain"]);

    // Out of both groups: back to user, the provider's grant gone.
    let started = start(&app).await;
    issue(&server, &started.nonce, "sub-7", &["dev"]).await;
    assert!(callback(&app, &started, true).await.1.is_some());
    let user = repo.find_user_by_external(&subject).await.unwrap().unwrap();
    assert_eq!(user.role, Role::User);
    assert!(grants(repo.clone()).await.is_empty());
}

#[actix_web::test]
async fn rules_never_remove_the_last_administrator() {
    use shelf_core::model::Role;
    let server = provider().await;
    let repo = common::repo().await;
    let user = repo
        .create_external_user(shelf_core::user::NewExternalUser {
            username: "alice".into(),
            display_name: "Alice".into(),
            role: Role::Admin,
            identity: ExternalIdentity {
                provider: "oidc".into(),
                subject: "sub-8".into(),
            },
        })
        .await
        .unwrap();
    let app = app_with!(repo, config(&server, false, None));
    let started = start(&app).await;
    issue(&server, &started.nonce, "sub-8", &[]).await;
    assert!(callback(&app, &started, true).await.1.is_some());
    assert_eq!(
        repo.find_user(user.id).await.unwrap().unwrap().role,
        Role::Admin
    );
}
