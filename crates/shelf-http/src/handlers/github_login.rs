//! Sign-in with GitHub (OAuth app).

use actix_web::http::header;
use actix_web::{HttpRequest, HttpResponse, web};
use shelf_persistence::SeaOrmRepository;

use crate::auth::AuthSettings;
use crate::github_login::{GithubLogin, PROVIDER};
use crate::handlers::oidc::{
    CallbackQuery, Policy, StartQuery, back_to_login, fail, finish, state_cookie, state_matches,
};
use crate::rbac::Rbac;

/// `GET /api/v1/auth/github/start?redirect=/path`: to GitHub.
pub async fn start(
    req: HttpRequest,
    github: Option<web::Data<GithubLogin>>,
    query: web::Query<StartQuery>,
) -> HttpResponse {
    let Some(github) = github else {
        return back_to_login("sso_unavailable");
    };
    let (url, state) = github.start(query.redirect.as_deref().unwrap_or("/"));
    HttpResponse::Found()
        .cookie(state_cookie(&req, PROVIDER, state, 600))
        .insert_header((header::LOCATION, url))
        .finish()
}

/// `GET /api/v1/auth/github/callback`: back from GitHub.
pub async fn callback(
    req: HttpRequest,
    github: Option<web::Data<GithubLogin>>,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
    rbac: web::Data<Rbac>,
    query: web::Query<CallbackQuery>,
) -> HttpResponse {
    let Some(github) = github else {
        return back_to_login("sso_unavailable");
    };
    if let Some(error) = &query.error {
        log::info!("GitHub sign-in refused: {error}");
        return fail(&req, PROVIDER, "sso_denied");
    }
    let (Some(code), Some(state)) = (&query.code, &query.state) else {
        return fail(&req, PROVIDER, "sso_failed");
    };
    if !state_matches(&req, PROVIDER, state) {
        log::warn!("GitHub callback without the matching state cookie");
        return fail(&req, PROVIDER, "sso_failed");
    }
    let (identity, redirect) = match github.complete(state, code).await {
        Ok(done) => done,
        Err(e) => {
            log::warn!("GitHub sign-in failed: {e}");
            return fail(&req, PROVIDER, "sso_failed");
        }
    };
    let config = github.config();
    let policy = Policy {
        provider: PROVIDER,
        auto_create: config.auto_create,
        required_group: config.required_group.as_deref(),
    };
    finish(&req, &repo, &settings, &rbac, &policy, &identity, &redirect).await
}
