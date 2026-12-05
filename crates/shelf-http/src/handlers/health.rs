use actix_web::{HttpResponse, web};
use sea_orm::DatabaseConnection;
use serde::Serialize;

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
    database: &'static str,
}

/// `GET /health`: liveness probe, used by Docker and the web front.
/// Answers 503 when the database does not respond.
pub async fn get(db: web::Data<DatabaseConnection>) -> HttpResponse {
    let db_up = db.ping().await.is_ok();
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
