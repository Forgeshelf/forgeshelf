//! Forgeshelf HTTP server: routes, middleware and configuration.

use actix_cors::Cors;
use actix_web::error::JsonPayloadError;
use actix_web::web;

use crate::config::Config;
use crate::handlers::error::ApiError;

pub mod auth;
pub mod built;
pub mod cache;
pub mod config;
pub mod forges;
pub mod github_login;
pub mod handlers;
pub mod icons;
pub mod janitor;
pub mod ldap;
pub mod metrics;
pub mod notify;
pub mod oidc;
pub mod rbac;
pub mod request_id;
pub mod signing;
pub mod task_hub;
pub mod throttle;
pub mod tokens;
pub mod visibility;
pub mod web_ui;
pub mod worker;

/// Register every route. Shared by `main` and the integration tests.
pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.app_data(web::JsonConfig::default().error_handler(|err, _| {
        log::debug!("invalid request body: {err}");
        match err {
            JsonPayloadError::Overflow { .. } | JsonPayloadError::OverflowKnownLength { .. } => {
                ApiError::PayloadTooLarge("request body too large".into())
            }
            JsonPayloadError::ContentType => {
                ApiError::UnsupportedMediaType("expected a JSON body".into())
            }
            _ => ApiError::bad_request("invalid request body"),
        }
        .into()
    }))
    .app_data(web::QueryConfig::default().error_handler(|err, _| {
        log::debug!("invalid query: {err}");
        ApiError::bad_request("invalid query parameters").into()
    }))
    .app_data(web::PathConfig::default().error_handler(|err, _| {
        log::debug!("invalid path: {err}");
        ApiError::not_found("resource not found").into()
    }));

    cfg.route("/health", web::get().to(handlers::health::get))
        .route("/ready", web::get().to(handlers::metrics::ready))
        .route("/metrics", web::get().to(handlers::metrics::get))
        // Package repositories: GET and HEAD, as apt and dnf use both.
        .service(
            web::resource("/apt/{tail:.*}")
                .route(web::get().to(handlers::repos::apt))
                .route(web::head().to(handlers::repos::apt)),
        )
        .service(
            web::resource("/rpm/{tail:.*}")
                .route(web::get().to(handlers::repos::rpm))
                .route(web::head().to(handlers::repos::rpm)),
        )
        .service(
            web::resource("/fdroid/{tail:.*}")
                .route(web::get().to(handlers::repos::fdroid))
                .route(web::head().to(handlers::repos::fdroid)),
        )
        .service(
            web::resource("/appimage/{tail:.*}")
                .route(web::get().to(handlers::repos::appimage))
                .route(web::head().to(handlers::repos::appimage)),
        )
        .service(
            web::resource("/arch/{tail:.*}")
                .route(web::get().to(handlers::repos::arch))
                .route(web::head().to(handlers::repos::arch)),
        )
        .service(
            web::resource("/alpine/{tail:.*}")
                .route(web::get().to(handlers::repos::alpine))
                .route(web::head().to(handlers::repos::alpine)),
        )
        .service(
            web::resource("/gh/{owner}/{repo}/{format}/{tail:.*}")
                .route(web::get().to(handlers::repos::source_shelf))
                .route(web::head().to(handlers::repos::source_shelf)),
        )
        .service(
            web::resource("/s/{shelf}/{format}/{tail:.*}")
                .route(web::get().to(handlers::repos::shelf))
                .route(web::head().to(handlers::repos::shelf)),
        )
        .service(
            web::scope("/api/v1")
                .service(
                    web::scope("/auth")
                        .route("/login", web::post().to(handlers::auth::login))
                        .route("/logout", web::post().to(handlers::auth::logout))
                        .route("/me", web::get().to(handlers::auth::me))
                        .route("/session", web::get().to(handlers::auth::session))
                        .route("/providers", web::get().to(handlers::oidc::providers))
                        .route("/oidc/start", web::get().to(handlers::oidc::start))
                        .route("/oidc/callback", web::get().to(handlers::oidc::callback))
                        .route(
                            "/github/start",
                            web::get().to(handlers::github_login::start),
                        )
                        .route(
                            "/github/callback",
                            web::get().to(handlers::github_login::callback),
                        )
                        .route("/ldap/check", web::post().to(handlers::ldap::check)),
                )
                .route("/events", web::get().to(handlers::events::list))
                .route("/events/summary", web::get().to(handlers::events::summary))
                .route("/signing-key", web::get().to(handlers::signing::get))
                .route("/shelves", web::get().to(handlers::shelves::list))
                .route("/shelves", web::post().to(handlers::shelves::create))
                .route("/shelves/{id}", web::put().to(handlers::shelves::update))
                .route("/shelves/{id}", web::delete().to(handlers::shelves::delete))
                .route(
                    "/shelves/{id}/signing-key",
                    web::post().to(handlers::shelves::create_signing_key),
                )
                .route(
                    "/shelves/{id}/signing-key",
                    web::delete().to(handlers::shelves::delete_signing_key),
                )
                .route(
                    "/shelves/{id}/environments",
                    web::get().to(handlers::environments::list),
                )
                .route(
                    "/shelves/{id}/environments",
                    web::post().to(handlers::environments::create),
                )
                .service(
                    web::scope("/environments")
                        .route(
                            "/{id}/promote",
                            web::post().to(handlers::environments::promote),
                        )
                        .route(
                            "/{id}/rollback",
                            web::post().to(handlers::environments::rollback),
                        )
                        .route("/{id}", web::delete().to(handlers::environments::delete)),
                )
                .route(
                    "/shelves/{id}/visibility",
                    web::put().to(handlers::shelves::set_visibility),
                )
                .service(
                    web::scope("/api-tokens")
                        .route("", web::get().to(handlers::api_tokens::list))
                        .route("", web::post().to(handlers::api_tokens::create))
                        .route("/{id}", web::delete().to(handlers::api_tokens::revoke)),
                )
                .service(
                    web::scope("/read-tokens")
                        .route("", web::get().to(handlers::tokens::list))
                        .route("", web::post().to(handlers::tokens::create))
                        .route("/{id}", web::delete().to(handlers::tokens::revoke)),
                )
                .route("/cache", web::get().to(handlers::cache_stats::get))
                .route("/assets/{sha256}/icon", web::get().to(handlers::icons::get))
                .service(
                    web::scope("/tasks")
                        .route("", web::get().to(handlers::tasks::list))
                        .route("/events", web::get().to(handlers::tasks::events))
                        .route("/{id}", web::get().to(handlers::tasks::get)),
                )
                .route(
                    "/forge/repositories",
                    web::get().to(handlers::forge::search),
                )
                .route("/forge/preview", web::get().to(handlers::forge::preview))
                .route("/forges", web::get().to(handlers::forge::list))
                .service(
                    web::scope("/notifications")
                        .route("", web::get().to(handlers::notifications::list))
                        .route("", web::post().to(handlers::notifications::create))
                        .route("/{id}", web::put().to(handlers::notifications::update))
                        .route("/{id}", web::delete().to(handlers::notifications::delete))
                        .route("/{id}/test", web::post().to(handlers::notifications::test)),
                )
                .service(
                    web::scope("/group-rules")
                        .route("", web::get().to(handlers::group_rules::list))
                        .route("", web::post().to(handlers::group_rules::create))
                        .route("/{id}", web::delete().to(handlers::group_rules::delete)),
                )
                .service(
                    web::scope("/users")
                        .route("", web::get().to(handlers::users::list))
                        .route("", web::post().to(handlers::users::create))
                        .route("/{id}", web::put().to(handlers::users::update))
                        .route("/{id}/grants", web::put().to(handlers::users::set_grants))
                        .route("/{id}/unlock", web::post().to(handlers::users::unlock))
                        .route(
                            "/{id}/identity",
                            web::put().to(handlers::users::link_identity),
                        )
                        .route(
                            "/{id}/identity",
                            web::delete().to(handlers::users::unlink_identity),
                        ),
                )
                .service(
                    web::scope("/sources")
                        .route("", web::get().to(handlers::sources::list))
                        .route("", web::post().to(handlers::sources::create))
                        .route("/{id}", web::get().to(handlers::sources::get))
                        .route("/{id}", web::put().to(handlers::sources::update))
                        .route("/{id}", web::delete().to(handlers::sources::delete))
                        .route("/{id}/poll", web::post().to(handlers::sources::poll))
                        .route("/{id}/recipe", web::get().to(handlers::recipes::get))
                        .route("/{id}/recipe", web::put().to(handlers::recipes::put))
                        .route("/{id}/recipe", web::delete().to(handlers::recipes::delete))
                        .route(
                            "/{id}/recipe/access",
                            web::get().to(handlers::recipes::access),
                        )
                        .route(
                            "/{id}/recipe/preview",
                            web::post().to(handlers::recipes::preview),
                        )
                        .route("/{id}/builds", web::get().to(handlers::recipes::builds))
                        .route(
                            "/{id}/builds/retry",
                            web::post().to(handlers::recipes::retry),
                        )
                        .route("/{id}/releases", web::get().to(handlers::sources::releases)),
                )
                .default_service(web::to(api_not_found)),
        );
}

/// `http://localhost`, `http://127.0.0.1` or `http://[::1]`, with any port.
fn is_local_dev_origin(origin: &str) -> bool {
    let Some(rest) = origin.strip_prefix("http://") else {
        return false;
    };
    ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
        rest.strip_prefix(host).is_some_and(|port| {
            port.is_empty()
                || port
                    .strip_prefix(':')
                    .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        })
    })
}

/// Unknown `/api/v1/*` routes answer JSON like every other API error.
async fn api_not_found() -> Result<web::Json<()>, ApiError> {
    Err(ApiError::not_found("resource not found"))
}

/// CORS: in dev mode, any `http://localhost` port (a front served apart),
/// otherwise only the listed origins (none by default: the front is
/// served from the same origin).
pub fn build_cors(config: &Config) -> Cors {
    if config.dev_mode {
        return Cors::default()
            .allowed_origin_fn(|origin, _| origin.to_str().is_ok_and(is_local_dev_origin))
            .allowed_methods(["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"])
            .allow_any_header()
            .expose_headers([request_id::HEADER])
            .supports_credentials()
            .max_age(3600);
    }
    config.allowed_origins.iter().fold(
        Cors::default()
            .allowed_methods(["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"])
            .allow_any_header()
            .expose_headers([request_id::HEADER])
            // The session cookie travels with cross-origin requests from
            // the allowed origins only.
            .supports_credentials()
            .max_age(3600),
        |cors, origin| cors.allowed_origin(origin),
    )
}

#[cfg(test)]
mod tests {
    use super::is_local_dev_origin;

    #[test]
    fn dev_mode_reflects_local_http_origins_only() {
        for origin in [
            "http://localhost",
            "http://localhost:5173",
            "http://127.0.0.1:15173",
            "http://[::1]:8080",
        ] {
            assert!(is_local_dev_origin(origin), "{origin}");
        }
        for origin in [
            "https://localhost:5173",
            "http://localhost.evil.example",
            "http://localhost:5173.evil.example",
            "http://localhost:",
            "http://127.0.0.1.nip.io",
            "http://evil.example",
            "null",
        ] {
            assert!(!is_local_dev_origin(origin), "{origin}");
        }
    }
}
