//! Sign-in with an OpenID Connect provider: authorization code flow with
//! PKCE and nonce, ID token checks by `openidconnect`, then the usual
//! Forgeshelf session.
//!
//! Pending sign-ins (PKCE verifier, nonce, where to go back) stay in
//! memory for ten minutes, keyed by the `state`, which a cookie also binds
//! to the browser that started the sign-in.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use openidconnect::core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata};
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, IssuerUrl, Nonce, OAuth2TokenResponse,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, TokenResponse,
};

/// How long a started sign-in may take.
const PENDING_TTL: Duration = Duration::from_secs(600);
/// Sign-ins in progress kept at most.
pub(crate) const MAX_PENDING: usize = 10_000;
const TIMEOUT: Duration = Duration::from_secs(15);

/// `FORGESHELF_OIDC_*` settings.
#[derive(Clone, PartialEq, Eq)]
pub struct OidcConfig {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    /// Label of the sign-in button.
    pub name: String,
    /// Claim holding the user's groups.
    pub groups_claim: String,
    /// Create an account at first sign-in.
    pub auto_create: bool,
    /// Only members of this group may sign in.
    pub required_group: Option<String>,
    /// Scopes besides `openid` (`profile email` by default).
    pub scopes: Vec<String>,
}

/// Never prints the client secret.
impl std::fmt::Debug for OidcConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OidcConfig")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("client_secret", &"***")
            .field("name", &self.name)
            .field("groups_claim", &self.groups_claim)
            .field("auto_create", &self.auto_create)
            .field("required_group", &self.required_group)
            .field("scopes", &self.scopes)
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OidcError {
    #[error("provider discovery failed: {0}")]
    Discovery(String),
    #[error("unknown or expired sign-in")]
    UnknownState,
    #[error("token exchange failed: {0}")]
    Exchange(String),
    #[error("invalid ID token: {0}")]
    IdToken(String),
    #[error("configuration: {0}")]
    Config(String),
}

/// Who signed in, as the provider says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIdentity {
    /// The stable subject (`sub`).
    pub subject: String,
    pub username: Option<String>,
    pub name: Option<String>,
    pub email: Option<String>,
    pub groups: Vec<String>,
}

struct Pending {
    verifier: String,
    nonce: String,
    /// Path to go back to after sign-in.
    redirect: String,
    started: Instant,
}

/// An error of our HTTP client, as `openidconnect` wants one.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct HttpError(String);

pub struct Oidc {
    config: OidcConfig,
    redirect_url: String,
    metadata: CoreProviderMetadata,
    http: reqwest::Client,
    pending: Mutex<HashMap<String, Pending>>,
}

impl Oidc {
    /// Discovers the provider (`/.well-known/openid-configuration`).
    /// `public_url` is Forgeshelf's own address: the redirect URI is
    /// `{public_url}/api/v1/auth/oidc/callback`, registered at the provider.
    pub async fn discover(config: OidcConfig, public_url: &str) -> Result<Self, OidcError> {
        // No redirects: the token endpoint must not send us elsewhere.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .user_agent(concat!("forgeshelf/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| OidcError::Config(e.to_string()))?;
        let issuer = IssuerUrl::new(config.issuer.clone())
            .map_err(|e| OidcError::Config(format!("issuer: {e}")))?;
        let metadata = CoreProviderMetadata::discover_async(issuer, &client_fn(&http))
            .await
            .map_err(|e| OidcError::Discovery(error_chain(&e)))?;
        Ok(Self {
            redirect_url: format!(
                "{}/api/v1/auth/oidc/callback",
                public_url.trim_end_matches('/')
            ),
            config,
            metadata,
            http,
            pending: Mutex::default(),
        })
    }

    pub fn config(&self) -> &OidcConfig {
        &self.config
    }

    /// The provider's sign-in address to send the browser to, and the
    /// `state` to bind to it (in a cookie).
    pub fn start(&self, redirect: &str) -> Result<(String, String), OidcError> {
        let client = CoreClient::from_provider_metadata(
            self.metadata.clone(),
            ClientId::new(self.config.client_id.clone()),
            Some(ClientSecret::new(self.config.client_secret.clone())),
        )
        .set_redirect_uri(
            RedirectUrl::new(self.redirect_url.clone())
                .map_err(|e| OidcError::Config(e.to_string()))?,
        );
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut request = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .set_pkce_challenge(challenge);
        for scope in &self.config.scopes {
            request = request.add_scope(Scope::new(scope.clone()));
        }
        let (url, state, nonce) = request.url();
        let mut pending = self.pending.lock().expect("pending lock");
        pending.retain(|_, p| p.started.elapsed() < PENDING_TTL);
        // Anyone may start a sign-in: past the cap, the oldest goes.
        if pending.len() >= MAX_PENDING
            && let Some(oldest) = pending
                .iter()
                .min_by_key(|(_, p)| p.started)
                .map(|(k, _)| k.clone())
        {
            pending.remove(&oldest);
        }
        pending.insert(
            state.secret().clone(),
            Pending {
                verifier: verifier.secret().clone(),
                nonce: nonce.secret().clone(),
                redirect: safe_redirect(redirect),
                started: Instant::now(),
            },
        );
        Ok((url.to_string(), state.secret().clone()))
    }

    /// Completes a sign-in: the code is exchanged, the ID token checked
    /// (signature, issuer, audience, expiry, nonce), the groups read from
    /// it or from the userinfo endpoint. Returns who signed in and where
    /// to go back.
    pub async fn complete(
        &self,
        state: &str,
        code: &str,
    ) -> Result<(ProviderIdentity, String), OidcError> {
        let pending = {
            let mut map = self.pending.lock().expect("pending lock");
            map.remove(state)
                .filter(|p| p.started.elapsed() < PENDING_TTL)
                .ok_or(OidcError::UnknownState)?
        };
        let client = CoreClient::from_provider_metadata(
            self.metadata.clone(),
            ClientId::new(self.config.client_id.clone()),
            Some(ClientSecret::new(self.config.client_secret.clone())),
        )
        .set_redirect_uri(
            RedirectUrl::new(self.redirect_url.clone())
                .map_err(|e| OidcError::Config(e.to_string()))?,
        );
        let http = client_fn(&self.http);
        let response = client
            .exchange_code(AuthorizationCode::new(code.to_owned()))
            .map_err(|e| OidcError::Config(e.to_string()))?
            .set_pkce_verifier(PkceCodeVerifier::new(pending.verifier))
            .request_async(&http)
            .await
            .map_err(|e| OidcError::Exchange(error_chain(&e)))?;
        let id_token = response
            .id_token()
            .ok_or_else(|| OidcError::IdToken("no ID token in the response".into()))?;
        let claims = id_token
            .claims(&client.id_token_verifier(), &Nonce::new(pending.nonce))
            .map_err(|e| OidcError::IdToken(error_chain(&e)))?;

        // Groups are not standard claims: read them from the verified
        // token's payload, else from userinfo.
        let mut groups = groups_from(&payload(&id_token.to_string()), &self.config.groups_claim);
        if groups.is_none()
            && let Some(endpoint) = self.metadata.userinfo_endpoint()
        {
            let info = self
                .http
                .get(endpoint.url().as_str())
                .bearer_auth(response.access_token().secret())
                .send()
                .await
                .and_then(reqwest::Response::error_for_status);
            if let Ok(info) = info
                && let Ok(json) = info.json::<serde_json::Value>().await
                // The same person as the ID token, as OIDC Core 5.3.2 asks.
                && json["sub"].as_str() == Some(claims.subject().as_str())
            {
                groups = groups_from(&json, &self.config.groups_claim);
            }
        }
        let identity = ProviderIdentity {
            subject: claims.subject().to_string(),
            username: claims.preferred_username().map(|u| u.to_string()),
            name: claims
                .name()
                .and_then(|n| n.get(None))
                .map(|n| n.to_string()),
            email: claims.email().map(|e| e.to_string()),
            groups: groups.unwrap_or_default(),
        };
        Ok((identity, pending.redirect))
    }
}

/// Our reqwest, without redirects, as the HTTP client `openidconnect` calls.
fn client_fn(
    http: &reqwest::Client,
) -> impl Fn(
    openidconnect::HttpRequest,
) -> std::pin::Pin<
    Box<dyn Future<Output = Result<openidconnect::HttpResponse, HttpError>> + Send>,
> + '_ {
    move |request: openidconnect::HttpRequest| {
        let http = http.clone();
        Box::pin(async move {
            let (parts, body) = request.into_parts();
            let mut builder = http.request(parts.method, parts.uri.to_string()).body(body);
            for (name, value) in &parts.headers {
                builder = builder.header(name, value);
            }
            let response = builder
                .send()
                .await
                .map_err(|e| HttpError(e.without_url().to_string()))?;
            let mut out = http::Response::builder().status(response.status());
            for (name, value) in response.headers() {
                out = out.header(name, value);
            }
            let bytes = response
                .bytes()
                .await
                .map_err(|e| HttpError(e.without_url().to_string()))?;
            out.body(bytes.to_vec())
                .map_err(|e| HttpError(e.to_string()))
        })
    }
}

/// The JSON payload of a JWT (already verified by the caller).
fn payload(jwt: &str) -> serde_json::Value {
    jwt.split('.')
        .nth(1)
        .and_then(|p| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(p)
                .ok()
        })
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The groups in `claim`: an array of strings, or one string.
fn groups_from(json: &serde_json::Value, claim: &str) -> Option<Vec<String>> {
    match json.get(claim)? {
        serde_json::Value::Array(items) => Some(
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
        ),
        serde_json::Value::String(one) => Some(vec![one.clone()]),
        _ => None,
    }
}

/// A local path only: `/sources`, never `//evil.example` or a full URL.
pub fn safe_redirect(path: &str) -> String {
    if path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains('\\')
        && !path.contains("://")
    {
        path.to_owned()
    } else {
        "/".to_owned()
    }
}

fn error_chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        out.push_str(": ");
        out.push_str(&s.to_string());
        source = s.source();
    }
    out
}

/// The configured provider, discovered on first use (and again after a
/// failure): a provider down at startup blocks neither the server nor
/// local accounts.
pub struct OidcService {
    config: OidcConfig,
    public_url: String,
    provider: tokio::sync::OnceCell<Oidc>,
}

impl OidcService {
    pub fn new(config: OidcConfig, public_url: String) -> Self {
        Self {
            config,
            public_url,
            provider: tokio::sync::OnceCell::new(),
        }
    }

    pub fn config(&self) -> &OidcConfig {
        &self.config
    }

    pub async fn provider(&self) -> Result<&Oidc, OidcError> {
        self.provider
            .get_or_try_init(|| Oidc::discover(self.config.clone(), &self.public_url))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_stay_on_this_site() {
        assert_eq!(safe_redirect("/sources/1"), "/sources/1");
        for bad in [
            "//evil.example",
            "https://evil.example",
            "/\\evil",
            "evil",
            "",
        ] {
            assert_eq!(safe_redirect(bad), "/", "{bad}");
        }
    }

    #[test]
    fn groups_are_an_array_or_a_string() {
        let json = serde_json::json!({"groups": ["a", "b", 3], "role": "admins"});
        assert_eq!(
            groups_from(&json, "groups"),
            Some(vec!["a".into(), "b".into()])
        );
        assert_eq!(groups_from(&json, "role"), Some(vec!["admins".into()]));
        assert_eq!(groups_from(&json, "missing"), None);
    }
}
