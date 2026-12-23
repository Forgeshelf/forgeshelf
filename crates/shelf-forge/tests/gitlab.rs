//! GitLab client against a simulated instance.

use serde_json::json;
use shelf_forge::{Changed, Forge, GitLab, RepoRef, SourceOrigin};
use wiremock::matchers::{header, method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const PKG_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SUMS_SHA: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// The other servers listen on 127.0.0.1 too: exempt them, as public hosts.
fn loopback(base: &str) -> shelf_forge::Guard {
    shelf_forge::Guard::for_forge(base).exempting("127.0.0.1")
}

#[tokio::test]
async fn releases_take_sizes_and_hashes_from_packages_head_and_checksum_files() {
    let server = MockServer::start().await;
    let other = MockServer::start().await;
    let base = server.uri().replace("127.0.0.1", "localhost");
    let generic =
        format!("{base}/api/v4/projects/42/packages/generic/tool/2.0.0/tool_2.0.0_amd64.deb");
    let external = format!("{}/files/tool-2.0.0.x86_64.rpm", other.uri());
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/group%2Fsub%2Ftool/releases"))
        .and(header("authorization", "Bearer glpat"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ratelimit-remaining", "1999")
                .insert_header("ratelimit-reset", "1893456000")
                .set_body_json(json!([
                    {"tag_name": "v3.0.0", "name": "future", "released_at": "2999-01-01T00:00:00Z", "upcoming_release": true,
                     "assets": {"links": []}},
                    {"tag_name": "v2.1.0-rc.1", "name": "", "released_at": "2026-11-02T00:00:00Z", "assets": {"links": []}},
                    {"tag_name": "v2.0.0", "name": "Two", "released_at": "2026-11-01T00:00:00Z", "assets": {"links": [
                        {"id": 1, "name": "tool_2.0.0_amd64.deb", "url": generic,
                         "direct_asset_url": format!("{base}/group/sub/tool/-/releases/v2.0.0/downloads/tool_2.0.0_amd64.deb")},
                        {"id": 2, "name": "tool-2.0.0.x86_64.rpm", "url": external, "direct_asset_url": null},
                        {"id": 3, "name": "SHA256SUMS", "url": format!("{}/files/SHA256SUMS", other.uri())},
                    ]}},
                    {"tag_name": "v1.0.0", "released_at": "2026-10-01T00:00:00Z", "assets": {"links": []}},
                ])),
        )
        .mount(&server)
        .await;
    // Learnt again at each listing: a renamed project's path may be reused.
    Mock::given(path("/api/v4/projects/group%2Fsub%2Ftool"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 42})))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(path("/api/v4/projects/group%2Fsub%2Ftool/packages"))
        .and(query_param("package_name", "tool"))
        .and(query_param("package_version", "2.0.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"id": 7}])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path(
        "/api/v4/projects/group%2Fsub%2Ftool/packages/7/package_files",
    ))
    .respond_with(ResponseTemplate::new(200).set_body_json(json!([
        {"file_name": "tool_2.0.0_amd64.deb", "size": 4321, "file_sha256": PKG_SHA},
    ])))
    .mount(&server)
    .await;
    Mock::given(method("HEAD"))
        .and(path("/files/tool-2.0.0.x86_64.rpm"))
        .respond_with(move |req: &Request| {
            assert!(
                !req.headers.contains_key("private-token"),
                "token sent to another host"
            );
            ResponseTemplate::new(200).insert_header("content-length", "9876")
        })
        .expect(1)
        .mount(&other)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/SHA256SUMS"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(format!("{SUMS_SHA}  tool-2.0.0.x86_64.rpm\n")),
        )
        .expect(1)
        .mount(&other)
        .await;

    let forge = GitLab::with_guard(&base, Some("glpat".into()), loopback(&base)).unwrap();
    let repo = RepoRef::new("group/sub", "tool");
    for _ in 0..2 {
        let list = forge.list_releases(&repo, None, 1).await.unwrap();
        assert_eq!(list.rate_limit.unwrap().remaining, 1999);
        let Changed::Modified { value, .. } = list.releases else {
            panic!("modified")
        };
        let tags: Vec<_> = value
            .iter()
            .map(|r| (r.tag.as_str(), r.prerelease))
            .collect();
        assert_eq!(
            tags,
            [("v2.1.0-rc.1", true), ("v2.0.0", false)],
            "upcoming left out, stable count of 1"
        );
        assert_eq!(value[0].name, None);
        let assets = &value[1].assets;
        assert_eq!(assets.len(), 2, "the checksum file is not an asset");
        assert_eq!(
            (assets[0].size, assets[0].sha256.as_deref()),
            (4321, Some(PKG_SHA))
        );
        assert!(
            assets[0]
                .download_url
                .contains("/-/releases/v2.0.0/downloads/")
        );
        assert_eq!(
            (assets[1].size, assets[1].sha256.as_deref()),
            (9876, Some(SUMS_SHA))
        );
    }
    assert!(forge.serves(&generic));
    assert!(!forge.serves(&external));
    let port = server.address().port();
    for elsewhere in [
        format!("http://localhost:{}/x.deb", other.address().port()),
        format!("https://localhost:{port}/x.deb"),
        format!("http://localhost.:{port}/x.deb"),
    ] {
        assert!(!forge.serves(&elsewhere), "{elsewhere}");
    }
}

/// Release links are free text: one naming another project of the
/// instance is read anonymously, and the package registry of that project
/// is never asked with the token.
#[tokio::test]
async fn the_token_only_reads_the_source_s_own_project() {
    use futures_util::StreamExt;
    let server = MockServer::start().await;
    let base = server.uri().replace("127.0.0.1", "localhost");
    let foreign = format!("{base}/api/v4/projects/99/packages/generic/secret/1/secret.deb");
    // A link of the source's own project hiding another project's API path.
    let smuggled =
        format!("{base}/g/p/-/x/api/v4/projects/99/packages/generic/secret/1/secret.deb");
    let own_link = format!("{base}/g/p/-/releases/v1/downloads/link.deb");
    let own_generic = format!("{base}/api/v4/projects/42/packages/generic/tool/1/tool.deb");
    // A route of the project itself that is not a file.
    let variables = format!("{base}/api/v4/projects/42/variables");
    let moved = format!("{base}/g/p/-/releases/v1/downloads/public.deb");
    Mock::given(path("/api/v4/projects/g%2Fp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 42})))
        .mount(&server)
        .await;
    Mock::given(path("/api/v4/projects/g%2Fp/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"tag_name": "v1", "released_at": "2026-10-01T00:00:00Z", "assets": {"links": [
                {"id": 1, "name": "secret.deb", "url": foreign, "direct_asset_url": null},
                {"id": 2, "name": "smuggled.deb", "url": smuggled, "direct_asset_url": null},
                {"id": 3, "name": "variables.deb", "url": variables, "direct_asset_url": null},
                {"id": 4, "name": "moved.deb", "url": moved, "direct_asset_url": null},
            ]}},
        ])))
        .mount(&server)
        .await;
    // Another project's private files: only with the token.
    Mock::given(path_regex("^/api/v4/projects/99/"))
        .and(header("authorization", "Bearer glpat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(path_regex("^/api/v4/projects/99/"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(path("/api/v4/projects/42/variables"))
        .and(header("authorization", "Bearer glpat"))
        .respond_with(ResponseTemplate::new(200).set_body_string("SECRET=x"))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(path("/api/v4/projects/42/variables"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    // Public files of another project: anonymously.
    Mock::given(path("/other/public/-/raw/main/pub.deb"))
        .respond_with(move |req: &Request| {
            assert!(
                !req.headers.contains_key("authorization"),
                "token sent to another project"
            );
            ResponseTemplate::new(200).set_body_bytes(b"public".to_vec())
        })
        .mount(&server)
        .await;
    Mock::given(path("/g/p/-/releases/v1/downloads/public.deb"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", "/other/public/-/raw/main/pub.deb"),
        )
        .mount(&server)
        .await;
    // The source's own link redirecting into that project.
    Mock::given(path("/g/p/-/releases/v1/downloads/link.deb"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", foreign.as_str()))
        .mount(&server)
        .await;
    Mock::given(path("/api/v4/projects/42/packages/generic/tool/1/tool.deb"))
        .and(header("authorization", "Bearer glpat"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"own".to_vec()))
        .mount(&server)
        .await;
    let gitlab = GitLab::with_guard(&base, Some("glpat".into()), loopback(&base)).unwrap();
    let repo = RepoRef::new("g", "p");
    let origin = SourceOrigin::new(Default::default(), "g", "p");

    let list = gitlab.list_releases(&repo, None, 1).await.unwrap();
    let Changed::Modified { value, .. } = list.releases else {
        panic!("modified")
    };
    // Sized anonymously, from where its redirect leaves the project; the
    // others not at all.
    let names: Vec<_> = value[0]
        .assets
        .iter()
        .map(|a| (a.name.as_str(), a.size))
        .collect();
    assert_eq!(names, [("moved.deb", 6)]);
    assert!(gitlab.download(&origin, &variables).await.is_err());
    assert!(gitlab.download(&origin, &foreign).await.is_err());
    assert!(gitlab.download(&origin, &own_link).await.is_err());
    // A redirect out of the project goes on without the token.
    let public = gitlab
        .download(
            &origin,
            &format!("{base}/g/p/-/releases/v1/downloads/public.deb"),
        )
        .await
        .unwrap();
    assert_eq!(
        public.body.map(|c| c.unwrap().to_vec()).concat().await,
        b"public"
    );
    assert!(
        gitlab
            .range_reader(&origin, &foreign)
            .read_at(0, 10)
            .await
            .is_err()
    );
    // The project's own files, by id, still go with the token.
    let own = gitlab.download(&origin, &own_generic).await.unwrap();
    assert_eq!(own.body.map(|c| c.unwrap().to_vec()).concat().await, b"own");
}

#[tokio::test]
async fn projects_not_public_are_private() {
    let server = MockServer::start().await;
    for (project, visibility) in [
        ("open", "public"),
        ("secret", "private"),
        ("staff", "internal"),
    ] {
        Mock::given(path(format!("/api/v4/projects/group%2Fsub%2F{project}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "path_with_namespace": format!("group/sub/{project}"),
                "visibility": visibility,
            })))
            .mount(&server)
            .await;
    }
    let forge = GitLab::new(&server.uri(), None).unwrap();
    for (project, expected) in [("open", false), ("secret", true), ("staff", true)] {
        assert_eq!(
            forge
                .is_private(&RepoRef::new("group/sub", project))
                .await
                .unwrap(),
            Some(expected),
            "{project}"
        );
    }
}

#[tokio::test]
async fn projects_are_searched_with_their_namespace() {
    let server = MockServer::start().await;
    Mock::given(path("/api/v4/projects"))
        .and(query_param("search", "tool"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"path_with_namespace": "group/sub/tool", "description": "A tool", "star_count": 5, "visibility": "public"},
            {"path_with_namespace": "other/tool", "description": null, "star_count": 1, "visibility": "private"},
        ])))
        .mount(&server)
        .await;
    let forge = GitLab::new(&server.uri(), None).unwrap();
    let all = forge.search_repositories("tool", 8).await.unwrap();
    assert_eq!(
        (all[0].owner.as_str(), all[0].repo.as_str()),
        ("group/sub", "tool")
    );
    assert!(all[1].private);
    let sub = forge
        .search_repositories("group/sub/tool", 8)
        .await
        .unwrap();
    assert_eq!(sub.len(), 1);
}

/// Against gitlab.com itself: `cargo test -p shelf-forge --test gitlab -- --ignored`.
#[tokio::test]
#[ignore = "network: reads gitlab.com"]
async fn gitlab_com_releases_of_glab() {
    let forge = GitLab::new("https://gitlab.com", None).unwrap();
    let list = forge
        .list_releases(&RepoRef::new("gitlab-org", "cli"), None, 1)
        .await
        .unwrap();
    let Changed::Modified { value, .. } = list.releases else {
        panic!("modified")
    };
    let release = value
        .iter()
        .find(|r| !r.prerelease)
        .expect("a stable release");
    let debs: Vec<_> = release
        .assets
        .iter()
        .filter(|a| a.name.ends_with(".deb"))
        .collect();
    println!(
        "{} {}: {} assets, {} .deb",
        release.tag,
        release.published_at,
        release.assets.len(),
        debs.len()
    );
    for a in &debs {
        println!("  {} {} {:?}", a.name, a.size, a.sha256);
    }
    assert!(!debs.is_empty());
    assert!(
        debs.iter().all(|a| a.size > 0 && a.sha256.is_some()),
        "sizes and hashes known"
    );
}

#[tokio::test]
async fn the_token_never_follows_a_redirect_to_another_host() {
    use futures_util::StreamExt;
    let forge = MockServer::start().await;
    let storage = MockServer::start().await;
    let base = forge.uri().replace("127.0.0.1", "localhost");
    Mock::given(path("/g/p/-/releases/v1/downloads/x.deb"))
        .and(header("authorization", "Bearer glpat"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/bucket/x.deb", storage.uri())),
        )
        .mount(&forge)
        .await;
    Mock::given(path("/bucket/x.deb"))
        .respond_with(move |req: &Request| {
            assert!(
                !req.headers.contains_key("authorization"),
                "token sent to the storage host"
            );
            assert!(
                !req.headers.contains_key("private-token"),
                "token sent to the storage host"
            );
            ResponseTemplate::new(200).set_body_bytes(b"package".to_vec())
        })
        .mount(&storage)
        .await;
    let gitlab = GitLab::with_guard(&base, Some("glpat".into()), loopback(&base)).unwrap();
    let download = gitlab
        .download(
            &SourceOrigin::new(Default::default(), "g", "p"),
            &format!("{base}/g/p/-/releases/v1/downloads/x.deb"),
        )
        .await
        .unwrap();
    let bytes = download.body.map(|c| c.unwrap().to_vec()).concat().await;
    assert_eq!(bytes, b"package");
}

fn partial(data: &[u8], req: &Request) -> ResponseTemplate {
    let range = req.headers["range"].to_str().unwrap();
    let (start, end) = range
        .strip_prefix("bytes=")
        .and_then(|r| r.split_once('-'))
        .unwrap();
    let (start, end): (usize, usize) = (start.parse().unwrap(), end.parse().unwrap());
    let end = end.min(data.len() - 1);
    ResponseTemplate::new(206)
        .insert_header(
            "content-range",
            format!("bytes {start}-{end}/{}", data.len()),
        )
        .set_body_bytes(data[start..=end].to_vec())
}

#[tokio::test]
async fn ranged_reads_never_send_the_token_to_where_a_redirect_landed() {
    let forge = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    let base = forge.uri().replace("127.0.0.1", "localhost");
    let data: Vec<u8> = (0..=255).collect();
    // A release link's direct URL redirects to the link's own URL.
    Mock::given(path("/g/p/-/releases/v1/downloads/x.deb"))
        .and(header("authorization", "Bearer glpat"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/x.deb", elsewhere.uri())),
        )
        // Once more for the probe of where the link leads.
        .expect(2)
        .mount(&forge)
        .await;
    let served = data.clone();
    Mock::given(path("/x.deb"))
        .respond_with(move |req: &Request| partial(&served, req))
        .mount(&elsewhere)
        .await;
    let gitlab = GitLab::with_guard(&base, Some("glpat".into()), loopback(&base)).unwrap();
    let reader = gitlab.range_reader(
        &SourceOrigin::new(Default::default(), "g", "p"),
        &format!("{base}/g/p/-/releases/v1/downloads/x.deb"),
    );
    for (offset, len) in [(0, 16), (16, 32), (100, 50)] {
        assert_eq!(
            reader.read_at(offset, len).await.unwrap(),
            data[offset as usize..(offset + len) as usize]
        );
    }
    let requests = elsewhere.received_requests().await.unwrap();
    assert_eq!(requests.len(), 3, "the redirect target is cached");
    assert!(
        requests
            .iter()
            .all(|r| !r.headers.contains_key("authorization")),
        "token sent to the redirect target"
    );
}

#[tokio::test]
async fn ranged_reads_keep_the_token_on_the_forge_s_own_origin() {
    let forge = MockServer::start().await;
    let base = forge.uri().replace("127.0.0.1", "localhost");
    let data: Vec<u8> = (0..=255).collect();
    Mock::given(path("/g/p/-/releases/v1/downloads/x.deb"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{base}/g/p/-/package_files/7/download")),
        )
        // Once more each for the probe of where the link leads.
        .expect(2)
        .mount(&forge)
        .await;
    let served = data.clone();
    Mock::given(path("/g/p/-/package_files/7/download"))
        .and(header("authorization", "Bearer glpat"))
        .respond_with(move |req: &Request| partial(&served, req))
        .expect(3)
        .mount(&forge)
        .await;
    let gitlab = GitLab::with_guard(&base, Some("glpat".into()), loopback(&base)).unwrap();
    let reader = gitlab.range_reader(
        &SourceOrigin::new(Default::default(), "g", "p"),
        &format!("{base}/g/p/-/releases/v1/downloads/x.deb"),
    );
    assert_eq!(reader.read_at(0, 8).await.unwrap(), data[..8]);
    assert_eq!(reader.read_at(8, 8).await.unwrap(), data[8..16]);
}

#[tokio::test]
async fn an_expired_redirect_target_is_resolved_again_without_the_token() {
    let forge = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    let base = forge.uri().replace("127.0.0.1", "localhost");
    let data: Vec<u8> = (0..=255).collect();
    Mock::given(path("/g/p/-/releases/v1/downloads/x.deb"))
        .and(header("authorization", "Bearer glpat"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/x.deb", elsewhere.uri())),
        )
        // Once more for the probe of where the link leads.
        .expect(3)
        .mount(&forge)
        .await;
    let served = data.clone();
    Mock::given(path("/x.deb"))
        .respond_with(move |req: &Request| partial(&served, req))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&elsewhere)
        .await;
    Mock::given(path("/x.deb"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(1)
        .with_priority(2)
        .mount(&elsewhere)
        .await;
    let served = data.clone();
    Mock::given(path("/x.deb"))
        .respond_with(move |req: &Request| partial(&served, req))
        .with_priority(3)
        .mount(&elsewhere)
        .await;
    let gitlab = GitLab::with_guard(&base, Some("glpat".into()), loopback(&base)).unwrap();
    let reader = gitlab.range_reader(
        &SourceOrigin::new(Default::default(), "g", "p"),
        &format!("{base}/g/p/-/releases/v1/downloads/x.deb"),
    );
    assert_eq!(reader.read_at(0, 8).await.unwrap(), data[..8]);
    assert_eq!(reader.read_at(8, 8).await.unwrap(), data[8..16]);
    let requests = elsewhere.received_requests().await.unwrap();
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .all(|r| !r.headers.contains_key("authorization"))
    );
}

#[tokio::test]
async fn the_forge_s_internal_host_stays_refused_on_other_ports() {
    let forge = MockServer::start().await;
    let service = MockServer::start().await;
    Mock::given(path("/secret"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"secret".to_vec()))
        .mount(&service)
        .await;
    // `localhost` is the forge, internal, exempt on its own port only.
    let base = forge.uri().replace("127.0.0.1", "localhost");
    let gitlab = GitLab::with_guard(&base, Some("glpat".into()), loopback(&base)).unwrap();
    let elsewhere = format!("http://localhost:{}/secret", service.address().port());
    // Refused by the resolver of the anonymous guard, not by the forge's.
    let origin = SourceOrigin::new(Default::default(), "g", "p");
    let Err(err) = gitlab.download(&origin, &elsewhere).await else {
        panic!("downloaded from the forge's internal host")
    };
    assert!(!err.to_string().contains("off its own address"), "{err}");
    let err = gitlab
        .range_reader(&origin, &elsewhere)
        .read_at(0, 4)
        .await
        .unwrap_err();
    assert!(!err.to_string().contains("off its own address"), "{err}");
    assert!(service.received_requests().await.unwrap().is_empty());
}

/// Asserts the request carries neither the token nor a cookie.
fn bare(req: &Request) {
    assert!(
        !req.headers.contains_key("authorization"),
        "token sent to {}",
        req.url
    );
    assert!(
        !req.headers.contains_key("cookie"),
        "cookie sent to {}",
        req.url
    );
}

/// A path of the forge's own origin outside the project's file routes:
/// read without the token, downloaded or by ranges.
#[tokio::test]
async fn the_forge_s_origin_outside_file_routes_is_read_anonymously() {
    use futures_util::StreamExt;
    let forge = MockServer::start().await;
    let base = forge.uri().replace("127.0.0.1", "localhost");
    let data: Vec<u8> = (0..=255).collect();
    let served = data.clone();
    Mock::given(path("/storage/x.deb"))
        .respond_with(move |req: &Request| {
            bare(req);
            match req.headers.get("range") {
                Some(_) => partial(&served, req),
                None => ResponseTemplate::new(200).set_body_bytes(served.clone()),
            }
        })
        .mount(&forge)
        .await;
    let gitlab = GitLab::with_guard(&base, Some("glpat".into()), loopback(&base)).unwrap();
    let origin = SourceOrigin::new(Default::default(), "g", "p");
    let url = format!("{base}/storage/x.deb");
    let download = gitlab.download(&origin, &url).await.unwrap();
    assert_eq!(
        download.body.map(|c| c.unwrap().to_vec()).concat().await,
        data
    );
    let reader = gitlab.range_reader(&origin, &url);
    assert_eq!(reader.read_at(0, 8).await.unwrap(), data[..8]);
    let reads = forge
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/storage/x.deb")
        .count();
    assert_eq!(reads, 2);
}

/// A project file redirecting to the forge's host on another port or
/// scheme: that address never sees the token.
#[tokio::test]
async fn a_redirect_to_another_port_or_scheme_never_carries_the_token() {
    let forge = MockServer::start().await;
    let other = MockServer::start().await;
    let base = forge.uri().replace("127.0.0.1", "localhost");
    let other_port = format!("http://localhost:{}/x.deb", other.address().port());
    let other_scheme = base.replace("http://", "https://") + "/tls/x.deb";
    for (file, target) in [("port.deb", &other_port), ("scheme.deb", &other_scheme)] {
        Mock::given(path(format!("/g/p/-/releases/v1/downloads/{file}")))
            .respond_with(ResponseTemplate::new(302).insert_header("location", target.as_str()))
            .mount(&forge)
            .await;
    }
    Mock::given(path("/x.deb"))
        .respond_with(|req: &Request| {
            bare(req);
            ResponseTemplate::new(200).set_body_bytes(b"other".to_vec())
        })
        .mount(&other)
        .await;
    let gitlab = GitLab::with_guard(&base, Some("glpat".into()), loopback(&base)).unwrap();
    let origin = SourceOrigin::new(Default::default(), "g", "p");
    for file in ["port.deb", "scheme.deb"] {
        let url = format!("{base}/g/p/-/releases/v1/downloads/{file}");
        let _ = gitlab.download(&origin, &url).await;
        let _ = gitlab.range_reader(&origin, &url).read_at(0, 4).await;
    }
    for req in other.received_requests().await.unwrap() {
        bare(&req);
    }
    for req in forge.received_requests().await.unwrap() {
        assert!(
            !req.url.path().starts_with("/tls/") || !req.headers.contains_key("authorization"),
            "token sent over another scheme"
        );
    }
}

/// A project file redirecting within the project, then into another one:
/// the token stops at the hop leaving the project.
#[tokio::test]
async fn a_redirect_chain_leaving_the_project_drops_the_token() {
    use futures_util::StreamExt;
    let forge = MockServer::start().await;
    let base = forge.uri().replace("127.0.0.1", "localhost");
    let data: Vec<u8> = (0..=255).collect();
    Mock::given(path("/g/p/-/releases/v1/downloads/x.deb"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", "/g/p/-/package_files/7/download"),
        )
        .mount(&forge)
        .await;
    Mock::given(path("/g/p/-/package_files/7/download"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", "/other/b/-/raw/main/x.deb"),
        )
        .mount(&forge)
        .await;
    let served = data.clone();
    Mock::given(path("/other/b/-/raw/main/x.deb"))
        .respond_with(move |req: &Request| {
            bare(req);
            match req.headers.get("range") {
                Some(_) => partial(&served, req),
                None => ResponseTemplate::new(200).set_body_bytes(served.clone()),
            }
        })
        .mount(&forge)
        .await;
    let gitlab = GitLab::with_guard(&base, Some("glpat".into()), loopback(&base)).unwrap();
    let origin = SourceOrigin::new(Default::default(), "g", "p");
    let url = format!("{base}/g/p/-/releases/v1/downloads/x.deb");
    let download = gitlab.download(&origin, &url).await.unwrap();
    assert_eq!(
        download.body.map(|c| c.unwrap().to_vec()).concat().await,
        data
    );
    let reader = gitlab.range_reader(&origin, &url);
    assert_eq!(reader.read_at(0, 8).await.unwrap(), data[..8]);
    let reached = forge
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/other/b/-/raw/main/x.deb")
        .count();
    assert_eq!(reached, 2);
}

/// Files of the forge's origin read without the token never send back a
/// cookie the forge set: the clients keep none.
#[tokio::test]
async fn anonymous_reads_on_the_forge_keep_no_cookie() {
    use futures_util::StreamExt;
    let forge = MockServer::start().await;
    let base = forge.uri().replace("127.0.0.1", "localhost");
    Mock::given(path("/other/b/-/raw/main/x.deb"))
        .respond_with(|req: &Request| {
            bare(req);
            ResponseTemplate::new(200)
                .insert_header("set-cookie", "_gitlab_session=abc; Path=/")
                .set_body_bytes(b"public".to_vec())
        })
        .mount(&forge)
        .await;
    let gitlab = GitLab::with_guard(&base, Some("glpat".into()), loopback(&base)).unwrap();
    let origin = SourceOrigin::new(Default::default(), "g", "p");
    let url = format!("{base}/other/b/-/raw/main/x.deb");
    for _ in 0..3 {
        let download = gitlab.download(&origin, &url).await.unwrap();
        assert_eq!(
            download.body.map(|c| c.unwrap().to_vec()).concat().await,
            b"public"
        );
    }
    let reads = forge
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path() == "/other/b/-/raw/main/x.deb")
        .count();
    assert_eq!(reads, 3);
}
