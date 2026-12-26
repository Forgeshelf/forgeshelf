//! Instance signing key: loading at startup and the public endpoints.

mod common;

use actix_web::http::Method;
use actix_web::test;
use serde_json::Value;
use shelf_core::repository::SigningKeyRepository;
use shelf_http::config::{Config, Secret};
use shelf_http::signing::load_instance_key;

fn config(vars: &[(&str, &str)]) -> Config {
    let mut all = vec![
        ("DATABASE_URL", "sqlite::memory:"),
        ("JWT_SECRET", common::JWT_SECRET),
    ];
    all.extend_from_slice(vars);
    Config::from_lookup(|key| {
        all.iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| (*v).to_owned())
    })
    .unwrap()
}

#[actix_web::test]
async fn a_key_is_generated_once_then_reused() {
    let repo = common::repo().await;
    let cfg = config(&[("FORGESHELF_SIGNING_KEY_PASSPHRASE", "hunter2")]);
    let first = load_instance_key(&repo, &cfg).await.unwrap();
    let again = load_instance_key(&repo, &cfg).await.unwrap();
    assert_eq!(first.signer.fingerprint(), again.signer.fingerprint());
    // The F-Droid key too: clients pin its fingerprint.
    assert_eq!(first.jar.fingerprint(), again.jar.fingerprint());
    let jar = repo.instance_jar_signing_key().await.unwrap().unwrap();
    assert!(jar.secret_key.contains("BEGIN ENCRYPTED PRIVATE KEY"));
    assert!(jar.public_key.contains("BEGIN CERTIFICATE"));
    assert_eq!(jar.fingerprint, first.jar.fingerprint());

    // Stored protected: the passphrase is needed to load it.
    let stored = repo.instance_signing_key().await.unwrap().unwrap();
    assert!(stored.secret_key.contains("BEGIN PGP PRIVATE KEY BLOCK"));
    let err = load_instance_key(&repo, &config(&[])).await.err().unwrap();
    assert!(err.contains("passphrase"), "{err}");
}

#[actix_web::test]
async fn a_passphrase_set_later_protects_the_stored_key() {
    let repo = common::repo().await;
    let first = load_instance_key(&repo, &config(&[])).await.unwrap();
    let stored = repo.instance_signing_key().await.unwrap().unwrap();
    assert!(!shelf_signing::Signer::is_protected(&stored.secret_key).unwrap());

    let cfg = config(&[("FORGESHELF_SIGNING_KEY_PASSPHRASE", "hunter2")]);
    let again = load_instance_key(&repo, &cfg).await.unwrap();
    assert_eq!(again.signer.fingerprint(), first.signer.fingerprint());
    assert_eq!(again.created_at.timestamp(), first.created_at.timestamp());
    let stored = repo.instance_signing_key().await.unwrap().unwrap();
    assert!(shelf_signing::Signer::is_protected(&stored.secret_key).unwrap());
}

#[actix_web::test]
async fn a_passphrase_set_later_protects_the_stored_copy_of_a_key_file() {
    let repo = common::repo().await;
    let imported = shelf_signing::Signer::generate("ops <ops@example.test>").unwrap();
    let dir = std::env::temp_dir().join(format!("forgeshelf-key-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("key.asc");
    std::fs::write(&path, imported.export_secret(None).unwrap()).unwrap();

    let mut cfg = config(&[]);
    cfg.signing_key_file = Some(path.to_string_lossy().into_owned());
    let first = load_instance_key(&repo, &cfg).await.unwrap();
    let stored = repo.instance_signing_key().await.unwrap().unwrap();
    assert!(!shelf_signing::Signer::is_protected(&stored.secret_key).unwrap());

    cfg.signing_key_passphrase = Some(Secret("hunter2".into()));
    let again = load_instance_key(&repo, &cfg).await.unwrap();
    assert_eq!(again.signer.fingerprint(), imported.fingerprint());
    assert_eq!(again.created_at.timestamp(), first.created_at.timestamp());
    let stored = repo.instance_signing_key().await.unwrap().unwrap();
    assert!(shelf_signing::Signer::is_protected(&stored.secret_key).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[actix_web::test]
async fn a_key_file_replaces_the_stored_key() {
    let repo = common::repo().await;
    let generated = load_instance_key(&repo, &config(&[])).await.unwrap();

    let imported = shelf_signing::Signer::generate("ops <ops@example.test>").unwrap();
    let dir = std::env::temp_dir().join(format!("forgeshelf-key-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("key.asc");
    std::fs::write(&path, imported.export_secret(Some("s3cret")).unwrap()).unwrap();

    let mut cfg = config(&[]);
    cfg.signing_key_file = Some(path.to_string_lossy().into_owned());
    cfg.signing_key_passphrase = Some(Secret("s3cret".into()));
    let loaded = load_instance_key(&repo, &cfg).await.unwrap();
    assert_eq!(loaded.signer.fingerprint(), imported.fingerprint());
    assert_ne!(loaded.signer.fingerprint(), generated.signer.fingerprint());
    assert_eq!(
        repo.instance_signing_key()
            .await
            .unwrap()
            .unwrap()
            .fingerprint,
        imported.fingerprint()
    );

    cfg.signing_key_passphrase = None;
    assert!(load_instance_key(&repo, &cfg).await.is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[actix_web::test]
async fn the_public_key_is_served_anonymously() {
    let app = common::app(common::repo().await).await;
    let key = common::test_key();

    let resp = test::call_service(
        &app,
        test::TestRequest::default()
            .method(Method::GET)
            .uri("/api/v1/signing-key")
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["fingerprint"], key.signer.fingerprint());
    assert_eq!(body["algorithm"], "ed25519");
    assert!(
        body["publicKey"]
            .as_str()
            .unwrap()
            .contains("BEGIN PGP PUBLIC KEY BLOCK")
    );
    assert!(body.get("secretKey").is_none());

    for path in ["/apt/public.key", "/rpm/public.key"] {
        let resp = test::call_service(&app, test::TestRequest::get().uri(path).to_request()).await;
        assert_eq!(resp.status(), 200, "{path}");
        assert_eq!(
            resp.headers().get("content-type").unwrap(),
            "application/pgp-keys"
        );
        let text = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
        assert_eq!(text, key.signer.public_key_armored());
    }
}
