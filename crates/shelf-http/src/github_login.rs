//! Sign-in with GitHub through an OAuth app: GitHub is no OpenID Connect
//! provider for users, so the access token reads `/user`, `/user/orgs` and
//! `/user/teams`, then is dropped, never stored.
//!
//! Groups are the user's organizations (`acme`) and teams (`acme/ops`).
//! The subject is the numeric account id: logins can be renamed and taken
//! over, ids cannot.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use rand::RngCore;
use serde::Deserialize;

use crate::oidc::{ProviderIdentity, safe_redirect};

pub const PROVIDER: &str = "github";
const PENDING_TTL: Duration = Duration::from_secs(600);
/// Sign-ins in progress kept at most.
pub(crate) const MAX_PENDING: usize = 10_000;
const TIMEOUT: Duration = Duration::from_secs(15);
/// Profile, organizations and teams; nothing about repositories.
const SCOPES: &str = "read:user read:org";

/// `FORGESHELF_GITHUB_LOGIN_*` settings.
#[derive(Clone, PartialEq, Eq)]
pub struct GithubLoginConfig {
    pub client_id: String,
    pub client_secret: String,
    /// Create an account at first sign-in.
    pub auto_create: bool,
    /// Only members of this organization (`acme`) or team (`acme/ops`).
    pub required_group: Option<String>,
    /// `https://github.com`, or a GitHub Enterprise Server.
    pub web_url: String,
    /// `https://api.github.com`, or `https://ghe.example/api/v3`.
    pub api_url: String,
}

/// Never prints the client secret.
impl std::fmt::Debug for GithubLoginConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubLoginConfig")
            .field("client_id", &self.client_id)
            .field("client_secret", &"***")
            .field("auto_create", &self.auto_create)
            .field("required_group", &self.required_group)
            .field("web_url", &self.web_url)
            .field("api_url", &self.api_url)
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GithubLoginError {
    #[error("unknown or expired sign-in")]
    UnknownState,
    #[error("GitHub: {0}")]
    Github(String),
}

struct Pending {
    redirect: String,
    started: Instant,
}

pub struct GithubLogin {
    config: GithubLoginConfig,
    redirect_url: String,
    http: reqwest::Client,
    pending: Mutex<HashMap<String, Pending>>,
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct GithubUser {
    id: u64,
    login: String,
    name: Option<String>,
    email: Option<String>,
}

#[derive(Deserialize)]
struct Org {
    login: String,
}

#[derive(Deserialize)]
struct Team {
    slug: String,
    organization: Org,
}

impl GithubLogin {
    /// `public_url` is Forgeshelf's own address: the OAuth app's callback
    /// is `{public_url}/api/v1/auth/github/callback`.
    pub fn new(config: GithubLoginConfig, public_url: &str) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .user_agent(concat!("forgeshelf/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            redirect_url: format!(
                "{}/api/v1/auth/github/callback",
                public_url.trim_end_matches('/')
            ),
            config,
            http,
            pending: Mutex::default(),
        })
    }

    pub fn config(&self) -> &GithubLoginConfig {
        &self.config
    }

    /// GitHub's authorization address, and the `state` to bind to the
    /// browser (in a cookie).
    pub fn start(&self, redirect: &str) -> (String, String) {
        let mut bytes = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut bytes);
        let state = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        let mut url = reqwest::Url::parse(&format!(
            "{}/login/oauth/authorize",
            self.config.web_url.trim_end_matches('/')
        ))
        .expect("checked with the configuration");
        url.query_pairs_mut()
            .append_pair("client_id", &self.config.client_id)
            .append_pair("redirect_uri", &self.redirect_url)
            .append_pair("scope", SCOPES)
            .append_pair("state", &state)
            .append_pair("allow_signup", "false");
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
            state.clone(),
            Pending {
                redirect: safe_redirect(redirect),
                started: Instant::now(),
            },
        );
        (url.to_string(), state)
    }

    /// Completes a sign-in: code for token, then who the user is and their
    /// organizations and teams. Returns them and where to go back.
    pub async fn complete(
        &self,
        state: &str,
        code: &str,
    ) -> Result<(ProviderIdentity, String), GithubLoginError> {
        let pending = {
            let mut map = self.pending.lock().expect("pending lock");
            map.remove(state)
                .filter(|p| p.started.elapsed() < PENDING_TTL)
                .ok_or(GithubLoginError::UnknownState)?
        };
        let answer: TokenAnswer = self
            .http
            .post(format!(
                "{}/login/oauth/access_token",
                self.config.web_url.trim_end_matches('/')
            ))
            .header("Accept", "application/json")
            .json(&serde_json::json!({
                "client_id": self.config.client_id,
                "client_secret": self.config.client_secret,
                "code": code,
                "redirect_uri": self.redirect_url,
            }))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(github_error)?
            .json()
            .await
            .map_err(github_error)?;
        let token = match answer {
            TokenAnswer {
                access_token: Some(token),
                ..
            } => token,
            TokenAnswer { error, .. } => {
                return Err(GithubLoginError::Github(format!(
                    "no access token: {}",
                    error.unwrap_or_default()
                )));
            }
        };
        let user: GithubUser = self.get(&token, "/user").await?;
        let orgs: Vec<Org> = self.get(&token, "/user/orgs?per_page=100").await?;
        let teams: Vec<Team> = self.get(&token, "/user/teams?per_page=100").await?;
        let mut groups: Vec<String> = orgs.into_iter().map(|o| o.login).collect();
        groups.extend(
            teams
                .into_iter()
                .map(|t| format!("{}/{}", t.organization.login, t.slug)),
        );
        Ok((
            ProviderIdentity {
                subject: user.id.to_string(),
                username: Some(user.login),
                name: user.name,
                email: user.email,
                groups,
            },
            pending.redirect,
        ))
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        token: &str,
        path: &str,
    ) -> Result<T, GithubLoginError> {
        self.http
            .get(format!(
                "{}{path}",
                self.config.api_url.trim_end_matches('/')
            ))
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(github_error)?
            .json()
            .await
            .map_err(github_error)
    }
}

/// Never the URL: it would carry nothing secret, but stays short.
fn github_error(e: reqwest::Error) -> GithubLoginError {
    GithubLoginError::Github(e.without_url().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_sign_ins_are_capped() {
        let login = GithubLogin::new(
            GithubLoginConfig {
                client_id: "id".into(),
                client_secret: "secret".into(),
                auto_create: false,
                required_group: None,
                web_url: "https://github.com".into(),
                api_url: "https://api.github.com".into(),
            },
            "https://pkg.example",
        )
        .unwrap();
        let (_, first) = login.start("/");
        for _ in 0..MAX_PENDING {
            login.start("/");
        }
        let pending = login.pending.lock().unwrap();
        assert_eq!(pending.len(), MAX_PENDING);
        assert!(!pending.contains_key(&first), "the oldest went");
    }
}
