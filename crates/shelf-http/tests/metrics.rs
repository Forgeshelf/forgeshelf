//! Prometheus metrics and the readiness probe.

mod common;

use std::sync::Arc;

use actix_web::middleware::from_fn;
use actix_web::{App, test, web};

#[actix_web::test]
async fn metrics_count_requests_by_route_and_report_the_state() {
    let repo = common::repo().await;
    let forge = Arc::new(common::FileForge::default());
    let cache = web::Data::new(common::test_cache(&repo, forge));
    let hub = shelf_http::task_hub::TaskHub::new(Arc::new(repo.clone()));
    hub.begin("publish", None)
        .finish(Ok(Some("done".into())))
        .await;
    shelf_sync::Publisher::new(Arc::new(repo.clone()), common::test_key().signer)
        .publish_all(chrono::Utc::now())
        .await
        .unwrap();
    let app = test::init_service(
        App::new()
            .wrap(from_fn(shelf_http::metrics::track))
            .app_data(web::Data::new(repo.clone()))
            .app_data(cache)
            .app_data(web::Data::new(hub))
            .app_data(web::Data::new(shelf_http::metrics::HttpMetrics::default()))
            .route("/health", web::get().to(shelf_http::handlers::health::get))
            .route(
                "/ready",
                web::get().to(shelf_http::handlers::metrics::ready),
            )
            .route(
                "/metrics",
                web::get().to(shelf_http::handlers::metrics::get),
            ),
    )
    .await;

    for _ in 0..3 {
        test::call_service(&app, test::TestRequest::get().uri("/health").to_request()).await;
    }
    test::call_service(
        &app,
        test::TestRequest::get().uri("/nowhere/a/b").to_request(),
    )
    .await;

    let resp = test::call_service(&app, test::TestRequest::get().uri("/ready").to_request()).await;
    assert_eq!(resp.status(), 200);
    let ready: serde_json::Value = test::read_body_json(resp).await;
    assert_eq!(
        ready,
        serde_json::json!({"ready": true, "database": "up", "storage": "up"})
    );

    let resp =
        test::call_service(&app, test::TestRequest::get().uri("/metrics").to_request()).await;
    assert_eq!(resp.status(), 200);
    assert!(
        resp.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/plain; version=0.0.4")
    );
    let text = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    // For `promtool check metrics`.
    if let Ok(path) = std::env::var("FORGESHELF_METRICS_OUT") {
        std::fs::write(path, &text).unwrap();
    }
    for expected in [
        "forgeshelf_http_requests_total{route=\"/health\",method=\"GET\",status=\"200\"} 3",
        "forgeshelf_http_requests_total{route=\"unmatched\",method=\"GET\",status=\"404\"} 1",
        "forgeshelf_cache_hits_total 0",
        "forgeshelf_cache_files 0",
        "forgeshelf_sources 0",
        "forgeshelf_tasks_total{kind=\"publish\",status=\"succeeded\"} 1",
        "forgeshelf_published_packages{format=\"apt\",shelf=\"default\",channel=\"stable\"} 0",
        "# TYPE forgeshelf_published_timestamp_seconds gauge",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in\n{text}");
    }
    assert!(
        !text.contains("format=\"alpine\""),
        "private shelves are left out without a token:\n{text}"
    );
    assert!(text.contains(&format!(
        "forgeshelf_build_info{{version=\"{}\"}} 1",
        env!("CARGO_PKG_VERSION")
    )));
}

#[actix_web::test]
async fn a_metrics_token_is_required_once_set_and_shows_every_shelf() {
    let repo = common::repo().await;
    let forge = Arc::new(common::FileForge::default());
    let cache = web::Data::new(common::test_cache(&repo, forge));
    let hub = shelf_http::task_hub::TaskHub::new(Arc::new(repo.clone()));
    shelf_sync::Publisher::new(Arc::new(repo.clone()), common::test_key().signer)
        .publish_all(chrono::Utc::now())
        .await
        .unwrap();
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(repo.clone()))
            .app_data(cache)
            .app_data(web::Data::new(hub))
            .app_data(web::Data::new(shelf_http::metrics::HttpMetrics::default()))
            .app_data(web::Data::new(
                shelf_http::handlers::metrics::MetricsAccess {
                    token: Some("m3trics".into()),
                },
            ))
            .route(
                "/metrics",
                web::get().to(shelf_http::handlers::metrics::get),
            ),
    )
    .await;
    let scrape = |authorization: Option<&str>| {
        let mut req = test::TestRequest::get().uri("/metrics");
        if let Some(value) = authorization {
            req = req.insert_header(("Authorization", value.to_owned()));
        }
        test::call_service(&app, req.to_request())
    };

    for refused in [
        None,
        Some("Bearer wrong"),
        Some("Basic m3trics"),
        Some("m3trics"),
    ] {
        let resp = scrape(refused).await;
        assert_eq!(resp.status(), 401, "{refused:?}");
        assert!(resp.headers().contains_key("www-authenticate"));
    }
    let resp = scrape(Some("bearer m3trics")).await;
    assert_eq!(resp.status(), 200);
    let text = String::from_utf8(test::read_body(resp).await.to_vec()).unwrap();
    assert!(text.contains("format=\"apt\",shelf=\"default\""));
    assert!(
        text.contains("format=\"alpine\",shelf=\"default\""),
        "with the token, private shelves too:\n{text}"
    );
}
