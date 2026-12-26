use actix_web::cookie::{Cookie, SameSite};
use actix_web::{HttpRequest, HttpResponse, web};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use shelf_core::access::{Permissions, Subject};
use shelf_core::repository::{AccessRepository, UserRepository};
use shelf_core::user::User;
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::{AuthSettings, AuthUser, DUMMY_HASH, SESSION_COOKIE, verify_password};
use crate::handlers::error::ApiError;
use crate::throttle::LoginThrottle;

#[derive(Deserialize)]
pub struct LoginRequest {
    username: String,
    password: String,
}

/// What the user may do, for the UI to show only the actions they can take
/// (the server still checks every request).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionsView {
    /// Highest level on the whole instance: `read`, `maintain`, `admin`.
    instance: Option<&'static str>,
    shelves: BTreeMap<Uuid, &'static str>,
    sources: BTreeMap<Uuid, &'static str>,
}

impl From<Permissions> for PermissionsView {
    fn from(p: Permissions) -> Self {
        Self {
            instance: p.instance.map(|l| l.as_str()),
            shelves: p
                .shelves
                .into_iter()
                .map(|(id, l)| (id, l.as_str()))
                .collect(),
            sources: p
                .sources
                .into_iter()
                .map(|(id, l)| (id, l.as_str()))
                .collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserView {
    id: Uuid,
    username: String,
    display_name: String,
    role: &'static str,
    permissions: PermissionsView,
    /// Identity provider of an external account; null for local ones.
    provider: Option<String>,
    /// Read tokens this user creates must expire within this many days;
    /// null: no limit.
    token_max_days: Option<u32>,
}

async fn user_view(
    repo: &SeaOrmRepository,
    settings: &AuthSettings,
    user: &User,
) -> Result<UserView, ApiError> {
    let grants = repo.list_grants().await?;
    Ok(UserView {
        id: user.id,
        username: user.username.clone(),
        display_name: user.display_name.clone(),
        role: user.role.as_str(),
        permissions: Permissions::of(Subject::User(user.id), user.is_admin(), &grants).into(),
        provider: user.external.as_ref().map(|e| e.provider.clone()),
        token_max_days: user
            .external
            .is_some()
            .then_some(settings.external_token_max_days),
    })
}

/// The session itself is in the httpOnly cookie: scripts never see it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    expires_at: DateTime<Utc>,
    user: UserView,
}

/// Cookies are `Secure` when the public URL is `https://`, or the request
/// came over HTTPS: the proxies in front may well speak plain HTTP.
pub(crate) fn secure_cookies(req: &HttpRequest) -> bool {
    req.app_data::<web::Data<AuthSettings>>()
        .is_some_and(|s| s.public_https)
        || req.connection_info().scheme() == "https"
}

/// The session cookie: httpOnly, same-site only, scoped to the API, and
/// `Secure` (`secure_cookies`).
pub(crate) fn session_cookie(
    req: &HttpRequest,
    value: String,
    max_age: chrono::Duration,
) -> Cookie<'static> {
    Cookie::build(SESSION_COOKIE, value)
        .path("/api")
        .http_only(true)
        .same_site(SameSite::Strict)
        .secure(secure_cookies(req))
        .max_age(actix_web::cookie::time::Duration::seconds(
            max_age.num_seconds(),
        ))
        .finish()
}

const BAD_CREDENTIALS: &str = "invalid username or password";
/// Longer names match no account, and are not worth keeping in the
/// throttle's memory.
const MAX_USERNAME_BYTES: usize = 256;

/// The client address: the peer, or with `FORGESHELF_TRUSTED_PROXY` the
/// right-most `X-Forwarded-For` entry, the one the proxy in front added.
/// Entries further left, and `Forwarded`/`X-Real-IP`, come from the client
/// unchecked: they are ignored. An IPv6 client stands for its /64 network,
/// which it usually has all to itself.
pub(crate) fn client_address(req: &HttpRequest, trust_proxy: bool) -> String {
    let ip = trust_proxy
        .then(|| last_forwarded_for(req.headers()))
        .flatten()
        .or_else(|| req.peer_addr().map(|a| a.ip()));
    match ip.map(|ip| ip.to_canonical()) {
        Some(std::net::IpAddr::V6(v6)) => {
            let network = std::net::Ipv6Addr::from(u128::from(v6) & !(u128::from(u64::MAX)));
            format!("{network}/64")
        }
        Some(ip) => ip.to_string(),
        None => "unknown".to_owned(),
    }
}

fn last_forwarded_for(headers: &actix_web::http::header::HeaderMap) -> Option<std::net::IpAddr> {
    let last = headers
        .get_all("x-forwarded-for")
        .last()?
        .to_str()
        .ok()?
        .rsplit(',')
        .next()?
        .trim();
    last.parse()
        .ok()
        .or_else(|| last.parse::<std::net::SocketAddr>().ok().map(|a| a.ip()))
}

/// `POST /api/v1/auth/login`: throttled per client address, and per account
/// and address (`429` with `Retry-After` past the limit, see `throttle`).
pub async fn login(
    req: HttpRequest,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
    throttle: web::Data<LoginThrottle>,
    rbac: web::Data<crate::rbac::Rbac>,
    ldap: Option<web::Data<crate::ldap::LdapAuth>>,
    body: web::Json<LoginRequest>,
) -> Result<HttpResponse, ApiError> {
    let LoginRequest { username, password } = body.into_inner();
    if username.len() > MAX_USERNAME_BYTES {
        return Err(ApiError::unauthorized(BAD_CREDENTIALS));
    }
    let address = client_address(&req, settings.trust_proxy);
    // Counts as a failure until it succeeds: concurrent attempts cannot all
    // slip under the limit while their passwords are being checked.
    if let Err(wait) = throttle.check(&username, &address) {
        return Err(ApiError::TooManyRequests(
            "too many failed sign-in attempts, retry later".into(),
            wait.as_secs(),
        ));
    }
    let signed_in = match authenticate(
        &repo,
        &settings,
        ldap.as_ref().map(|l| (l.get_ref(), rbac.get_ref())),
        &throttle,
        &address,
        &username,
        password,
    )
    .await
    {
        Ok(signed_in) => signed_in,
        Err(e) => {
            if counts_as_failure(&e) {
                throttle.release_name(&username, &address);
            } else {
                throttle.release(&username, &address);
            }
            return Err(e);
        }
    };
    let Some(user) = signed_in else {
        return Err(ApiError::unauthorized(BAD_CREDENTIALS));
    };
    throttle.record_success(&username, &address);
    let (token, expires_at) = settings.issue_for(&user)?;
    Ok(HttpResponse::Ok()
        .cookie(session_cookie(&req, token, settings.ttl_for(&user)))
        .json(LoginResponse {
            expires_at,
            user: user_view(&repo, &settings, &user).await?,
        }))
}

/// A directory entry refusing the attempt (`429`) still costs the address
/// a failure, though not the typed name: otherwise a locked entry would
/// answer, for free and without end, every search sent to the directory;
/// and the name would stay locked after an unlock, which only clears the
/// names the entry accepted.
fn counts_as_failure(e: &ApiError) -> bool {
    matches!(e, ApiError::TooManyRequests(..))
}

/// The account `username` and `password` open, `None` for wrong
/// credentials.
async fn authenticate(
    repo: &SeaOrmRepository,
    settings: &AuthSettings,
    ldap: Option<(&crate::ldap::LdapAuth, &crate::rbac::Rbac)>,
    throttle: &LoginThrottle,
    address: &str,
    username: &str,
    password: String,
) -> Result<Option<User>, ApiError> {
    let user = repo.find_user_by_username(username.trim()).await?;

    // Unknown here, or an account of the directory: the directory decides.
    // Local accounts keep precedence over a namesake in the directory.
    if let Some((ldap, rbac)) = ldap
        && user.as_ref().is_none_or(|u| {
            u.external
                .as_ref()
                .is_some_and(|e| e.provider == crate::ldap::PROVIDER)
        })
    {
        let signed_in = crate::handlers::ldap::sign_in(
            ldap,
            repo,
            rbac,
            throttle,
            address,
            username.trim(),
            &password,
        )
        .await?;
        return Ok(signed_in.filter(|u| !u.is_disabled()));
    }

    // Hash on blocking threads: argon2 takes tens of milliseconds by design.
    // Unknown user, or external account without password: the dummy hash,
    // so the answer takes as long either way.
    let hash = user
        .as_ref()
        .filter(|u| u.has_password())
        .map_or_else(|| DUMMY_HASH.clone(), |u| u.password_hash.clone());
    let valid = web::block(move || verify_password(&password, &hash))
        .await
        .map_err(|e| ApiError::Internal(format!("password check: {e}")))?;

    // FORGESHELF_LOCAL_LOGIN=admins: the same answer as a wrong password.
    Ok(user.filter(|user| {
        valid
            && user.has_password()
            && !user.is_disabled()
            && (user.is_admin() || !settings.local_login_admins_only)
    }))
}

/// `POST /api/v1/auth/logout`: 204, the session cookie is cleared, and
/// every session of the account ends.
pub async fn logout(
    req: HttpRequest,
    auth: Option<AuthUser>,
    repo: web::Data<SeaOrmRepository>,
) -> Result<HttpResponse, ApiError> {
    if let Some(auth) = auth.filter(|a| a.token().is_none()) {
        repo.end_sessions(auth.0.id).await?;
    }
    Ok(HttpResponse::NoContent()
        .cookie(session_cookie(
            &req,
            String::new(),
            chrono::Duration::zero(),
        ))
        .finish())
}

/// `GET /api/v1/auth/session`: the current session, as `login` answers;
/// the sign-in page picks up a session opened through a provider with it.
pub async fn session(
    req: HttpRequest,
    auth: AuthUser,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
) -> Result<web::Json<LoginResponse>, ApiError> {
    let expires_at = crate::auth::session_token(&req)
        .and_then(|t| settings.expiry(&t))
        .ok_or_else(|| ApiError::unauthorized("authentication required"))?;
    Ok(web::Json(LoginResponse {
        expires_at,
        user: user_view(&repo, &settings, &auth.0).await?,
    }))
}

/// `GET /api/v1/auth/me`: the user and their permissions.
pub async fn me(
    auth: AuthUser,
    repo: web::Data<SeaOrmRepository>,
    settings: web::Data<AuthSettings>,
) -> Result<web::Json<UserView>, ApiError> {
    Ok(web::Json(user_view(&repo, &settings, &auth.0).await?))
}

#[cfg(test)]
mod tests {
    use super::{client_address, counts_as_failure};
    use crate::handlers::error::ApiError;
    use actix_web::test::TestRequest;

    fn address(headers: &[(&str, &str)], trust_proxy: bool) -> String {
        let mut req = TestRequest::default().peer_addr("172.18.0.3:40000".parse().unwrap());
        for header in headers {
            req = req.append_header(*header);
        }
        client_address(&req.to_http_request(), trust_proxy)
    }

    #[test]
    fn the_proxy_s_own_entry_is_the_right_most_one() {
        let spoofed = [
            ("X-Forwarded-For", "203.0.113.7, 198.51.100.20"),
            ("Forwarded", "for=192.0.2.1"),
            ("X-Real-IP", "192.0.2.2"),
        ];
        assert_eq!(address(&spoofed, true), "198.51.100.20");
        assert_eq!(address(&spoofed, false), "172.18.0.3");
    }

    #[test]
    fn ipv6_clients_stand_for_their_64_network() {
        let from = |xff| address(&[("X-Forwarded-For", xff)], true);
        assert_eq!(from("2001:db8:1:2:aaaa::1"), "2001:db8:1:2::/64");
        assert_eq!(from("2001:db8:1:2:bbbb::9"), "2001:db8:1:2::/64");
        assert_eq!(from("2001:db8:1:3::1"), "2001:db8:1:3::/64");
        assert_eq!(from("::ffff:198.51.100.20"), "198.51.100.20");
    }

    #[test]
    fn only_a_refusal_keeps_the_attempt_counted() {
        assert!(counts_as_failure(&ApiError::TooManyRequests("x".into(), 1)));
        assert!(!counts_as_failure(&ApiError::Unavailable("x".into())));
        assert!(!counts_as_failure(&ApiError::Internal("x".into())));
    }

    #[test]
    fn forwarded_and_x_real_ip_are_ignored() {
        let headers = [("Forwarded", "for=192.0.2.1"), ("X-Real-IP", "192.0.2.2")];
        assert_eq!(address(&headers, true), "172.18.0.3");
    }

    #[test]
    fn the_last_header_line_counts_and_garbage_falls_back_to_the_peer() {
        let lines = [
            ("X-Forwarded-For", "198.51.100.20"),
            ("X-Forwarded-For", "203.0.113.7,[2001:db8::1]:443"),
        ];
        assert_eq!(address(&lines, true), "2001:db8::/64");
        assert_eq!(
            address(&[("X-Forwarded-For", "203.0.113.7, unknown")], true),
            "172.18.0.3"
        );
    }
}
