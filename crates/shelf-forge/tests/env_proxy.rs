//! Forge clients ignore `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY`: a
//! proxy resolves destinations out of the guard's reach. Alone in its
//! binary, as it sets the environment.

use futures_util::TryStreamExt;
use shelf_forge::{Forge, GitHub, Guard, SourceOrigin};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn forge_clients_ignore_the_proxy_environment() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_uri = format!("http://{}", listener.local_addr().unwrap());
    // SAFETY: the only test of this binary, and no runtime runs yet: no
    // other thread reads the environment.
    unsafe {
        for var in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"] {
            std::env::set_var(var, &proxy_uri);
        }
        std::env::set_var("ALL_PROXY", &proxy_uri);
        std::env::set_var("all_proxy", &proxy_uri);
        std::env::remove_var("NO_PROXY");
        std::env::remove_var("no_proxy");
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(check(listener));
}

async fn check(listener: std::net::TcpListener) {
    let proxy = MockServer::builder().listener(listener).start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("from the proxy"))
        .mount(&proxy)
        .await;

    reqwest::Client::new()
        .get("http://localhost:1/")
        .send()
        .await
        .unwrap();
    assert_eq!(
        proxy.received_requests().await.unwrap().len(),
        1,
        "a default client goes through HTTP_PROXY"
    );

    let strict = Guard::strict().client().build().unwrap();
    for url in ["http://localhost:1/", "https://localhost:1/"] {
        let err = strict.get(url).send().await.unwrap_err();
        assert!(
            format!("{err:?}").contains("internal addresses only"),
            "{url}: {err:?}"
        );
    }

    let forge = private_repo().await;
    let github = GitHub::new(&forge.uri(), Some("s3cret".into())).unwrap();
    let download = github
        .download(
            &SourceOrigin::new(Default::default(), "o", "r"),
            &format!("{}/o/r/releases/download/v1/tool.deb", forge.uri()),
        )
        .await
        .unwrap();
    let body: Vec<_> = download.body.try_collect().await.unwrap();
    assert_eq!(body.concat(), b"tool");

    assert_eq!(
        proxy.received_requests().await.unwrap().len(),
        1,
        "nothing more reached the proxy"
    );
}

/// A private repository: the API, called by its own client, redirects to
/// a signed URL fetched by the download client.
async fn private_repo() -> MockServer {
    let server = MockServer::start().await;
    let base = server.uri();
    Mock::given(path("/o/r/releases/download/v1/tool.deb"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(path("/repos/o/r/releases/tags/v1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "assets": [{"name": "tool.deb", "url": format!("{base}/repos/o/r/releases/assets/1")}]
        })))
        .mount(&server)
        .await;
    Mock::given(path("/repos/o/r/releases/assets/1"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", format!("{base}/signed/tool.deb")),
        )
        .mount(&server)
        .await;
    Mock::given(path("/signed/tool.deb"))
        .respond_with(ResponseTemplate::new(200).set_body_string("tool"))
        .mount(&server)
        .await;
    server
}
