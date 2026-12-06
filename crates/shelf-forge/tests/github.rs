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
