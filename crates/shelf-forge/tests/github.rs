//! GitHub client against a local mock of the REST API.

use serde_json::{Value, json};
use shelf_forge::{Changed, Forge, ForgeError, GitHub, RepoRef};
use wiremock::matchers::{header, header_exists, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SHA: &str = "4f5e0a1c2b3d4e5f60718293a4b5c6d7e8f901122334455667788990aabbccdd";

fn release(id: u64, tag: &str, draft: bool, prerelease: bool) -> Value {
    json!({
        "id": id,
        "tag_name": tag,
        "name": format!("Release {tag}"),
        "draft": draft,
        "prerelease": prerelease,
        "published_at": if draft { Value::Null } else { json!("2026-11-30T10:00:00Z") },
        "assets": [
            {
                "id": id * 10,
                "name": format!("tool_{tag}_amd64.deb"),
                "size": 1234,
                "digest": format!("sha256:{SHA}"),
                "browser_download_url": format!("https://github.com/o/r/releases/download/{tag}/tool.deb"),
                "content_type": "application/vnd.debian.binary-package"
            },
            {
                "id": id * 10 + 1,
                "name": "checksums.txt",
                "size": 99,
                "digest": null,
                "browser_download_url": "https://github.com/o/r/releases/download/x/checksums.txt",
                "content_type": "text/plain"
            }
        ]
    })
}

fn rate_headers(t: ResponseTemplate, remaining: u32) -> ResponseTemplate {
    t.insert_header("x-ratelimit-remaining", remaining.to_string())
        .insert_header("x-ratelimit-reset", "1796000000")
}

async fn github(server: &MockServer, token: Option<&str>) -> GitHub {
    GitHub::new(&server.uri(), token.map(str::to_owned)).unwrap()
}

fn modified(list: shelf_forge::ReleaseList) -> (Vec<shelf_forge::ForgeRelease>, Option<String>) {
    match list.releases {
        Changed::Modified { value, etag } => (value, etag),
        Changed::NotModified => panic!("expected a modified list"),
    }
}

#[tokio::test]
async fn lists_published_releases_and_skips_drafts() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/releases"))
        .and(header("accept", "application/vnd.github+json"))
        .and(header("x-github-api-version", "2022-11-28"))
        .respond_with(rate_headers(
            ResponseTemplate::new(200)
                .insert_header("etag", "W/\"abc\"")
                .set_body_json(json!([
                    release(3, "v3-draft", true, false),
                    release(2, "v2-rc1", false, true),
                    release(1, "v1", false, false),
                ])),
            4999,
        ))
        .expect(1)
        .mount(&server)
        .await;

    let list = github(&server, None)
        .await
        .list_releases(&RepoRef::new("o", "r"), None, 100)
        .await
        .unwrap();
    assert_eq!(list.rate_limit.unwrap().remaining, 4999);
    let (releases, etag) = modified(list);

    assert_eq!(etag.as_deref(), Some("W/\"abc\""));
    let tags: Vec<_> = releases.iter().map(|r| r.tag.as_str()).collect();
    assert_eq!(tags, ["v2-rc1", "v1"]);
    assert!(releases[0].prerelease);
    assert_eq!(releases[0].id, "2");

    let assets = &releases[1].assets;
    assert_eq!(assets[0].sha256.as_deref(), Some(SHA));
    assert_eq!(assets[0].size, 1234);
    assert_eq!(
        assets[1].sha256, None,
        "assets without digest are kept, flagged"
    );
}

#[tokio::test]
async fn sends_the_token_and_the_etag() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/releases"))
        .and(header("authorization", "Bearer secret-token"))
        .and(header("if-none-match", "W/\"abc\""))
        .respond_with(rate_headers(ResponseTemplate::new(304), 4998))
        .expect(1)
        .mount(&server)
        .await;

    let list = github(&server, Some("secret-token"))
        .await
        .list_releases(&RepoRef::new("o", "r"), Some("W/\"abc\""), 100)
        .await
        .unwrap();
    assert_eq!(list.releases, Changed::NotModified);
    assert_eq!(list.rate_limit.unwrap().remaining, 4998);
}

#[tokio::test]
async fn follows_pagination_up_to_the_limit() {
    let server = MockServer::start().await;
    let next = format!(
        "<{}/repos/o/r/releases?per_page=2&page=2>; rel=\"next\"",
        server.uri()
    );
    Mock::given(method("GET"))
        .and(path("/repos/o/r/releases"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            release(2, "v2", false, false),
            release(1, "v1", false, false),
        ])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/releases"))
        .and(query_param("per_page", "3"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", next.as_str())
                .set_body_json(json!([
                    release(4, "v4", false, false),
                    release(3, "v3", false, false),
                ])),
        )
        .mount(&server)
        .await;

    let (releases, _) = modified(
        github(&server, None)
            .await
            .list_releases(&RepoRef::new("o", "r"), None, 3)
            .await
            .unwrap(),
    );
    let tags: Vec<_> = releases.iter().map(|r| r.tag.as_str()).collect();
    assert_eq!(tags, ["v4", "v3", "v2"]);
}

#[tokio::test]
async fn prereleases_do_not_count_towards_the_limit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            release(9, "nightly-3", false, true),
            release(8, "nightly-2", false, true),
            release(7, "v2", false, false),
            release(6, "nightly-1", false, true),
            release(5, "v1", false, false),
            release(4, "v0", false, false),
        ])))
        .mount(&server)
        .await;

    let (releases, _) = modified(
        github(&server, None)
            .await
            .list_releases(&RepoRef::new("o", "r"), None, 2)
            .await
            .unwrap(),
    );
    let tags: Vec<_> = releases.iter().map(|r| r.tag.as_str()).collect();
    assert_eq!(tags, ["nightly-3", "nightly-2", "v2", "nightly-1", "v1"]);
}

#[tokio::test]
async fn reports_missing_repositories_and_exhausted_quota() {
    let server = MockServer::start().await;
    Mock::given(path("/repos/o/missing/releases"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(path("/repos/o/limited/releases"))
        .respond_with(rate_headers(ResponseTemplate::new(403), 0))
        .mount(&server)
        .await;
    Mock::given(path("/repos/o/broken/releases"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&server)
        .await;
    let gh = github(&server, None).await;

    let err = gh
        .list_releases(&RepoRef::new("o", "missing"), None, 10)
        .await
        .unwrap_err();
    assert!(matches!(err, ForgeError::NotFound) && !err.is_transient());

    let err = gh
        .list_releases(&RepoRef::new("o", "limited"), None, 10)
        .await
        .unwrap_err();
    match err {
        ForgeError::RateLimited { reset_at } => assert_eq!(reset_at.timestamp(), 1_796_000_000),
        other => panic!("expected RateLimited, got {other:?}"),
    }

    let err = gh
        .list_releases(&RepoRef::new("o", "broken"), None, 10)
        .await
        .unwrap_err();
    assert!(matches!(err, ForgeError::Status { status: 502 }) && err.is_transient());
}

#[tokio::test]
async fn no_authorization_header_without_token() {
    let server = MockServer::start().await;
    Mock::given(header_exists("authorization"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    Mock::given(path("/repos/o/r/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let (releases, _) = modified(
        github(&server, Some(""))
            .await
            .list_releases(&RepoRef::new("o", "r"), None, 10)
            .await
            .unwrap(),
    );
    assert!(releases.is_empty());
}

#[tokio::test]
async fn pagination_never_leaves_the_api_host_with_the_token() {
    let server = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/releases"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!("<{}/steal?page=2>; rel=\"next\"", elsewhere.uri()).as_str(),
                )
                .set_body_json(json!([release(1, "v1", false, true)])),
        )
        .mount(&server)
        .await;

    let (releases, _) = modified(
        github(&server, Some("secret"))
            .await
            .list_releases(&RepoRef::new("o", "r"), None, 10)
            .await
            .unwrap(),
    );
    assert_eq!(releases.len(), 1);
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn repositories_are_searched_by_name_within_an_owner() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/search/repositories"))
        .and(query_param("q", "g in:name user:cli"))
        .and(query_param("per_page", "8"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "items": [{
                "name": "gh-ext",
                "owner": {"login": "cli"},
                "description": "",
                "stargazers_count": 12,
                "private": false
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let found = github(&server, None)
        .await
        .search_repositories("cli/g", 8)
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].owner.as_str(), found[0].repo.as_str()),
        ("cli", "gh-ext")
    );
    assert_eq!(found[0].description, None, "empty descriptions are dropped");
    assert_eq!(found[0].stars, 12);
}

#[tokio::test]
async fn repository_privacy_is_read_with_the_token() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/secret"))
        .and(header("authorization", "Bearer t0k"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"name": "secret", "private": true})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/cli/cli"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"name": "cli", "private": false})),
        )
        .mount(&server)
        .await;
    let forge = github(&server, Some("t0k")).await;
    assert_eq!(
        forge
            .is_private(&RepoRef::new("acme", "secret"))
            .await
            .unwrap(),
        Some(true)
    );
    assert_eq!(
        forge.is_private(&RepoRef::new("cli", "cli")).await.unwrap(),
        Some(false)
    );
    assert!(matches!(
        forge.is_private(&RepoRef::new("acme", "gone")).await,
        Err(ForgeError::NotFound)
    ));
}

/// A recorded Sigstore fixture (see shelf-signing's fixtures README).
fn sigstore_fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../shelf-signing/tests/fixtures/sigstore/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn sigstore_json(name: &str) -> Value {
    serde_json::from_slice(&sigstore_fixture(name)).unwrap()
}

#[tokio::test]
async fn attestations_come_inline_and_skip_github_s_own() {
    let server = MockServer::start().await;
    let digest = String::from_utf8(sigstore_fixture("uv-digest.txt")).unwrap();
    let digest = digest.trim();
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/astral-sh/uv/attestations/sha256:{digest}"
        )))
        .and(query_param("predicate_type", "provenance"))
        .and(header("authorization", "Bearer t0ken"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(sigstore_json("uv-attestations.json")),
        )
        .expect(1)
        .mount(&server)
        .await;
    let bundles = github(&server, Some("t0ken"))
        .await
        .attestations(
            &RepoRef::new("astral-sh", "uv"),
            &digest.to_ascii_uppercase(),
        )
        .await
        .unwrap();
    // GitHub's own attestation (immutable release) is left out.
    assert_eq!(bundles.len(), 1);
    let bundle: Value = serde_json::from_slice(&bundles[0]).unwrap();
    assert_eq!(bundle, sigstore_json("uv-bundle.json"));
}

#[tokio::test]
async fn a_full_page_is_read_and_at_most_ten_bundles_kept() {
    let server = MockServer::start().await;
    let digest = "a".repeat(64);
    let answer = sigstore_json("uv-attestations.json");
    let list = answer["attestations"].as_array().unwrap();
    let own = list.iter().find(|a| a["initiator"] == "github").unwrap();
    let user = list.iter().find(|a| a["initiator"] == "user").unwrap();
    // Twelve of GitHub's own first: a workflow's still comes through.
    let mut page: Vec<Value> = vec![own.clone(); 12];
    page.push(user.clone());
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/astral-sh/uv/attestations/sha256:{digest}"
        )))
        .and(query_param("per_page", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "attestations": page })))
        .expect(1)
        .mount(&server)
        .await;
    let gh = github(&server, None).await;
    let uv = RepoRef::new("astral-sh", "uv");
    assert_eq!(gh.attestations(&uv, &digest).await.unwrap().len(), 1);
    // Thirty of a workflow's: ten kept, no more bundles to verify.
    let digest = "b".repeat(64);
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/astral-sh/uv/attestations/sha256:{digest}"
        )))
        .and(query_param("per_page", "100"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "attestations": vec![user.clone(); 30] })),
        )
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(gh.attestations(&uv, &digest).await.unwrap().len(), 10);
}

#[tokio::test]
async fn offloaded_attestations_are_fetched_without_the_token_and_decompressed() {
    let server = MockServer::start().await;
    let digest = String::from_utf8(sigstore_fixture("cli-digest.txt")).unwrap();
    let digest = digest.trim();
    // GitHub's own, then a workflow's: both offloaded to `bundle_url`.
    let mut answer = sigstore_json("cli-attestations.json");
    let list = answer["attestations"].as_array_mut().unwrap();
    list.truncate(2);
    list[0]["bundle_url"] = format!("{}/blob/github.json.sn", server.uri()).into();
    list[1]["bundle_url"] = format!("{}/blob/user.json.sn", server.uri()).into();
    Mock::given(method("GET"))
        .and(path(format!("/repos/cli/cli/attestations/sha256:{digest}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/blob/user.json.sn"))
        .and(header_exists("authorization"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/blob/user.json.sn"))
        .respond_with(
            ResponseTemplate::new(200).set_body_bytes(sigstore_fixture("cli-bundle.json.sn")),
        )
        .expect(1)
        .mount(&server)
        .await;
    // Never trusted, so never downloaded.
    Mock::given(method("GET"))
        .and(path("/blob/github.json.sn"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let bundles = github(&server, Some("t0ken"))
        .await
        .attestations(&RepoRef::new("cli", "cli"), digest)
        .await
        .unwrap();
    assert_eq!(bundles.len(), 1);
    let bundle: Value = serde_json::from_slice(&bundles[0]).unwrap();
    assert_eq!(bundle, sigstore_json("cli-bundle.json"));
    // The GitHub-instance blob holds the bundle the signing tests refuse.
    let github_blob = snap::raw::Decoder::new()
        .decompress_vec(&sigstore_fixture("cli-github-bundle.json.sn"))
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&github_blob).unwrap(),
        sigstore_json("cli-github-bundle.json")
    );
}

#[tokio::test]
async fn attestation_lookups_fail_cleanly() {
    let server = MockServer::start().await;
    let gh = github(&server, None).await;
    let repo = RepoRef::new("o", "r");
    // No attestation: GitHub answers 404.
    Mock::given(method("GET"))
        .and(path(format!("/repos/o/r/attestations/sha256:{SHA}")))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    assert!(gh.attestations(&repo, SHA).await.unwrap().is_empty());
    assert!(matches!(
        gh.attestations(&repo, "abc").await,
        Err(ForgeError::Decode(_))
    ));
    // Out of quota.
    let other = "1".repeat(64);
    Mock::given(method("GET"))
        .and(path(format!("/repos/o/r/attestations/sha256:{other}")))
        .respond_with(rate_headers(ResponseTemplate::new(403), 0))
        .mount(&server)
        .await;
    assert!(matches!(
        gh.attestations(&repo, &other).await,
        Err(ForgeError::RateLimited { .. })
    ));
    // A blob announcing more than the cap once decompressed.
    let big = "2".repeat(64);
    Mock::given(method("GET"))
        .and(path(format!("/repos/o/r/attestations/sha256:{big}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "attestations": [{ "bundle": null, "bundle_url": format!("{}/blob/big", server.uri()), "initiator": "user" }]
        })))
        .mount(&server)
        .await;
    let bomb = snap::raw::Encoder::new()
        .compress_vec(&vec![b' '; 5 << 20])
        .unwrap();
    Mock::given(method("GET"))
        .and(path("/blob/big"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bomb))
        .mount(&server)
        .await;
    let err = gh.attestations(&repo, &big).await.unwrap_err();
    assert!(err.to_string().contains("too large"), "{err}");
}

#[test]
fn only_the_api_and_github_com_origins_are_served() {
    let public = GitHub::new("https://api.github.com", None).unwrap();
    assert!(public.serves("https://github.com/o/r/releases/download/v1/x.deb"));
    assert!(public.serves("https://api.github.com/repos/o/r"));
    for other in [
        "http://github.com/o/r/releases/download/v1/x.deb",
        "https://github.com:8443/o/r/releases/download/v1/x.deb",
        "https://objects.githubusercontent.com/x",
    ] {
        assert!(!public.serves(other), "{other}");
    }
    let enterprise = GitHub::new("https://ghe.example/api/v3", None).unwrap();
    assert!(enterprise.serves("https://ghe.example/o/r/releases/download/v1/x.deb"));
    assert!(!enterprise.serves("https://ghe.example:444/o/r/releases/download/v1/x.deb"));
    assert!(!enterprise.serves("https://github.com/o/r/releases/download/v1/x.deb"));
}
