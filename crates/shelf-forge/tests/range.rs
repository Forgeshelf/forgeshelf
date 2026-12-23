//! Ranged asset reads against a local HTTP server.

use shelf_core::range::{LadderReader, RangeError, RangeReader};
use shelf_forge::{Forge, GitHub};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// The servers listen on 127.0.0.1: it stands for a public host here.
fn loopback() -> shelf_forge::Guard {
    shelf_forge::Guard::strict().exempting("127.0.0.1")
}

fn file() -> Vec<u8> {
    (0..10_000u32).map(|i| (i % 251) as u8).collect()
}

fn partial(offset: usize, len: usize) -> ResponseTemplate {
    let data = file();
    let end = (offset + len).min(data.len());
    ResponseTemplate::new(206)
        .insert_header(
            "content-range",
            format!("bytes {offset}-{}/{}", end - 1, data.len()),
        )
        .set_body_bytes(data[offset..end].to_vec())
}

fn reader(server: &MockServer, asset: &str) -> Box<dyn RangeReader> {
    let forge =
        GitHub::with_guard("http://unused.invalid", Some("secret".into()), loopback()).unwrap();
    forge.range_reader(
        &shelf_forge::SourceOrigin::new(Default::default(), "o", "r"),
        &format!("{}{asset}", server.uri()),
    )
}

#[tokio::test]
async fn partial_content_is_returned() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/pkg.deb"))
        .and(header("range", "bytes=100-199"))
        .and(header("accept-encoding", "identity"))
        .respond_with(partial(100, 100))
        .expect(1)
        .mount(&server)
        .await;

    let bytes = reader(&server, "/pkg.deb").read_at(100, 100).await.unwrap();
    assert_eq!(bytes, file()[100..200]);
}

#[tokio::test]
async fn the_token_is_never_sent_with_asset_downloads() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/pkg.deb"))
        .respond_with(partial(0, 10))
        .mount(&server)
        .await;

    reader(&server, "/pkg.deb").read_at(0, 10).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert!(requests[0].headers.get("authorization").is_none());
}

#[tokio::test]
async fn redirects_are_followed_once_then_the_signed_url_is_reused() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/releases/download/v1/pkg.deb"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/cdn/signed", server.uri())),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cdn/signed"))
        .and(header("range", "bytes=0-99"))
        .respond_with(partial(0, 100))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cdn/signed"))
        .and(header("range", "bytes=100-299"))
        .respond_with(partial(100, 200))
        .expect(1)
        .mount(&server)
        .await;

    let reader = reader(&server, "/releases/download/v1/pkg.deb");
    assert_eq!(reader.read_at(0, 100).await.unwrap(), file()[..100]);
    assert_eq!(reader.read_at(100, 200).await.unwrap(), file()[100..300]);
}

#[tokio::test]
async fn an_expired_signed_url_is_resolved_again() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/download"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/cdn/signed", server.uri())),
        )
        .expect(2)
        .mount(&server)
        .await;
    // First request through the redirect, then the cached URL has expired,
    // then the fresh redirect works again.
    Mock::given(method("GET"))
        .and(path("/cdn/signed"))
        .respond_with(partial(0, 10))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cdn/signed"))
        .respond_with(ResponseTemplate::new(403))
        .up_to_n_times(1)
        .with_priority(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cdn/signed"))
        .respond_with(partial(10, 10))
        .with_priority(3)
        .mount(&server)
        .await;

    let reader = reader(&server, "/download");
    assert_eq!(reader.read_at(0, 10).await.unwrap(), file()[..10]);
    assert_eq!(reader.read_at(10, 10).await.unwrap(), file()[10..20]);
}

#[tokio::test]
async fn servers_ignoring_range_are_sliced() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/pkg.rpm"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(file()))
        .mount(&server)
        .await;

    let bytes = reader(&server, "/pkg.rpm")
        .read_at(9_990, 100)
        .await
        .unwrap();
    assert_eq!(bytes, file()[9_990..]);
}

#[tokio::test]
async fn reading_past_the_end_returns_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/pkg.deb"))
        .respond_with(ResponseTemplate::new(416).insert_header("content-range", "bytes */10000"))
        .mount(&server)
        .await;

    let bytes = reader(&server, "/pkg.deb")
        .read_at(20_000, 10)
        .await
        .unwrap();
    assert!(bytes.is_empty());
}

#[tokio::test]
async fn errors_are_classified() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/gone.deb"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/busy.deb"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/shifted.deb"))
        .respond_with(partial(50, 10))
        .mount(&server)
        .await;

    assert_eq!(
        reader(&server, "/gone.deb").read_at(0, 10).await,
        Err(RangeError::NotFound)
    );
    let busy = reader(&server, "/busy.deb")
        .read_at(0, 10)
        .await
        .unwrap_err();
    assert!(busy.is_transient(), "{busy:?}");
    assert!(matches!(
        reader(&server, "/shifted.deb").read_at(0, 10).await,
        Err(RangeError::Protocol(_))
    ));
}

#[tokio::test]
async fn a_ladder_over_http_reads_a_header_in_one_request() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/pkg.deb"))
        .and(header("range", "bytes=0-4095"))
        .respond_with(partial(0, 4096))
        .expect(1)
        .mount(&server)
        .await;

    let mut ladder = LadderReader::with_steps(reader(&server, "/pkg.deb"), &[4096, 8192]);
    assert_eq!(ladder.read(0, 8).await.unwrap(), &file()[..8]);
    assert_eq!(ladder.read(1000, 60).await.unwrap(), &file()[1000..1060]);
    assert_eq!(ladder.requests(), 1);
}

/// Real GitHub download: redirect to the release-assets CDN, `Range` kept.
/// `cargo test -p shelf-forge --test range -- --ignored`
#[tokio::test]
#[ignore = "needs network access to github.com"]
async fn live_github_asset_header() {
    let url = "https://github.com/sharkdp/bat/releases/download/v0.25.0/bat_0.25.0_amd64.deb";
    let forge = GitHub::new("https://api.github.com", None).unwrap();
    let mut ladder = LadderReader::new(forge.range_reader(
        &shelf_forge::SourceOrigin::new(Default::default(), "o", "r"),
        url,
    ));
    assert_eq!(ladder.read(0, 8).await.unwrap(), b"!<arch>\n");
    // ar member header right after the magic: "debian-binary".
    assert_eq!(&ladder.read(8, 13).await.unwrap(), b"debian-binary");
    assert_eq!(ladder.requests(), 1);
}

#[tokio::test]
async fn downloads_stream_the_whole_asset_through_redirects() {
    use futures_util::TryStreamExt;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/download"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", format!("{}/cdn", server.uri())),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/cdn"))
        .and(header("accept-encoding", "identity"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(file()))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/gone"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let forge =
        GitHub::with_guard("http://unused.invalid", Some("secret".into()), loopback()).unwrap();
    let download = forge
        .download(
            &shelf_forge::SourceOrigin::new(Default::default(), "o", "r"),
            &format!("{}/download", server.uri()),
        )
        .await
        .unwrap();
    assert_eq!(download.content_length, Some(10_000));
    let chunks: Vec<_> = download.body.try_collect().await.unwrap();
    assert_eq!(chunks.concat(), file());
    // The token never goes to the download host.
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|r| r.headers.get("authorization").is_none())
    );

    assert!(matches!(
        forge
            .download(
                &shelf_forge::SourceOrigin::new(Default::default(), "o", "r"),
                &format!("{}/gone", server.uri())
            )
            .await
            .err(),
        Some(shelf_forge::ForgeError::NotFound)
    ));
}
