//! Forgejo / Gitea client against a simulated forge.

use std::sync::Arc;

use futures_util::StreamExt;
use serde_json::json;
use shelf_forge::{Changed, Forge, ForgeEntry, ForgeSet, Forgejo, GitHub, RepoRef, SourceOrigin};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn release(
    server: &MockServer,
    id: u64,
    tag: &str,
    prerelease: bool,
    draft: bool,
) -> serde_json::Value {
    let base = server.uri();
    json!({
        "id": id, "tag_name": tag, "name": tag, "draft": draft, "prerelease": prerelease,
        "published_at": if draft { serde_json::Value::Null } else { json!("2026-11-01T10:00:00Z") },
        "assets": [
            {"id": id * 10 + 1, "name": format!("tool_{tag}_amd64.deb"), "size": 1234,
             "browser_download_url": format!("{base}/acme/tool/releases/download/{tag}/tool_{tag}_amd64.deb")},
            {"id": id * 10 + 2, "name": "SHA256SUMS", "size": 100,
             "browser_download_url": format!("{base}/acme/tool/releases/download/{tag}/SHA256SUMS")},
            {"id": id * 10 + 3, "name": "notes.txt", "size": 5,
             "browser_download_url": format!("{base}/acme/tool/releases/download/{tag}/notes.txt")},
        ],
    })
}

#[tokio::test]
async fn releases_get_their_hashes_from_checksum_files() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/repos/acme/tool/releases"))
        .and(query_param("page", "1"))
        .and(header("authorization", "token s3cret"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            release(&server, 3, "v3.0.0-rc1", true, false),
            release(&server, 2, "v2.0.0", false, false),
            release(&server, 9, "v9-draft", false, true),
            release(&server, 1, "v1.0.0", false, false),
        ])))
        .mount(&server)
        .await;
    for tag in ["v3.0.0-rc1", "v2.0.0"] {
        Mock::given(path(format!(
            "/acme/tool/releases/download/{tag}/SHA256SUMS"
        )))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(format!("{SHA}  tool_{tag}_amd64.deb\n")),
        )
        .expect(1)
        .mount(&server)
        .await;
    }
    let forge = Forgejo::new(&server.uri(), Some("s3cret".into())).unwrap();
    let repo = RepoRef::new("acme", "tool");
    // Keep one stable release: the prerelease before it comes along.
    for _ in 0..2 {
        let list = forge.list_releases(&repo, None, 1).await.unwrap();
        let Changed::Modified { value, .. } = list.releases else {
            panic!("modified")
        };
        let tags: Vec<_> = value.iter().map(|r| r.tag.as_str()).collect();
        assert_eq!(tags, ["v3.0.0-rc1", "v2.0.0"]);
        assert!(value[0].prerelease);
        let deb = &value[1].assets[0];
        assert_eq!(deb.sha256.as_deref(), Some(SHA));
        assert_eq!(value[1].assets[2].sha256, None, "not in the checksum file");
    }
    // Checksum files were read once (expect(1)), then cached.
}

#[tokio::test]
async fn listing_stops_on_endless_pages_of_drafts_and_oversized_answers() {
    let server = MockServer::start().await;
    let drafts: Vec<_> = (0..50)
        .map(|i| release(&server, 100 + i, "draft", false, true))
        .collect();
    Mock::given(method("GET"))
        .and(path("/api/v1/repos/acme/tool/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!(drafts)))
        .mount(&server)
        .await;
    let forge = Forgejo::new(&server.uri(), None).unwrap();
    let list = forge
        .list_releases(&RepoRef::new("acme", "tool"), None, 5)
        .await
        .unwrap();
    let Changed::Modified { value, .. } = list.releases else {
        panic!("modified")
    };
    assert!(value.is_empty());
    let pages = server.received_requests().await.unwrap().len();
    assert_eq!(pages, 40, "twice the pages the release cap needs, at most");

    let huge = MockServer::start().await;
    Mock::given(path("/api/v1/repos/acme/tool/releases"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(vec![b' '; (16 << 20) + 1], "application/json"),
        )
        .mount(&huge)
        .await;
    let forge = Forgejo::new(&huge.uri(), None).unwrap();
    let err = forge
        .list_releases(&RepoRef::new("acme", "tool"), None, 5)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("too large"), "{err}");
}

#[tokio::test]
async fn the_token_only_goes_to_the_forge_host() {
    let forge_server = MockServer::start().await;
    let other = MockServer::start().await;
    Mock::given(path("/acme/tool/releases/download/v1/tool.deb"))
        .and(header("authorization", "token s3cret"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"forge bytes".to_vec()))
        .mount(&forge_server)
        .await;
    // Another repository of the same forge, linked from the release.
    Mock::given(path("/acme/private/releases/download/v1/secret.deb"))
        .respond_with(move |req: &Request| {
            assert!(
                !req.headers.contains_key("authorization"),
                "token sent for another repository"
            );
            ResponseTemplate::new(404)
        })
        .mount(&forge_server)
        .await;
    // A link of the source's own repository redirecting into another one.
    Mock::given(path("/acme/tool/releases/download/v1/link.deb"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", "/acme/private/releases/download/v1/secret.deb"),
        )
        .mount(&forge_server)
        .await;
    Mock::given(path("/elsewhere/tool.deb"))
        .respond_with(move |req: &Request| {
            assert!(
                !req.headers.contains_key("authorization"),
                "token sent to another host"
            );
            ResponseTemplate::new(200).set_body_bytes(b"other bytes".to_vec())
        })
        .mount(&other)
        .await;
    // Both servers are on 127.0.0.1: tell them apart by host name.
    let forge_url = forge_server.uri().replace("127.0.0.1", "localhost");
    // 127.0.0.1 stands for a public host here.
    let guard = shelf_forge::Guard::for_forge(&forge_url)
        .exempting("127.0.0.1")
        .exempting("localhost");
    let forge = Forgejo::with_guard(&forge_url, Some("s3cret".into()), guard).unwrap();
    let read = |d: shelf_forge::Download| async move {
        d.body.map(|c| c.unwrap().to_vec()).concat().await
    };
    let origin = SourceOrigin::new(Default::default(), "acme", "tool");
    let own = forge
        .download(
            &origin,
            &format!("{forge_url}/acme/tool/releases/download/v1/tool.deb"),
        )
        .await
        .unwrap();
    assert_eq!(read(own).await, b"forge bytes");
    for elsewhere in [
        "private/releases/download/v1/secret.deb",
        "tool/releases/download/v1/link.deb",
    ] {
        assert!(
            forge
                .download(&origin, &format!("{forge_url}/acme/{elsewhere}"))
                .await
                .is_err(),
            "{elsewhere}"
        );
    }
    assert!(forge.serves(&format!("{forge_url}/x")));
    assert!(!forge.serves(&format!("{}/elsewhere/tool.deb", other.uri())));
    let foreign = forge
        .download(&origin, &format!("{}/elsewhere/tool.deb", other.uri()))
        .await
        .unwrap();
    assert_eq!(read(foreign).await, b"other bytes");
    // The forge's host on another port or scheme is another host.
    let other_port = format!("http://localhost:{}", other.address().port());
    let https = forge_url.replace("http://", "https://");
    assert!(!forge.serves(&format!("{other_port}/x")));
    assert!(!forge.serves(&format!("{https}/x")));
    let foreign = forge
        .download(&origin, &format!("{other_port}/elsewhere/tool.deb"))
        .await
        .unwrap();
    assert_eq!(read(foreign).await, b"other bytes");
    let requests = other.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|r| !r.headers.contains_key("authorization"))
    );
    // Without the exemption, that internal host is refused outright.
    let strict = Forgejo::new(&forge_url, Some("s3cret".into())).unwrap();
    assert!(
        strict
            .download(&origin, &format!("{}/elsewhere/tool.deb", other.uri()))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn forge_sets_send_downloads_to_the_source_s_forge() {
    let codeberg = MockServer::start().await;
    let unknown = MockServer::start().await;
    Mock::given(path("/a/b/releases/download/v1/x.deb"))
        .and(header("authorization", "token cb"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"codeberg".to_vec()))
        .mount(&codeberg)
        .await;
    Mock::given(path("/x.deb"))
        .respond_with(move |req: &Request| {
            assert!(!req.headers.contains_key("authorization"));
            ResponseTemplate::new(200).set_body_bytes(b"anonymous".to_vec())
        })
        .mount(&unknown)
        .await;
    let codeberg_url = codeberg.uri().replace("127.0.0.1", "localhost");
    let (github_id, codeberg_id) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    let set = ForgeSet::new(vec![
        ForgeEntry {
            id: github_id,
            name: "GitHub".into(),
            client: Arc::new(GitHub::new("https://api.github.com", Some("gh".into())).unwrap()),
        },
        ForgeEntry {
            id: codeberg_id,
            name: "codeberg".into(),
            client: Arc::new(Forgejo::new(&codeberg_url, Some("cb".into())).unwrap()),
        },
    ])
    .unwrap();
    assert!(set.by_name("CODEBERG").is_some());
    let body = |d: shelf_forge::Download| async move {
        d.body.map(|c| c.unwrap().to_vec()).concat().await
    };
    let url = format!("{codeberg_url}/a/b/releases/download/v1/x.deb");
    let got = set
        .download(&SourceOrigin::new(codeberg_id, "a", "b"), &url)
        .await
        .unwrap();
    assert_eq!(body(got).await, b"codeberg");
    // The URL's host does not pick the forge: a GitHub source's asset
    // naming Codeberg goes through the GitHub client, without Codeberg's
    // token (here refused: an internal address for GitHub).
    assert!(
        set.download(&SourceOrigin::new(github_id, "a", "b"), &url)
            .await
            .is_err()
    );
    // Neither does any other host, nor a forge no longer configured.
    let elsewhere = format!("{}/x.deb", unknown.uri());
    assert!(
        set.download(&SourceOrigin::new(codeberg_id, "a", "b"), &elsewhere)
            .await
            .is_err()
    );
    assert!(
        set.download(&SourceOrigin::new(uuid::Uuid::now_v7(), "a", "b"), &url)
            .await
            .is_err()
    );
    assert!(set.serves("https://github.com/cli/cli/releases/download/v1/x.deb"));
    // Which forge a repository is on is not known here: no answer.
    assert_eq!(set.is_private(&RepoRef::new("a", "b")).await.unwrap(), None);
}

#[tokio::test]
async fn repositories_are_searched_and_filtered_by_owner() {
    let server = MockServer::start().await;
    Mock::given(path("/api/v1/repos/search"))
        .and(query_param("q", "tool"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true, "data": [
            {"name": "tool", "owner": {"login": "acme", "visibility": "public"}, "description": "A tool", "stars_count": 12, "private": false},
            {"name": "tool", "owner": {"login": "other", "visibility": "public"}, "description": "", "stars_count": 1, "private": false, "internal": true},
            {"name": "tool", "owner": {"login": "third", "visibility": "limited"}, "description": "", "stars_count": 0, "private": false},
        ]})))
        .mount(&server)
        .await;
    let forge = Forgejo::new(&server.uri(), None).unwrap();
    let all = forge.search_repositories("tool", 8).await.unwrap();
    assert_eq!(all.len(), 3);
    assert!(all[2].private, "a limited owner hides its repositories");
    assert_eq!(all[1].description, None);
    assert!(
        !all[0].private && all[1].private,
        "internal counts as private"
    );
    let acme = forge.search_repositories("acme/tool", 8).await.unwrap();
    assert_eq!((acme.len(), acme[0].stars), (1, 12));
}

#[tokio::test]
async fn repositories_not_readable_anonymously_are_private() {
    let server = MockServer::start().await;
    let public = json!({"login": "acme", "visibility": "public"});
    for (repo, body) in [
        (
            "open",
            json!({"name": "open", "private": false, "internal": false, "owner": public}),
        ),
        (
            "secret",
            json!({"name": "secret", "private": true, "owner": public}),
        ),
        (
            "staff",
            json!({"name": "staff", "private": false, "internal": true, "owner": public}),
        ),
        (
            "limited",
            json!({"name": "limited", "private": false, "owner": {"login": "acme", "visibility": "limited"}}),
        ),
        (
            "hidden-org",
            json!({"name": "hidden-org", "private": false, "owner": {"login": "acme", "visibility": "private"}}),
        ),
        (
            "no-owner-visibility",
            json!({"name": "x", "private": false, "owner": {"login": "acme"}}),
        ),
        ("no-private", json!({"name": "x", "owner": public})),
    ] {
        Mock::given(path(format!("/api/v1/repos/acme/{repo}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    let forge = Forgejo::new(&server.uri(), None).unwrap();
    for (repo, expected) in [
        ("open", Some(false)),
        ("secret", Some(true)),
        ("staff", Some(true)),
        ("limited", Some(true)),
        ("hidden-org", Some(true)),
        ("no-owner-visibility", None),
        ("no-private", None),
    ] {
        assert_eq!(
            forge.is_private(&RepoRef::new("acme", repo)).await.unwrap(),
            expected,
            "{repo}"
        );
    }
}

#[tokio::test]
async fn oversized_checksum_files_are_ignored_even_without_a_length() {
    let server = MockServer::start().await;
    Mock::given(path("/api/v1/repos/acme/tool/releases"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([release(&server, 2, "v2.0.0", false, false)])),
        )
        .mount(&server)
        .await;
    // Two MiB of hash lines, sent chunked (no Content-Length).
    let line = format!("{SHA}  tool_v2.0.0_amd64.deb\n");
    let body = line.repeat((2 << 20) / line.len());
    Mock::given(path("/acme/tool/releases/download/v2.0.0/SHA256SUMS"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(body.into_bytes(), "text/plain")
                .insert_header("transfer-encoding", "chunked"),
        )
        .mount(&server)
        .await;
    let forge = Forgejo::new(&server.uri(), None).unwrap();
    let list = forge
        .list_releases(&RepoRef::new("acme", "tool"), None, 1)
        .await
        .unwrap();
    let Changed::Modified { value, .. } = list.releases else {
        panic!("modified")
    };
    assert_eq!(
        value[0].assets[0].sha256, None,
        "the file is over the limit"
    );
}

#[tokio::test]
async fn ranged_reads_never_send_the_token_to_the_attachment_storage() {
    let forge_server = MockServer::start().await;
    let storage = MockServer::start().await;
    let forge_url = forge_server.uri().replace("127.0.0.1", "localhost");
    Mock::given(path("/acme/tool/releases/download/v1/abc"))
        .and(header("authorization", "token s3cret"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/bucket/abc", storage.uri())),
        )
        .expect(1)
        .mount(&forge_server)
        .await;
    Mock::given(path("/bucket/abc"))
        .respond_with(
            ResponseTemplate::new(206)
                .insert_header("content-range", "bytes 0-3/4")
                .set_body_bytes(b"data".to_vec()),
        )
        .mount(&storage)
        .await;
    let guard = shelf_forge::Guard::for_forge(&forge_url).exempting("127.0.0.1");
    let forge = Forgejo::with_guard(&forge_url, Some("s3cret".into()), guard).unwrap();
    let reader = forge.range_reader(
        &SourceOrigin::new(Default::default(), "acme", "tool"),
        &format!("{forge_url}/acme/tool/releases/download/v1/abc"),
    );
    for _ in 0..3 {
        assert_eq!(reader.read_at(0, 4).await.unwrap(), b"data");
    }
    let requests = storage.received_requests().await.unwrap();
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .all(|r| !r.headers.contains_key("authorization"))
    );
}

/// `/attachments/<uuid>` names no repository: read without the token,
/// downloaded or by ranges.
#[tokio::test]
async fn attachments_by_uuid_are_read_anonymously() {
    let forge_server = MockServer::start().await;
    let forge_url = forge_server.uri().replace("127.0.0.1", "localhost");
    Mock::given(path("/attachments/0b1e6d4e-0000-4000-8000-000000000000"))
        .respond_with(|req: &Request| {
            assert!(
                !req.headers.contains_key("authorization"),
                "token sent to an attachment"
            );
            match req.headers.get("range") {
                Some(_) => ResponseTemplate::new(206)
                    .insert_header("content-range", "bytes 0-3/4")
                    .set_body_bytes(b"data".to_vec()),
                None => ResponseTemplate::new(200).set_body_bytes(b"data".to_vec()),
            }
        })
        .mount(&forge_server)
        .await;
    let guard = shelf_forge::Guard::for_forge(&forge_url).exempting("127.0.0.1");
    let forge = Forgejo::with_guard(&forge_url, Some("s3cret".into()), guard).unwrap();
    let origin = SourceOrigin::new(Default::default(), "acme", "tool");
    let url = format!("{forge_url}/attachments/0b1e6d4e-0000-4000-8000-000000000000");
    let download = forge.download(&origin, &url).await.unwrap();
    assert_eq!(
        download.body.map(|c| c.unwrap().to_vec()).concat().await,
        b"data"
    );
    assert_eq!(
        forge
            .range_reader(&origin, &url)
            .read_at(0, 4)
            .await
            .unwrap(),
        b"data"
    );
    assert_eq!(forge_server.received_requests().await.unwrap().len(), 2);
}
