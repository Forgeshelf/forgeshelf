use actix_web::middleware::from_fn;
use actix_web::{App, HttpResponse, test, web};
use shelf_http::request_id;

#[actix_web::test]
async fn every_response_gets_a_fresh_server_side_request_id() {
    let app = test::init_service(App::new().wrap(from_fn(request_id::assign)).route(
        "/",
        web::get().to(|| async { HttpResponse::Ok().body(request_id::current().unwrap()) }),
    ))
    .await;

    let mut seen = Vec::new();
    for _ in 0..2 {
        let resp = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/")
                .insert_header((request_id::HEADER, "forged"))
                .to_request(),
        )
        .await;
        let header = resp
            .headers()
            .get(request_id::HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let body = test::read_body(resp).await;
        assert_eq!(body, header.as_bytes());
        assert!(uuid::Uuid::parse_str(&header).is_ok());
        seen.push(header);
    }
    assert_ne!(seen[0], seen[1]);
}
