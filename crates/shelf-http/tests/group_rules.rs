//! Rules from an identity provider's groups to a role or grants.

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
async fn administrators_manage_group_rules() {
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

    let resp = test::call_service(
        &app,
        req(Method::GET, "/api/v1/group-rules", &viewer_t, None),
    )
    .await;
    assert_eq!(resp.status(), 403);

    for body in [
        json!({"provider": "oidc", "group": "admins", "role": "admin"}),
        json!({"provider": "oidc", "group": "mobile", "object": "shelf", "id": apt.id, "level": "admin"}),
        json!({"provider": "github", "group": "acme/ops", "object": "instance", "level": "maintain"}),
    ] {
        let resp = test::call_service(
            &app,
            req(Method::POST, "/api/v1/group-rules", &admin_t, Some(body)),
        )
        .await;
        assert_eq!(resp.status(), 201);
    }
    for (body, why) in [
        (
            json!({"provider": "saml", "group": "g", "role": "admin"}),
            "unknown provider",
        ),
        (
            json!({"provider": "oidc", "group": " ", "role": "admin"}),
            "empty group",
        ),
        (
            json!({"provider": "oidc", "group": "g", "role": "user"}),
            "role other than admin",
        ),
        (
            json!({"provider": "oidc", "group": "g", "role": "admin", "object": "instance", "level": "read"}),
            "both",
        ),
        (
            json!({"provider": "oidc", "group": "g", "object": "shelf", "level": "read"}),
            "shelf without id",
        ),
        (
            json!({"provider": "oidc", "group": "g", "object": "shelf", "id": uuid::Uuid::now_v7(), "level": "read"}),
            "unknown shelf",
        ),
        (
            json!({"provider": "oidc", "group": "g", "object": "instance", "level": "owner"}),
            "bad level",
        ),
    ] {
        let resp = test::call_service(
            &app,
            req(Method::POST, "/api/v1/group-rules", &admin_t, Some(body)),
        )
        .await;
        assert_eq!(resp.status(), 400, "{why}");
    }

    let resp = test::call_service(
        &app,
        req(Method::GET, "/api/v1/group-rules", &admin_t, None),
    )
    .await;
    let rules: Vec<Value> = test::read_body_json(resp).await;
    assert_eq!(rules.len(), 3);
    assert_eq!(rules[0]["group"], "acme/ops");
    let mobile = rules.iter().find(|r| r["group"] == "mobile").unwrap();
    assert_eq!(
        (mobile["object"].as_str(), mobile["objectId"].as_str()),
        (Some("shelf"), Some(apt.id.to_string().as_str()))
    );

    let uri = format!("/api/v1/group-rules/{}", mobile["id"].as_str().unwrap());
    let resp = test::call_service(&app, req(Method::DELETE, &uri, &admin_t, None)).await;
    assert_eq!(resp.status(), 204);
    let resp = test::call_service(&app, req(Method::DELETE, &uri, &admin_t, None)).await;
    assert_eq!(resp.status(), 404);
}

#[actix_web::test]
async fn grants_from_a_provider_show_their_origin_and_survive_editing_by_hand() {
    use shelf_core::access::Object;
    use shelf_core::group_rule::ProviderAccess;
    use shelf_core::model::GrantLevel;
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let viewer = common::create_user(&repo, "viewer", Role::User).await;
    repo.apply_provider_access(
        viewer.id,
        "oidc",
        &ProviderAccess {
            role: Role::User,
            grants: vec![(Object::Instance, GrantLevel::Maintain)],
        },
    )
    .await
    .unwrap();
    let admin_t = common::token(&admin);
    let app = common::app(repo.clone()).await;
    let grants = format!("/api/v1/users/{}/grants", viewer.id);

    // The UI sends back what it got, plus a grant by hand: the provider's
    // grant is ignored on input and stays.
    let body = json!([
        {"object": "instance", "level": "maintain", "origin": "oidc"},
        {"object": "instance", "level": "read"},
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
                g["origin"].as_str().unwrap(),
                g["level"].as_str().unwrap()
            )
        })
        .collect();
    got.sort();
    assert_eq!(got, ["local:read", "oidc:maintain"]);
    assert_eq!(user["rolePinned"], false);

    // Pinning the role.
    let uri = format!("/api/v1/users/{}", viewer.id);
    let body =
        json!({"displayName": "Viewer", "role": "user", "disabled": false, "rolePinned": true});
    let resp = test::call_service(&app, req(Method::PUT, &uri, &admin_t, Some(body))).await;
    let user: Value = test::read_body_json(resp).await;
    assert_eq!(user["rolePinned"], true);
}

#[actix_web::test]
async fn deleting_a_rule_takes_its_grant_back_at_once() {
    use shelf_core::access::Object;
    use shelf_core::group_rule::{ProviderAccess, RuleGives};
    use shelf_core::model::GrantLevel;
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let viewer = common::create_user(&repo, "viewer", Role::User).await;
    let rule = repo
        .create_group_rule(
            "oidc",
            "ops",
            RuleGives::Grant(Object::Instance, GrantLevel::Maintain),
        )
        .await
        .unwrap();
    repo.apply_provider_access(
        viewer.id,
        "oidc",
        &ProviderAccess {
            role: Role::User,
            grants: vec![(Object::Instance, GrantLevel::Maintain)],
        },
    )
    .await
    .unwrap();
    let (admin_t, viewer_t) = (common::token(&admin), common::token(&viewer));
    let app = common::app(repo).await;
    let me = || req(Method::GET, "/api/v1/auth/me", &viewer_t, None);
    let instance = |body: Value| body["permissions"]["instance"].clone();

    let tasks = || req(Method::GET, "/api/v1/tasks", &viewer_t, None);
    let body: Value = test::read_body_json(test::call_service(&app, me()).await).await;
    assert_eq!(instance(body), "maintain");
    assert_eq!(test::call_service(&app, tasks()).await.status(), 200);
    let uri = format!("/api/v1/group-rules/{}", rule.id);
    let resp = test::call_service(&app, req(Method::DELETE, &uri, &admin_t, None)).await;
    assert_eq!(resp.status(), 204);
    let body: Value = test::read_body_json(test::call_service(&app, me()).await).await;
    assert_eq!(instance(body), Value::Null);
    assert_eq!(test::call_service(&app, tasks()).await.status(), 403);
}

#[actix_web::test]
async fn deleting_an_admin_rule_demotes_the_provider_s_administrators() {
    use shelf_core::group_rule::{ProviderAccess, RuleGives};
    use shelf_core::repository::UserRepository;
    use shelf_core::user::{ExternalIdentity, NewExternalUser};
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let sso = repo
        .create_external_user(NewExternalUser {
            username: "sso".into(),
            display_name: "SSO".into(),
            role: Role::User,
            identity: ExternalIdentity {
                provider: "oidc".into(),
                subject: "s1".into(),
            },
        })
        .await
        .unwrap();
    let rule = repo
        .create_group_rule("oidc", "admins", RuleGives::Admin)
        .await
        .unwrap();
    let access = ProviderAccess {
        role: Role::Admin,
        grants: vec![],
    };
    repo.apply_provider_access(sso.id, "oidc", &access)
        .await
        .unwrap();
    let (admin_t, sso_t) = (common::token(&admin), common::token(&sso));
    let app = common::app(repo.clone()).await;
    let users = || req(Method::GET, "/api/v1/users", &sso_t, None);
    assert_eq!(test::call_service(&app, users()).await.status(), 200);

    let uri = format!("/api/v1/group-rules/{}", rule.id);
    let resp = test::call_service(&app, req(Method::DELETE, &uri, &admin_t, None)).await;
    assert_eq!(resp.status(), 204);
    assert_eq!(
        repo.find_user(sso.id).await.unwrap().unwrap().role,
        Role::User
    );
    assert_eq!(test::call_service(&app, users()).await.status(), 403);
}

#[actix_web::test]
async fn ldap_rules_name_a_full_dn_and_short_names_are_deprecated() {
    use shelf_core::group_rule::RuleGives;
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    repo.create_group_rule("ldap", "admins", RuleGives::Admin)
        .await
        .unwrap();
    let admin_t = common::token(&admin);
    let app = common::app(repo).await;
    let post = |group: &str| {
        req(
            Method::POST,
            "/api/v1/group-rules",
            &admin_t,
            Some(json!({"provider": "ldap", "group": group, "role": "admin"})),
        )
    };
    assert_eq!(test::call_service(&app, post("ops")).await.status(), 400);
    let dn = "cn=ops,ou=groups,dc=example,dc=org";
    assert_eq!(test::call_service(&app, post(dn)).await.status(), 201);
    let oidc = req(
        Method::POST,
        "/api/v1/group-rules",
        &admin_t,
        Some(json!({"provider": "oidc", "group": "ops", "role": "admin"})),
    );
    assert_eq!(test::call_service(&app, oidc).await.status(), 201);

    let resp = test::call_service(
        &app,
        req(Method::GET, "/api/v1/group-rules", &admin_t, None),
    )
    .await;
    let rules: Vec<Value> = test::read_body_json(resp).await;
    let mut deprecated: Vec<(String, bool)> = rules
        .iter()
        .map(|r| {
            (
                format!(
                    "{}:{}",
                    r["provider"].as_str().unwrap(),
                    r["group"].as_str().unwrap()
                ),
                r["deprecated"].as_bool().unwrap(),
            )
        })
        .collect();
    deprecated.sort();
    assert_eq!(
        deprecated,
        [
            ("ldap:admins".to_owned(), true),
            (format!("ldap:{dn}"), false),
            ("oidc:ops".to_owned(), false),
        ]
    );
}

#[actix_web::test]
async fn a_rule_given_twice_is_refused() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let admin_t = common::token(&admin);
    let app = common::app(repo).await;
    let post = |provider: &str, group: &str, role: bool| {
        let body = if role {
            json!({"provider": provider, "group": group, "role": "admin"})
        } else {
            json!({"provider": provider, "group": group, "object": "instance", "level": "read"})
        };
        req(Method::POST, "/api/v1/group-rules", &admin_t, Some(body))
    };
    let app = &app;
    let status = |r| async move { test::call_service(app, r).await.status() };
    let dn = "cn=ops,ou=groups,dc=example,dc=org";
    assert_eq!(status(post("ldap", dn, true)).await, 201);
    assert_eq!(
        status(post("ldap", "CN=Ops, OU=Groups, DC=example, DC=org", true)).await,
        409
    );
    assert_eq!(status(post("ldap", dn, false)).await, 201, "another grant");
    assert_eq!(
        status(post("oidc", dn, true)).await,
        201,
        "another provider"
    );
    assert_eq!(status(post("oidc", "Ops", true)).await, 201);
    assert_eq!(
        status(post("oidc", "ops", true)).await,
        201,
        "OIDC groups keep their case"
    );
    assert_eq!(
        status(post("oidc", " ops\u{a0}", true)).await,
        409,
        "trimmed as before"
    );
}
