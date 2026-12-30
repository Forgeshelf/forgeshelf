mod common;

use actix_web::http::Method;
use actix_web::test;
use chrono::Utc;
use sea_orm::{ActiveModelTrait, ActiveValue::Set};
use serde_json::{Value, json};
use shelf_core::access::{Object, Subject};
use shelf_core::model::{GrantLevel, Role};
use shelf_persistence::SeaOrmRepository;
use shelf_persistence::entity::grant;
use uuid::Uuid;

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

fn neovim() -> Value {
    json!({
        "owner": "neovim",
        "repo": "neovim",
        "formats": ["rpm", "deb"],
        "architectures": ["amd64"],
        "excludePattern": "-debug\\.",
        "keepReleases": 5
    })
}

async fn grant(repo: &SeaOrmRepository, user: Uuid, object: Object, level: GrantLevel) {
    grant::ActiveModel {
        id: Set(Uuid::now_v7()),
        subject_kind: Set(Subject::User(user).kind().as_str().into()),
        subject_id: Set(user),
        object_kind: Set(object.kind().as_str().into()),
        object_id: Set(object.id()),
        level: Set(level.as_str().into()),
        created_by: Set(None),
        origin: sea_orm::ActiveValue::Set("local".into()),
        created_at: Set(Utc::now()),
    }
    .insert(repo.connection())
    .await
    .unwrap();
}

#[actix_web::test]
async fn admin_manages_the_full_lifecycle() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);
    let app = common::app(repo).await;
    let t = Some(token.as_str());

    let resp = test::call_service(
        &app,
        req(Method::POST, "/api/v1/sources", t, Some(neovim())),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    assert_eq!(
        created["formats"],
        json!(["deb", "rpm"]),
        "sorted and deduplicated"
    );
    assert_eq!(created["enabled"], true);
    assert_eq!(created["pollIntervalSecs"], 3600);
    assert_eq!(created["includePrereleases"], false);
    let id = created["id"].as_str().unwrap().to_owned();
    let uri = format!("/api/v1/sources/{id}");

    let resp = test::call_service(&app, req(Method::GET, "/api/v1/sources", t, None)).await;
    let list: Value = test::read_body_json(resp).await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    let mut changed = neovim();
    changed["enabled"] = json!(false);
    changed["formats"] = json!(["apk"]);
    let resp = test::call_service(&app, req(Method::PUT, &uri, t, Some(changed))).await;
    assert_eq!(resp.status(), 200);
    let updated: Value = test::read_body_json(resp).await;
    assert_eq!(updated["enabled"], false);
    assert_eq!(updated["formats"], json!(["apk"]));

    let resp = test::call_service(&app, req(Method::DELETE, &uri, t, None)).await;
    assert_eq!(resp.status(), 204);
    let resp = test::call_service(&app, req(Method::GET, &uri, t, None)).await;
    assert_eq!(resp.status(), 404);
}

#[actix_web::test]
async fn invalid_input_is_rejected_with_a_message() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);
    let app = common::app(repo).await;

    for (field, value, message) in [
        ("formats", json!(["exe"]), "unknown package format"),
        ("formats", json!([]), "at least one package format"),
        (
            "includePattern",
            json!("("),
            "includePattern is not a valid regex",
        ),
        ("pollIntervalSecs", json!(10), "pollIntervalSecs"),
        ("owner", json!("a b"), "owner"),
    ] {
        let mut body = neovim();
        body[field] = value;
        let resp = test::call_service(
            &app,
            req(Method::POST, "/api/v1/sources", Some(&token), Some(body)),
        )
        .await;
        assert_eq!(resp.status(), 400, "{field}");
        let err: Value = test::read_body_json(resp).await;
        assert!(err["error"].as_str().unwrap().contains(message), "{err}");
    }

    let mut body = neovim();
    body["unexpected"] = json!(1);
    let resp = test::call_service(
        &app,
        req(Method::POST, "/api/v1/sources", Some(&token), Some(body)),
    )
    .await;
    assert_eq!(resp.status(), 400, "unknown fields are refused");
}

#[actix_web::test]
async fn a_repository_cannot_be_added_twice() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);
    let app = common::app(repo).await;
    let t = Some(token.as_str());

    test::call_service(
        &app,
        req(Method::POST, "/api/v1/sources", t, Some(neovim())),
    )
    .await;
    let resp = test::call_service(
        &app,
        req(Method::POST, "/api/v1/sources", t, Some(neovim())),
    )
    .await;
    assert_eq!(resp.status(), 409);
    let err: Value = test::read_body_json(resp).await;
    assert_eq!(err["error"], "this repository is already watched");
}

#[actix_web::test]
async fn permissions_follow_grants() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let reader = common::create_user(&repo, "reader", Role::User).await;
    let maintainer = common::create_user(&repo, "maintainer", Role::User).await;
    let nobody = common::create_user(&repo, "nobody", Role::User).await;
    grant(&repo, reader.id, Object::Instance, GrantLevel::Read).await;
    grant(&repo, maintainer.id, Object::Instance, GrantLevel::Maintain).await;
    let app = common::app(repo).await;

    let resp = test::call_service(
        &app,
        req(
            Method::POST,
            "/api/v1/sources",
            Some(&common::token(&admin)),
            Some(neovim()),
        ),
    )
    .await;
    let id = test::read_body_json::<Value, _>(resp).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let uri = format!("/api/v1/sources/{id}");

    let status =
        |method: Method, uri: String, user: &shelf_core::user::User, body: Option<Value>| {
            let token = common::token(user);
            let app = &app;
            async move {
                test::call_service(app, req(method, &uri, Some(&token), body))
                    .await
                    .status()
                    .as_u16()
            }
        };

    assert_eq!(status(Method::GET, uri.clone(), &reader, None).await, 200);
    assert_eq!(
        status(Method::PUT, uri.clone(), &reader, Some(neovim())).await,
        403
    );
    assert_eq!(
        status(Method::PUT, uri.clone(), &maintainer, Some(neovim())).await,
        200
    );
    // The list shows only what a user reads: nothing here.
    let resp = test::call_service(
        &app,
        req(
            Method::GET,
            "/api/v1/sources",
            Some(&common::token(&nobody)),
            None,
        ),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(test::read_body_json::<Value, _>(resp).await, json!([]));
    assert_eq!(
        status(Method::DELETE, uri.clone(), &nobody, None).await,
        403
    );
    // A missing source is a 403 for users without rights, never a 404.
    let missing = format!("/api/v1/sources/{}", Uuid::now_v7());
    assert_eq!(
        status(Method::GET, missing.clone(), &nobody, None).await,
        403
    );
    assert_eq!(status(Method::GET, missing, &reader, None).await, 404);

    let resp = test::call_service(&app, req(Method::GET, "/api/v1/sources", None, None)).await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
async fn only_those_who_may_create_a_source_point_it_elsewhere() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let source_maintainer = common::create_user(&repo, "scoped", Role::User).await;
    let maintainer = common::create_user(&repo, "maintainer", Role::User).await;
    grant(&repo, maintainer.id, Object::Instance, GrantLevel::Maintain).await;
    let admin_token = common::token(&admin);
    let resp = test::call_service(
        &common::app(repo.clone()).await,
        req(
            Method::POST,
            "/api/v1/sources",
            Some(&admin_token),
            Some(neovim()),
        ),
    )
    .await;
    let id: Uuid = test::read_body_json::<Value, _>(resp).await["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    grant(
        &repo,
        source_maintainer.id,
        Object::Source(id),
        GrantLevel::Maintain,
    )
    .await;
    let app = common::app(repo).await;
    let uri = format!("/api/v1/sources/{id}");
    let put = |user: &shelf_core::user::User, body: Value| {
        let token = common::token(user);
        let app = &app;
        let uri = uri.clone();
        async move {
            test::call_service(app, req(Method::PUT, &uri, Some(&token), Some(body)))
                .await
                .status()
                .as_u16()
        }
    };
    let elsewhere = |owner: &str| {
        let mut body = neovim();
        body["owner"] = json!(owner);
        body
    };

    let mut rules = neovim();
    rules["keepReleases"] = json!(2);
    assert_eq!(put(&source_maintainer, rules).await, 200);
    // Another case names the same repository on every forge: no move.
    assert_eq!(put(&source_maintainer, elsewhere("NeoVim")).await, 200);
    assert_eq!(put(&source_maintainer, elsewhere("acme")).await, 403);
    assert_eq!(put(&maintainer, elsewhere("acme")).await, 200);

    let resp = test::call_service(
        &app,
        test::TestRequest::put()
            .uri(&format!("{uri}/recipe"))
            .insert_header(("authorization", format!("Bearer {admin_token}")))
            .set_json(json!({
                "packageName": "tool",
                "description": "A tool",
                "license": "MIT",
                "assets": [{ "pattern": "linux_amd64\\.tar\\.gz$", "architecture": "amd64" }],
            }))
            .to_request(),
    )
    .await;
    assert!(resp.status().is_success(), "{}", resp.status());
    // FORGESHELF_RECIPES=admins: the recipe would package another binary.
    assert_eq!(put(&maintainer, elsewhere("other")).await, 403);
    assert_eq!(put(&admin, elsewhere("other")).await, 200);

    let source = test::call_service(&app, req(Method::GET, &uri, Some(&admin_token), None)).await;
    let source: Value = test::read_body_json(source).await;
    assert_eq!(source["owner"], "other");
}

#[actix_web::test]
async fn private_repositories_make_private_sources_unless_told_otherwise() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);
    let forge = std::sync::Arc::new(common::FileForge::default());
    *forge.repos.lock().unwrap() = [
        ("secret", true),
        ("hidden", true),
        ("open", false),
        ("tool", false),
        ("open2", false),
        ("open3", false),
    ]
    .map(|(name, private)| shelf_forge::RepoSummary {
        owner: "acme".into(),
        repo: name.into(),
        description: None,
        stars: 0,
        private,
    })
    .to_vec();
    let cache = common::test_cache(&repo, forge.clone());
    let app = common::app_full(repo, None, cache, forge).await;
    let create = |owner: &str, repo: &str, private: Option<bool>| {
        let mut body = json!({"owner": owner, "repo": repo, "formats": ["deb"]});
        if let Some(private) = private {
            body["private"] = json!(private);
        }
        let app = &app;
        let token = token.clone();
        async move {
            let resp = test::call_service(
                app,
                req(Method::POST, "/api/v1/sources", Some(&token), Some(body)),
            )
            .await;
            assert_eq!(resp.status(), 201);
            test::read_body_json::<Value, _>(resp).await
        }
    };

    assert_eq!(create("acme", "secret", None).await["private"], true);
    assert_eq!(create("acme", "open", None).await["private"], false);
    assert_eq!(
        create("acme", "unknown", None).await["private"],
        true,
        "the forge cannot tell"
    );
    assert_eq!(create("acme", "other", Some(true)).await["private"], true);

    // Moved, a public source follows the forge's answer for the new repository.
    let open = create("acme", "tool", None).await;
    let uri = format!("/api/v1/sources/{}", open["id"].as_str().unwrap());
    let resp = test::call_service(
        &app,
        req(
            Method::PUT,
            &uri,
            Some(&token),
            Some(json!({"owner": "acme", "repo": "open2", "formats": ["deb"]})),
        ),
    )
    .await;
    assert_eq!(
        test::read_body_json::<Value, _>(resp).await["private"],
        false
    );
    let resp = test::call_service(
        &app,
        req(
            Method::PUT,
            &uri,
            Some(&token),
            Some(json!({"owner": "acme", "repo": "hidden", "formats": ["deb"]})),
        ),
    )
    .await;
    assert_eq!(
        test::read_body_json::<Value, _>(resp).await["private"],
        true
    );
    let resp = test::call_service(
        &app,
        req(
            Method::PUT,
            &uri,
            Some(&token),
            Some(json!({"owner": "acme", "repo": "hidden", "formats": ["rpm"]})),
        ),
    )
    .await;
    assert_eq!(
        test::read_body_json::<Value, _>(resp).await["private"],
        true,
        "left out, it stays"
    );
    let put = |uri: String, repo: &str| {
        let app = &app;
        let token = token.clone();
        let body = json!({"owner": "acme", "repo": repo, "formats": ["deb"]});
        async move {
            let resp =
                test::call_service(app, req(Method::PUT, &uri, Some(&token), Some(body))).await;
            assert_eq!(resp.status(), 200);
            test::read_body_json::<Value, _>(resp).await["private"].clone()
        }
    };
    assert_eq!(
        put(uri.clone(), "open3").await,
        true,
        "a private source moved to a public repository stays private"
    );
    let public = create("acme", "pub", Some(false)).await;
    let public_uri = format!("/api/v1/sources/{}", public["id"].as_str().unwrap());
    assert_eq!(
        put(public_uri, "nowhere").await,
        true,
        "moved to a repository the forge cannot tell about"
    );
}

#[actix_web::test]
async fn only_instance_maintainers_change_whether_a_source_is_private() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let scoped = common::create_user(&repo, "scoped", Role::User).await;
    let maintainer = common::create_user(&repo, "maintainer", Role::User).await;
    grant(&repo, maintainer.id, Object::Instance, GrantLevel::Maintain).await;
    let mut body = neovim();
    body["private"] = json!(true);
    let resp = test::call_service(
        &common::app(repo.clone()).await,
        req(
            Method::POST,
            "/api/v1/sources",
            Some(&common::token(&admin)),
            Some(body.clone()),
        ),
    )
    .await;
    let id: Uuid = test::read_body_json::<Value, _>(resp).await["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    grant(&repo, scoped.id, Object::Source(id), GrantLevel::Maintain).await;
    let app = common::app(repo).await;
    let uri = format!("/api/v1/sources/{id}");
    let put = |user: &shelf_core::user::User, body: Value| {
        let token = common::token(user);
        let app = &app;
        let uri = uri.clone();
        async move {
            test::call_service(app, req(Method::PUT, &uri, Some(&token), Some(body)))
                .await
                .status()
                .as_u16()
        }
    };

    assert_eq!(put(&scoped, body.clone()).await, 200, "unchanged");
    assert_eq!(put(&scoped, neovim()).await, 200, "left out: unchanged");
    let mut public = neovim();
    public["private"] = json!(false);
    assert_eq!(put(&scoped, public.clone()).await, 403);
    assert_eq!(put(&maintainer, public).await, 200);
}

#[actix_web::test]
async fn polls_are_queued_on_creation_and_on_demand() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);
    let (trigger, mut requests) = shelf_http::worker::PollTrigger::channel();
    let app = common::app_with_trigger(repo, Some(trigger)).await;
    let t = Some(token.as_str());

    let resp = test::call_service(
        &app,
        req(Method::POST, "/api/v1/sources", t, Some(neovim())),
    )
    .await;
    let id: Uuid = test::read_body_json::<Value, _>(resp).await["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        requests.try_recv().unwrap(),
        id,
        "first poll queued on creation"
    );

    let uri = format!("/api/v1/sources/{id}/poll");
    let resp = test::call_service(&app, req(Method::POST, &uri, t, None)).await;
    assert_eq!(resp.status(), 202);
    assert_eq!(requests.try_recv().unwrap(), id);

    let mut disabled = neovim();
    disabled["enabled"] = json!(false);
    test::call_service(
        &app,
        req(
            Method::PUT,
            &format!("/api/v1/sources/{id}"),
            t,
            Some(disabled),
        ),
    )
    .await;
    let resp = test::call_service(&app, req(Method::POST, &uri, t, None)).await;
    assert_eq!(resp.status(), 409, "disabled sources are not polled");
}

#[actix_web::test]
async fn polling_on_demand_needs_the_worker() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);
    let app = common::app(repo).await;
    let t = Some(token.as_str());
    let resp = test::call_service(
        &app,
        req(Method::POST, "/api/v1/sources", t, Some(neovim())),
    )
    .await;
    let id = test::read_body_json::<Value, _>(resp).await["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let resp = test::call_service(
        &app,
        req(Method::POST, &format!("/api/v1/sources/{id}/poll"), t, None),
    )
    .await;
    assert_eq!(resp.status(), 503);
}

#[actix_web::test]
async fn stored_releases_are_listed_newest_first() {
    use shelf_core::model::PackageFormat;
    use shelf_core::package::{PackageSummary, ParsedMeta};
    use shelf_core::release::{AssetData, ReleaseData};
    use shelf_core::repository::{PackageMetaRepository, ReleaseRepository};

    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);
    let app = common::app(repo.clone()).await;
    let t = Some(token.as_str());
    let resp = test::call_service(
        &app,
        req(Method::POST, "/api/v1/sources", t, Some(neovim())),
    )
    .await;
    let id: Uuid = test::read_body_json::<Value, _>(resp).await["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let release = |n: i64| ReleaseData {
        forge_release_id: n.to_string(),
        tag: format!("v0.{n}"),
        name: None,
        prerelease: false,
        published_at: Utc::now() - chrono::Duration::days(10 - n),
        assets: vec![
            AssetData {
                forge_asset_id: format!("a{n}"),
                name: format!("nvim-0.{n}.deb"),
                size: 10,
                sha256: n.to_string().repeat(64),
                sha256_claimed: false,
                download_url: format!("https://example.test/{n}.deb"),
                content_type: None,
                format: PackageFormat::Deb,
            },
            AssetData {
                forge_asset_id: format!("apk{n}"),
                name: format!("nvim-0.{n}.apk"),
                size: 10,
                sha256: "f".repeat(64),
                sha256_claimed: false,
                download_url: format!("https://example.test/{n}.apk"),
                content_type: None,
                format: PackageFormat::Apk,
            },
        ],
    };
    repo.sync_releases(id, vec![release(1), release(2)])
        .await
        .unwrap();
    let versions = shelf_formats::parser_versions();
    let key = |n: i64| {
        versions
            .key(PackageFormat::Deb, &n.to_string().repeat(64), id)
            .unwrap()
    };
    repo.store_package_meta(
        &key(2),
        ParsedMeta {
            summary: PackageSummary {
                name: "neovim".into(),
                version: "0.2".into(),
                arch: "amd64".into(),
            },
            data: "{}".into(),
        },
    )
    .await
    .unwrap();
    repo.record_index_failure(&key(1), "not an ar archive", false, Utc::now())
        .await
        .unwrap();

    let resp = test::call_service(
        &app,
        req(
            Method::GET,
            &format!("/api/v1/sources/{id}/releases"),
            t,
            None,
        ),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    let tags: Vec<_> = body
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["tag"].as_str().unwrap())
        .collect();
    assert_eq!(tags, ["v0.2", "v0.1"]);
    // Assets by name: the .apk first, then the .deb.
    let deb = &body[0]["assets"][1];
    assert_eq!(deb["format"], "deb");
    assert_eq!(deb["sha256"], "2".repeat(64));
    assert_eq!(
        deb["index"],
        serde_json::json!({"status": "indexed", "package": "neovim", "version": "0.2", "arch": "amd64"})
    );
    // Android packages have a parser: waiting for the indexer.
    assert_eq!(body[0]["assets"][0]["index"]["status"], "pending");
    assert_eq!(
        body[1]["assets"][1]["index"],
        serde_json::json!({"status": "failed", "error": "not an ar archive", "retryAt": null})
    );

    let missing = format!("/api/v1/sources/{}/releases", Uuid::now_v7());
    assert_eq!(
        test::call_service(&app, req(Method::GET, &missing, t, None))
            .await
            .status(),
        404
    );
}

#[actix_web::test]
async fn sources_are_created_on_a_configured_forge() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", shelf_core::model::Role::Admin).await;
    let token = common::token(&admin);
    let app = common::app(repo).await;
    let req = |method: actix_web::http::Method, uri: &str, body: Option<serde_json::Value>| {
        let mut r = actix_web::test::TestRequest::default()
            .method(method)
            .uri(uri)
            .insert_header(("Authorization", format!("Bearer {token}")));
        if let Some(body) = body {
            r = r.set_json(body);
        }
        r.to_request()
    };
    let resp = actix_web::test::call_service(
        &app,
        req(actix_web::http::Method::GET, "/api/v1/forges", None),
    )
    .await;
    let forges: serde_json::Value = actix_web::test::read_body_json(resp).await;
    assert_eq!(forges[0]["name"], "GitHub");
    assert_eq!(forges[0]["kind"], "github");
    assert_eq!(forges[0]["webUrl"], "https://github.com");

    let body = |forge: &str| serde_json::json!({"forge": forge, "owner": "cli", "repo": "cli", "formats": ["deb"]});
    let resp = actix_web::test::call_service(
        &app,
        req(
            actix_web::http::Method::POST,
            "/api/v1/sources",
            Some(body("nowhere")),
        ),
    )
    .await;
    assert_eq!(resp.status(), 400);
    let resp = actix_web::test::call_service(
        &app,
        req(
            actix_web::http::Method::POST,
            "/api/v1/sources",
            Some(body("github")),
        ),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let source: serde_json::Value = actix_web::test::read_body_json(resp).await;
    assert_eq!(source["forgeId"], forges[0]["id"]);
}

/// A move onto a repository already watched, asking to make the source
/// private, is refused and changes nothing: the source stays public.
#[actix_web::test]
async fn a_refused_move_leaves_the_source_public() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);
    let app = common::app(repo).await;
    let t = Some(token.as_str());
    let mut body = neovim();
    body["private"] = json!(false);
    let resp = test::call_service(
        &app,
        req(Method::POST, "/api/v1/sources", t, Some(body.clone())),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    assert_eq!(created["private"], false);
    let uri = format!("/api/v1/sources/{}", created["id"].as_str().unwrap());
    let mut other = body.clone();
    other["repo"] = json!("taken");
    let resp = test::call_service(&app, req(Method::POST, "/api/v1/sources", t, Some(other))).await;
    assert_eq!(resp.status(), 201);

    let mut moved = body;
    moved["repo"] = json!("taken");
    moved["private"] = json!(true);
    let resp = test::call_service(&app, req(Method::PUT, &uri, t, Some(moved))).await;
    assert_eq!(resp.status(), 409);
    let resp = test::call_service(&app, req(Method::GET, &uri, t, None)).await;
    let kept: Value = test::read_body_json(resp).await;
    assert_eq!(
        (kept["repo"].clone(), kept["private"].clone()),
        (json!("neovim"), json!(false))
    );
}

/// A `PUT` carrying the `updatedAt` it edited: refused once the source
/// changed since, so a stale form never points it back.
#[actix_web::test]
async fn a_stale_update_is_refused() {
    let repo = common::repo().await;
    let admin = common::create_user(&repo, "admin", Role::Admin).await;
    let token = common::token(&admin);
    let app = common::app(repo).await;
    let t = Some(token.as_str());
    let mut body = neovim();
    body["private"] = json!(false);
    let resp = test::call_service(
        &app,
        req(Method::POST, "/api/v1/sources", t, Some(body.clone())),
    )
    .await;
    assert_eq!(resp.status(), 201);
    let read: Value = test::read_body_json(resp).await;
    let uri = format!("/api/v1/sources/{}", read["id"].as_str().unwrap());

    let mut moved = body.clone();
    moved["repo"] = json!("moved");
    moved["updatedAt"] = read["updatedAt"].clone();
    let resp = test::call_service(&app, req(Method::PUT, &uri, t, Some(moved))).await;
    assert_eq!(resp.status(), 200);
    let current: Value = test::read_body_json(resp).await;

    let mut stale = body.clone();
    stale["updatedAt"] = read["updatedAt"].clone();
    let resp = test::call_service(&app, req(Method::PUT, &uri, t, Some(stale))).await;
    assert_eq!(resp.status(), 409);
    let error: Value = test::read_body_json(resp).await;
    assert_eq!(
        error["error"],
        json!("the source was changed meanwhile, reload and retry")
    );
    let resp = test::call_service(&app, req(Method::GET, &uri, t, None)).await;
    let kept: Value = test::read_body_json(resp).await;
    assert_eq!(kept["repo"], json!("moved"));
    assert_eq!(kept["updatedAt"], current["updatedAt"]);

    let mut fresh = body;
    fresh["repo"] = json!("moved");
    fresh["enabled"] = json!(false);
    fresh["updatedAt"] = kept["updatedAt"].clone();
    let resp = test::call_service(&app, req(Method::PUT, &uri, t, Some(fresh))).await;
    assert_eq!(resp.status(), 200);
}
