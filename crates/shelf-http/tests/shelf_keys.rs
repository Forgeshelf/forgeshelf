//! A shelf signing with a key of its own.

mod common;

use actix_web::http::Method;
use actix_web::test;
use pgp::composed::{CleartextSignedMessage, Deserializable, SignedPublicKey};
use serde_json::Value;
use shelf_core::model::{Role, ShelfFormat, Visibility};
use shelf_core::repository::ShelfRepository;
use shelf_core::shelf::ShelfInput;

async fn body(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    uri: &str,
) -> String {
    let resp = test::call_service(app, test::TestRequest::get().uri(uri).to_request()).await;
    assert_eq!(resp.status(), 200, "{uri}");
    String::from_utf8_lossy(&test::read_body(resp).await).into_owned()
}

#[actix_web::test]
async fn a_shelf_gets_its_own_key_then_goes_back_to_the_instance_one() {
    let repo = common::repo().await;
    let input = || ShelfInput {
        name: "Team".into(),
        visibility: Visibility::Public,
        auto_include: true,
        source_ids: vec![],
    };
    let team = repo
        .create_shelf(ShelfFormat::Apt, "team", input())
        .await
        .unwrap();
    let mobile = repo
        .create_shelf(ShelfFormat::Fdroid, "mobile", input())
        .await
        .unwrap();
    let admin = common::token(&common::create_user(&repo, "admin", Role::Admin).await);
    let viewer = common::token(&common::create_user(&repo, "viewer", Role::User).await);
    let app = common::app(repo.clone()).await;
    let call = |method: Method, uri: String, token: &str| {
        test::TestRequest::default()
            .method(method)
            .uri(&uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request()
    };
    let key_uri = format!("/api/v1/shelves/{}/signing-key", team.id);
    assert_eq!(
        test::call_service(&app, call(Method::POST, key_uri.clone(), &viewer))
            .await
            .status(),
        403
    );
    let resp = test::call_service(&app, call(Method::POST, key_uri.clone(), &admin)).await;
    assert_eq!(resp.status(), 200);
    let view: Value = test::read_body_json(resp).await;
    assert!(view["ownKey"]["fingerprint"].is_string());

    // Its own public key, and metadata signed with it.
    let instance_key = body(&app, "/apt/public.key").await;
    let own_key = body(&app, "/s/team/apt/public.key").await;
    assert_ne!(own_key, instance_key);
    let (public, _) = SignedPublicKey::from_string(&own_key).unwrap();
    let (in_release, _) = CleartextSignedMessage::from_string(
        &body(&app, "/s/team/apt/dists/stable/InRelease").await,
    )
    .unwrap();
    in_release.verify(&public).unwrap();

    // Back to the instance key.
    let resp = test::call_service(&app, call(Method::DELETE, key_uri.clone(), &admin)).await;
    let view: Value = test::read_body_json(resp).await;
    assert!(view["ownKey"].is_null());
    assert_eq!(body(&app, "/s/team/apt/public.key").await, instance_key);
    let (instance, _) = SignedPublicKey::from_string(&instance_key).unwrap();
    let (in_release, _) = CleartextSignedMessage::from_string(
        &body(&app, "/s/team/apt/dists/stable/InRelease").await,
    )
    .unwrap();
    in_release.verify(&instance).unwrap();
    assert_eq!(
        test::call_service(&app, call(Method::DELETE, key_uri, &admin))
            .await
            .status(),
        404
    );

    // F-Droid: its own certificate.
    let resp = test::call_service(
        &app,
        call(
            Method::POST,
            format!("/api/v1/shelves/{}/signing-key", mobile.id),
            &admin,
        ),
    )
    .await;
    let view: Value = test::read_body_json(resp).await;
    assert_eq!(view["ownKey"]["algorithm"], "rsa3072");
    assert_ne!(
        view["ownKey"]["fingerprint"].as_str().unwrap(),
        common::test_key().jar.fingerprint()
    );
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/s/mobile/fdroid/repo/entry.jar")
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
}
