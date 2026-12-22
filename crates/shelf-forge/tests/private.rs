//! Assets of private repositories: through the API with the token, then
//! the signed URL without it.

use futures_util::TryStreamExt;
use shelf_forge::{Forge, ForgeError, GitHub, SourceOrigin};
use wiremock::matchers::{header, header_exists, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn file() -> Vec<u8> {
    (0..10_000u32).map(|i| (i % 251) as u8).collect()
}

/// A private repository: the web download URL answers 404, the API knows
/// the asset and redirects to a signed URL on the same host (so only the
/// client's own care keeps the token from following the redirect).
async fn private_repo() -> MockServer {
    let server = MockServer::start().await;
    let base = server.uri();
    Mock::given(path("/o/r/releases/download/v1/tool%2B1.deb"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/releases/tags/v1"))
        .and(header("authorization", "Bearer s3cret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "assets": [
                {"name": "other.deb", "url": format!("{base}/repos/o/r/releases/assets/1")},
                {"name": "tool+1.deb", "url": format!("{base}/repos/o/r/releases/assets/2")},
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/releases/assets/2"))
        .and(header("authorization", "Bearer s3cret"))
        .and(header("accept", "application/octet-stream"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{base}/signed/tool.deb?sig=abc")),
        )
        .mount(&server)
        .await;
    // The signed URL refuses requests carrying the token.
    Mock::given(path("/signed/tool.deb"))
        .and(header_exists("authorization"))
        .respond_with(ResponseTemplate::new(500))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(path("/signed/tool.deb"))
        .and(header_exists("range"))
        .respond_with(
            ResponseTemplate::new(206)
                .insert_header("content-range", "bytes 0-99/10000")
                .set_body_bytes(file()[..100].to_vec()),
        )
        .with_priority(2)
        .mount(&server)
        .await;
    Mock::given(path("/signed/tool.deb"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(file()))
        .with_priority(3)
        .mount(&server)
        .await;
    server
}

fn origin() -> SourceOrigin {
    SourceOrigin::new(Default::default(), "O", "r")
}

fn url(server: &MockServer) -> String {
    format!("{}/o/r/releases/download/v1/tool%2B1.deb", server.uri())
}

#[tokio::test]
async fn private_assets_download_through_the_api_without_leaking_the_token() {
    let server = private_repo().await;
    let forge = GitHub::new(&server.uri(), Some("s3cret".into())).unwrap();
    let download = forge.download(&origin(), &url(&server)).await.unwrap();
    let chunks: Vec<_> = download.body.try_collect().await.unwrap();
    assert_eq!(chunks.concat(), file());

    for r in server.received_requests().await.unwrap() {
        let has_token = r.headers.get("authorization").is_some();
        let api = r.url.path().starts_with("/repos/");
        assert_eq!(
            has_token, api,
            "token sent to {} only if an API path",
            r.url
        );
        assert!(!r.url.as_str().contains("s3cret"), "token in {}", r.url);
    }
}

#[tokio::test]
async fn private_package_headers_are_read_through_the_signed_url() {
    let server = private_repo().await;
    let forge = GitHub::new(&server.uri(), Some("s3cret".into())).unwrap();
    let reader = forge.range_reader(&origin(), &url(&server));
    assert_eq!(reader.read_at(0, 100).await.unwrap(), file()[..100]);
    // The signed URL is reused: no second trip through the API.
    reader.read_at(0, 100).await.unwrap();
    let api_calls = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path().starts_with("/repos/"))
        .count();
    assert_eq!(api_calls, 2, "one release lookup, one asset redirect");
}

#[tokio::test]
async fn without_a_token_a_private_asset_is_not_found() {
    let server = private_repo().await;
    let forge = GitHub::new(&server.uri(), None).unwrap();
    assert!(matches!(
        forge.download(&origin(), &url(&server)).await.err(),
        Some(ForgeError::NotFound)
    ));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "no API call without a token");
}

#[tokio::test]
async fn an_asset_missing_from_the_release_is_not_found() {
    let server = private_repo().await;
    let forge = GitHub::new(&server.uri(), Some("s3cret".into())).unwrap();
    let missing = format!("{}/o/r/releases/download/v1/nope.deb", server.uri());
    Mock::given(path("/o/r/releases/download/v1/nope.deb"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    assert!(matches!(
        forge.download(&origin(), &missing).await.err(),
        Some(ForgeError::NotFound)
    ));
}

/// Another repository's release URL, in a source's release: read
/// anonymously, never through the API with the token.
#[tokio::test]
async fn the_token_never_reads_another_repository_s_assets() {
    let server = private_repo().await;
    let forge = GitHub::new(&server.uri(), Some("s3cret".into())).unwrap();
    let other = SourceOrigin::new(Default::default(), "attacker", "r");
    assert!(matches!(
        forge.download(&other, &url(&server)).await.err(),
        Some(ForgeError::NotFound)
    ));
    assert!(
        forge
            .range_reader(&other, &url(&server))
            .read_at(0, 100)
            .await
            .is_err()
    );
    let api_calls = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path().starts_with("/repos/"))
        .count();
    assert_eq!(api_calls, 0, "no API call for another repository");
}
