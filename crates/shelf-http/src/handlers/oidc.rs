//! Sign-in with the configured OpenID Connect provider, and what every
//! provider sign-in shares: the state cookie, finding or creating the
//! account, group rules, the session.

use actix_web::cookie::{Cookie, SameSite};
use actix_web::http::header;
use actix_web::{HttpRequest, HttpResponse, web};
use serde::{Deserialize, Serialize};
use shelf_core::group_rule::access_from;
use shelf_core::model::Role;
use shelf_core::repository::UserRepository;
use shelf_core::user::{ExternalIdentity, NewExternalUser, User};
use shelf_persistence::SeaOrmRepository;

use crate::auth::AuthSettings;
use crate::handlers::auth::session_cookie;
use crate::handlers::error::ApiError;
use crate::handlers::tokens::reload;
use crate::oidc::{OidcService, ProviderIdentity, safe_redirect};
use crate::rbac::Rbac;

pub const PROVIDER: &str = "oidc";

/// How a provider lets people in.
pub struct Policy<'a> {
    pub provider: &'static str,
    /// Create an account at first sign-in.
    pub auto_create: bool,
    /// Only members of this group may sign in.
    pub required_group: Option<&'a str>,
}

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
    /// `all`, or `admins` when only administrators sign in with a password.
    local_login: &'static str,
    /// Name of the LDAP directory whose accounts sign in with the password
    /// form; null without one.
    directory: Option<String>,
}

/// `GET /api/v1/auth/providers`: the sign-in buttons to show. Public.
pub async fn providers(
    oidc: Option<web::Data<OidcService>>,
    github: Option<web::Data<crate::github_login::GithubLogin>>,
    ldap: Option<web::Data<crate::ldap::LdapAuth>>,
    settings: web::Data<AuthSettings>,
) -> web::Json<ProvidersView> {
    let mut providers: Vec<ProviderView> = oidc
        .map(|o| ProviderView {
            id: PROVIDER,
            name: o.config().name.clone(),
            start_url: "/api/v1/auth/oidc/start",
        })
        .into_iter()
        .collect();
    if github.is_some() {
        providers.push(ProviderView {
            id: crate::github_login::PROVIDER,
            name: "GitHub".to_owned(),
            start_url: "/api/v1/auth/github/start",
        });
    }
    web::Json(ProvidersView {
        providers,
        directory: ldap.map(|l| l.config().name.clone()),
        local_login: if settings.local_login_admins_only {
            "admins"
        } else {
            "all"
        },
    })
}

#[derive(Deserialize)]
pub struct StartQuery {
    pub redirect: Option<String>,
}

/// Binds a started sign-in to the browser that started it.
pub(crate) fn state_cookie(
    req: &HttpRequest,
    provider: &str,
    value: String,
    max_age_secs: i64,
) -> Cookie<'static> {
    Cookie::build(format!("forgeshelf_{provider}_state"), value)
        .path(format!("/api/v1/auth/{provider}"))
        .http_only(true)
        // Lax: sent back on the provider's top-level redirect.
        .same_site(SameSite::Lax)
        .secure(crate::handlers::auth::secure_cookies(req))
        .max_age(actix_web::cookie::time::Duration::seconds(max_age_secs))
        .finish()
}

/// The login page shows `error`.
pub(crate) fn back_to_login(code: &str) -> HttpResponse {
    HttpResponse::Found()
        .insert_header((header::LOCATION, format!("/login?error={code}")))
        .finish()
}

/// Back to the login page with `code`, the state cookie cleared.
pub(crate) fn fail(req: &HttpRequest, provider: &str, code: &str) -> HttpResponse {
    let mut resp = back_to_login(code);
    let _ = resp.add_cookie(&state_cookie(req, provider, String::new(), 0));
    resp
}

/// The `state` came back to the browser that started the sign-in.
pub(crate) fn state_matches(req: &HttpRequest, provider: &str, state: &str) -> bool {
    req.cookie(&format!("forgeshelf_{provider}_state"))
        .is_some_and(|c| c.value() == state)
}

/// Ends a provider sign-in: the account (found or created), its group
/// rules, then the session cookie and the way back through the login page.
pub(crate) async fn finish(
    req: &HttpRequest,
    repo: &SeaOrmRepository,
    settings: &AuthSettings,
    rbac: &Rbac,
    policy: &Policy<'_>,
    identity: &ProviderIdentity,
    redirect: &str,
) -> HttpResponse {
    let provider = policy.provider;
    let user = match account(repo, policy, identity).await {
        Ok(Some(user)) => user,
        Ok(None) => return fail(req, provider, "sso_no_account"),
        Err(e) => {
            log::error!("{provider} account: {e}");
            return fail(req, provider, "sso_failed");
        }
    };
    let user = match apply_rules(repo, rbac, &user, &identity.groups).await {
        Ok(user) => user,
        Err(e) => {
            log::error!("{provider} group rules: {e}");
            return fail(req, provider, "sso_failed");
        }
    };
    let Ok((token, _)) = settings.issue_for(&user) else {
        return fail(req, provider, "sso_failed");
    };
    let mut resp = HttpResponse::Found()
        .cookie(session_cookie(req, token, settings.ttl_for(&user)))
        .insert_header((
            header::LOCATION,
            format!(
                "/login?sso=done&redirect={}",
                urlencode(&safe_redirect(redirect))
            ),
        ))
        .finish();
    let _ = resp.add_cookie(&state_cookie(req, provider, String::new(), 0));
    resp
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
            .cookie(state_cookie(&req, PROVIDER, state, 600))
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
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

/// `GET /api/v1/auth/oidc/callback`: back from the provider; on success the
/// session cookie is set and the browser goes to the login page, which
/// picks the session up and goes on.
pub async fn callback(
    req: HttpRequest,
    oidc: Option<web::Data<OidcService>>,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
    rbac: web::Data<Rbac>,
    query: web::Query<CallbackQuery>,
) -> HttpResponse {
    let Some(oidc) = oidc else {
        return back_to_login("sso_unavailable");
    };
    if let Some(error) = &query.error {
        log::info!("OIDC sign-in refused by the provider: {error}");
        return fail(&req, PROVIDER, "sso_denied");
    }
    let (Some(code), Some(state)) = (&query.code, &query.state) else {
        return fail(&req, PROVIDER, "sso_failed");
    };
    if !state_matches(&req, PROVIDER, state) {
        log::warn!("OIDC callback without the matching state cookie");
        return fail(&req, PROVIDER, "sso_failed");
    }
    let provider = match oidc.provider().await {
        Ok(p) => p,
        Err(e) => {
            log::error!("OIDC: {e}");
            return fail(&req, PROVIDER, "sso_unavailable");
        }
    };
    let (identity, redirect) = match provider.complete(state, code).await {
        Ok(done) => done,
        Err(e) => {
            log::warn!("OIDC sign-in failed: {e}");
            return fail(&req, PROVIDER, "sso_failed");
        }
    };
    let config = oidc.config();
    let policy = Policy {
        provider: PROVIDER,
        auto_create: config.auto_create,
        required_group: config.required_group.as_deref(),
    };
    finish(&req, &repo, &settings, &rbac, &policy, &identity, &redirect).await
}

/// The account of `identity`: found by its subject, else created when the
/// provider allows it. None: no account may sign in (unknown, not in the
/// required group, or disabled).
pub async fn account(
    repo: &SeaOrmRepository,
    policy: &Policy<'_>,
    identity: &ProviderIdentity,
) -> Result<Option<User>, ApiError> {
    let provider = policy.provider;
    if let Some(group) = policy.required_group
        && !identity.groups.iter().any(|g| g == group)
    {
        log::info!("{provider}: {} is not in {group}", identity.subject);
        return Ok(None);
    }
    let external = ExternalIdentity {
        provider: provider.into(),
        subject: identity.subject.clone(),
    };
    let user = match repo.find_user_by_external(&external).await? {
        Some(user) => user,
        None if policy.auto_create => {
            let base = username_from(identity);
            let mut username = base.clone();
            let mut n = 2;
            while repo.find_user_by_username(&username).await?.is_some() {
                username = format!("{base}-{n}");
                n += 1;
            }
            log::info!(
                "{provider}: creating the account {username} for {}",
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
        None => {
            // For an administrator to link the account by hand.
            log::info!(
                "{provider}: no account for subject {:?} ({}); link one on the Users page",
                identity.subject,
                identity.username.as_deref().unwrap_or("no user name")
            );
            return Ok(None);
        }
    };
    Ok((!user.is_disabled()).then_some(user))
}

/// The provider's group rules applied to `user`: role (unless pinned) and
/// grants with the provider as origin, then the permissions reloaded. The
/// last active administrator keeps the role.
pub async fn apply_rules(
    repo: &SeaOrmRepository,
    rbac: &Rbac,
    user: &User,
    groups: &[String],
) -> Result<User, ApiError> {
    let provider = user
        .external
        .as_ref()
        .map_or(PROVIDER, |e| e.provider.as_str())
        .to_owned();
    let rules = repo.list_group_rules().await?;
    let mut access = access_from(&rules, &provider, groups);
    if user.is_admin() && access.role != Role::Admin && !user.role_pinned {
        let others = repo
            .list_users()
            .await?
            .iter()
            .filter(|u| u.id != user.id && u.is_admin() && !u.is_disabled())
            .count();
        if others == 0 {
            log::warn!(
                "{provider} rules would remove the last administrator ({}): kept",
                user.username
            );
            access.role = Role::Admin;
        }
    }
    let user = repo
        .apply_provider_access(user.id, &provider, &access)
        .await?;
    reload(rbac, repo).await?;
    Ok(user)
}

/// A user name from the provider's claims: the preferred user name, else
/// the email's local part, else the subject; letters, digits, dots,
/// dashes and underscores only.
fn username_from(identity: &ProviderIdentity) -> String {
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

    fn identity(username: Option<&str>, email: Option<&str>) -> ProviderIdentity {
        ProviderIdentity {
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
