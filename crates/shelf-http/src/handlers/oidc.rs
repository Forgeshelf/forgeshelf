//! Sign-in with the configured OpenID Connect provider.

use actix_web::cookie::{Cookie, SameSite};
use actix_web::http::header;
use actix_web::{HttpRequest, HttpResponse, web};
use serde::{Deserialize, Serialize};
use shelf_core::model::Role;
use shelf_core::repository::UserRepository;
use shelf_core::user::{ExternalIdentity, NewExternalUser, User};
use shelf_persistence::SeaOrmRepository;

use crate::auth::AuthSettings;
use crate::handlers::auth::session_cookie;
use crate::handlers::error::ApiError;
use crate::oidc::{OidcIdentity, OidcService, safe_redirect};

/// Binds a started sign-in to the browser that started it.
const STATE_COOKIE: &str = "forgeshelf_oidc_state";
pub const PROVIDER: &str = "oidc";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderView {
    id: &'static str,
    name: String,
    /// Where the browser goes to sign in.
    start_url: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersView {
    providers: Vec<ProviderView>,
}

/// `GET /api/v1/auth/providers`: the sign-in buttons to show. Public.
pub async fn providers(oidc: Option<web::Data<OidcService>>) -> web::Json<ProvidersView> {
    let providers = oidc
        .map(|o| ProviderView {
            id: PROVIDER,
            name: o.config().name.clone(),
            start_url: "/api/v1/auth/oidc/start",
        })
        .into_iter()
        .collect();
    web::Json(ProvidersView { providers })
}

#[derive(Deserialize)]
pub struct StartQuery {
    redirect: Option<String>,
}

fn state_cookie(req: &HttpRequest, value: String, max_age_secs: i64) -> Cookie<'static> {
    Cookie::build(STATE_COOKIE, value)
        .path("/api/v1/auth/oidc")
        .http_only(true)
        // Lax: sent back on the provider's top-level redirect.
        .same_site(SameSite::Lax)
        .secure(req.connection_info().scheme() == "https")
        .max_age(actix_web::cookie::time::Duration::seconds(max_age_secs))
        .finish()
}

/// The login page shows `error`.
fn back_to_login(code: &str) -> HttpResponse {
    HttpResponse::Found()
        .insert_header((header::LOCATION, format!("/login?error={code}")))
        .finish()
}

/// `GET /api/v1/auth/oidc/start?redirect=/path`: to the provider.
pub async fn start(
    req: HttpRequest,
    oidc: Option<web::Data<OidcService>>,
    query: web::Query<StartQuery>,
) -> HttpResponse {
    let Some(oidc) = oidc else {
        return back_to_login("sso_unavailable");
    };
    let provider = match oidc.provider().await {
        Ok(p) => p,
        Err(e) => {
            log::error!("OIDC: {e}");
            return back_to_login("sso_unavailable");
        }
    };
    match provider.start(query.redirect.as_deref().unwrap_or("/")) {
        Ok((url, state)) => HttpResponse::Found()
            .cookie(state_cookie(&req, state, 600))
            .insert_header((header::LOCATION, url))
            .finish(),
        Err(e) => {
            log::error!("OIDC: {e}");
            back_to_login("sso_unavailable")
        }
    }
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// `GET /api/v1/auth/oidc/callback`: back from the provider; on success the
/// session cookie is set and the browser goes to the login page, which
/// picks the session up and goes on.
pub async fn callback(
    req: HttpRequest,
    oidc: Option<web::Data<OidcService>>,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
    query: web::Query<CallbackQuery>,
) -> HttpResponse {
    let Some(oidc) = oidc else {
        return back_to_login("sso_unavailable");
    };
    let clear = state_cookie(&req, String::new(), 0);
    let fail = |code: &str| {
        let mut resp = back_to_login(code);
        let _ = resp.add_cookie(&clear);
        resp
    };
    if let Some(error) = &query.error {
        log::info!("OIDC sign-in refused by the provider: {error}");
        return fail("sso_denied");
    }
    let (Some(code), Some(state)) = (&query.code, &query.state) else {
        return fail("sso_failed");
    };
    // The state must be the one this browser started.
    if req
        .cookie(STATE_COOKIE)
        .map(|c| c.value().to_owned())
        .as_deref()
        != Some(state.as_str())
    {
        log::warn!("OIDC callback without the matching state cookie");
        return fail("sso_failed");
    }
    let provider = match oidc.provider().await {
        Ok(p) => p,
        Err(e) => {
            log::error!("OIDC: {e}");
            return fail("sso_unavailable");
        }
    };
    let (identity, redirect) = match provider.complete(state, code).await {
        Ok(done) => done,
        Err(e) => {
            log::warn!("OIDC sign-in failed: {e}");
            return fail("sso_failed");
        }
    };
    let user = match account(&repo, oidc.config(), &identity).await {
        Ok(Some(user)) => user,
        Ok(None) => return fail("sso_no_account"),
        Err(e) => {
            log::error!("OIDC account: {e}");
            return fail("sso_failed");
        }
    };
    let Ok((token, _)) = settings.issue(user.id) else {
        return fail("sso_failed");
    };
    let mut resp = HttpResponse::Found()
        .cookie(session_cookie(&req, token, settings.ttl()))
        .insert_header((
            header::LOCATION,
            format!(
                "/login?sso=done&redirect={}",
                urlencode(&safe_redirect(&redirect))
            ),
        ))
        .finish();
    let _ = resp.add_cookie(&clear);
    resp
}

/// The account of `identity`: found by its subject, else created when the
/// provider allows it. None: no account may sign in (unknown, not in the
/// required group, or disabled).
pub async fn account(
    repo: &SeaOrmRepository,
    config: &crate::oidc::OidcConfig,
    identity: &OidcIdentity,
) -> Result<Option<User>, ApiError> {
    if let Some(group) = &config.required_group
        && !identity.groups.iter().any(|g| g == group)
    {
        log::info!("OIDC: {} is not in {group}", identity.subject);
        return Ok(None);
    }
    let external = ExternalIdentity {
        provider: PROVIDER.into(),
        subject: identity.subject.clone(),
    };
    let user = match repo.find_user_by_external(&external).await? {
        Some(user) => user,
        None if config.auto_create => {
            let base = username_from(identity);
            let mut username = base.clone();
            let mut n = 2;
            while repo.find_user_by_username(&username).await?.is_some() {
                username = format!("{base}-{n}");
                n += 1;
            }
            log::info!(
                "OIDC: creating the account {username} for {}",
                identity.subject
            );
            repo.create_external_user(NewExternalUser {
                display_name: identity.name.clone().unwrap_or_else(|| username.clone()),
                username,
                role: Role::User,
                identity: external,
            })
            .await?
        }
        None => return Ok(None),
    };
    Ok((!user.is_disabled()).then_some(user))
}

/// A user name from the provider's claims: the preferred user name, else
/// the email's local part, else the subject; letters, digits, dots,
/// dashes and underscores only.
fn username_from(identity: &OidcIdentity) -> String {
    let raw = identity
        .username
        .clone()
        .or_else(|| {
            identity
                .email
                .as_ref()
                .and_then(|e| e.split('@').next().map(str::to_owned))
        })
        .unwrap_or_else(|| identity.subject.clone());
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(48)
        .collect();
    if clean.is_empty() {
        "user".to_owned()
    } else {
        clean
    }
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(username: Option<&str>, email: Option<&str>) -> OidcIdentity {
        OidcIdentity {
            subject: "4f2a-sub".into(),
            username: username.map(Into::into),
            name: None,
            email: email.map(Into::into),
            groups: vec![],
        }
    }

    #[test]
    fn user_names_come_from_the_claims_cleaned() {
        assert_eq!(username_from(&identity(Some("alice"), None)), "alice");
        assert_eq!(
            username_from(&identity(Some("Bob Smith!"), None)),
            "BobSmith"
        );
        assert_eq!(
            username_from(&identity(None, Some("carol@example.org"))),
            "carol"
        );
        assert_eq!(username_from(&identity(None, None)), "4f2a-sub");
        assert_eq!(username_from(&identity(Some("été"), None)), "t");
    }
}
