use std::path::PathBuf;

use actix_web::{App, test, web};
use shelf_http::web_ui;

/// A built interface: `index.html` and one asset, in a fresh directory.
fn web_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("forgeshelf-web-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(
        dir.join("index.html"),
        "<!doctype html><title>Forgeshelf</title>",
    )
    .unwrap();
    std::fs::write(dir.join("assets/app.js"), "console.log(1)").unwrap();
    dir
}

macro_rules! app {
    ($dir:expr) => {{
        let dir = $dir.clone();
        test::init_service(
            App::new()
                .wrap(web_ui::security_headers(true))
                .route("/health", web::get().to(|| async { "healthy" }))
                .configure(shelf_http::configure)
                .configure(move |cfg| web_ui::configure(cfg, &dir)),
        )
        .await
    }};
}

/// Status, body and Content-Security-Policy header of `GET uri`.
macro_rules! get {
    ($app:expr, $uri:expr) => {{
        let resp = test::call_service(&$app, test::TestRequest::get().uri($uri).to_request()).await;
        let status = resp.status().as_u16();
        let csp = resp
            .headers()
            .get("content-security-policy")
            .map(|v| v.to_str().unwrap().to_owned());
        let body = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
        (status, body, csp)
    }};
}

#[actix_web::test]
async fn serves_the_interface_with_the_security_headers() {
    let dir = web_dir();
    let app = app!(dir);
    let (status, body, csp) = get!(app, "/");
    assert_eq!(status, 200);
    assert!(body.contains("<title>Forgeshelf</title>"));
    assert_eq!(csp.as_deref(), Some(web_ui::CONTENT_SECURITY_POLICY));
    let resp = test::call_service(&app, test::TestRequest::get().uri("/").to_request()).await;
    let header = |name| resp.headers().get(name).map(|v| v.to_str().unwrap());
    assert_eq!(
        header("strict-transport-security"),
        Some(web_ui::STRICT_TRANSPORT_SECURITY)
    );
    assert_eq!(
        header("permissions-policy"),
        Some(web_ui::PERMISSIONS_POLICY)
    );
    let (status, body, _) = get!(app, "/assets/app.js");
    assert_eq!((status, body.as_str()), (200, "console.log(1)"));
}

#[actix_web::test]
async fn interface_routes_get_the_index_and_server_routes_win() {
    let dir = web_dir();
    let app = app!(dir);
    let (status, body, _) = get!(app, "/sources/42");
    assert_eq!(status, 200);
    assert!(body.contains("<title>Forgeshelf</title>"));
    let (status, body, csp) = get!(app, "/health");
    assert_eq!((status, body.as_str()), (200, "healthy"));
    assert!(csp.is_some(), "server routes get the headers too");
    let (status, body, _) = get!(app, "/api/v1/nope");
    assert_eq!(status, 404);
    assert!(body.contains("resource not found"), "API errors stay JSON");
}

#[actix_web::test]
async fn never_serves_files_outside_the_directory() {
    let dir = web_dir();
    std::fs::write(dir.parent().unwrap().join("forgeshelf-secret"), "secret").unwrap_or(());
    let app = app!(dir);
    for uri in ["/../forgeshelf-secret", "/%2e%2e/forgeshelf-secret"] {
        let (_, body, _) = get!(app, uri);
        assert!(!body.contains("secret"), "{uri} leaked a file");
    }
}

#[actix_web::test]
async fn a_directory_without_index_is_refused() {
    let dir = web_dir();
    assert!(web_ui::check_dir(&dir).is_ok());
    std::fs::remove_file(dir.join("index.html")).unwrap();
    assert!(web_ui::check_dir(&dir).is_err());
}

#[actix_web::test]
async fn built_files_are_cached_for_good_and_the_index_never() {
    let dir = web_dir();
    let app = app!(dir);
    let cache_control = |uri: &'static str| {
        let app = &app;
        async move {
            let resp =
                test::call_service(app, test::TestRequest::get().uri(uri).to_request()).await;
            let status = resp.status().as_u16();
            let value = resp
                .headers()
                .get("cache-control")
                .map(|v| v.to_str().unwrap().to_owned());
            (status, value)
        }
    };
    let immutable = Some("public, max-age=31536000, immutable".to_owned());
    let no_cache = Some("no-cache".to_owned());
    assert_eq!(cache_control("/assets/app.js").await, (200, immutable));
    for uri in ["/", "/index.html", "/sources/42"] {
        assert_eq!(cache_control(uri).await, (200, no_cache.clone()), "{uri}");
    }
    // Revalidated: still cached for good.
    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri("/assets/app.js").to_request(),
    )
    .await;
    let etag = resp.headers().get("etag").unwrap().clone();
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/assets/app.js")
            .insert_header(("if-none-match", etag))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status().as_u16(), 304);
    assert_eq!(
        resp.headers().get("cache-control").unwrap(),
        "public, max-age=31536000, immutable"
    );
    // A chunk of an older build: a plain 404, not the index as a script.
    assert_eq!(cache_control("/assets/gone.js").await, (404, no_cache));
}

#[actix_web::test]
async fn hsts_can_be_left_to_the_tls_proxy() {
    let dir = web_dir();
    let app = test::init_service(
        App::new()
            .wrap(web_ui::security_headers(false))
            .configure(move |cfg| web_ui::configure(cfg, &dir)),
    )
    .await;
    let resp = test::call_service(&app, test::TestRequest::get().uri("/").to_request()).await;
    assert!(resp.headers().get("strict-transport-security").is_none());
    assert!(resp.headers().get("content-security-policy").is_some());
}
