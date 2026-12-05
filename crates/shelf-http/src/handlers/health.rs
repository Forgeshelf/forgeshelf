use actix_web::{HttpResponse, web};
use serde::Serialize;
use shelf_persistence::SeaOrmRepository;

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
    database: &'static str,
}

/// `GET /health`: liveness probe, used by Docker and the web front.
/// Answers 503 when the database does not respond.
pub async fn get(repo: web::Data<SeaOrmRepository>) -> HttpResponse {
    let db_up = repo.connection().ping().await.is_ok();
    let body = HealthResponse {
        status: if db_up { "ok" } else { "degraded" },
        version: env!("CARGO_PKG_VERSION"),
        database: if db_up { "up" } else { "down" },
    };
    if db_up {
        HttpResponse::Ok().json(body)
    } else {
        HttpResponse::ServiceUnavailable().json(body)
    }
}
