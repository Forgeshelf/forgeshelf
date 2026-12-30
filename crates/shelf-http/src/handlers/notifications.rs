//! Notification channels: list, create, edit, delete, send a test.
//! Secrets (webhook secret, ntfy token) are written, never read back.

use actix_web::{HttpResponse, web};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::model::GrantLevel;
use shelf_core::notify::{ChannelInput, NotificationChannel, NotifyTarget};
use shelf_core::repository::{NotificationRepository, SourceRepository};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::notify::{Announcement, DestinationError, Notifier};
use crate::rbac::Rbac;

const MAX_RECIPIENTS: usize = 20;

#[derive(Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum TargetView {
    Webhook {
        url: String,
        has_secret: bool,
    },
    /// No topic: on a public server, whoever knows it reads the topic.
    Ntfy {
        server: String,
        has_token: bool,
        /// The stored server is more than `server` (credentials, path):
        /// saving the channel changes it, so the topic must be sent again.
        server_needs_topic: bool,
    },
    Email {
        to: Vec<String>,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelView {
    id: Uuid,
    name: String,
    target: TargetView,
    enabled: bool,
    include_prereleases: bool,
    source_ids: Vec<Uuid>,
    created_at: DateTime<Utc>,
    last_sent_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    /// The stored settings do not decrypt with the configured keys: why.
    unreadable: Option<String>,
}

impl From<NotificationChannel> for ChannelView {
    fn from(c: NotificationChannel) -> Self {
        let mut unreadable = None;
        let target = match c.input.target {
            NotifyTarget::Unreadable { kind, reason } => {
                unreadable = Some(crate::notify::unreadable(&reason));
                match kind.as_str() {
                    "webhook" => TargetView::Webhook {
                        url: "…".to_owned(),
                        has_secret: false,
                    },
                    "ntfy" => TargetView::Ntfy {
                        server: "…".to_owned(),
                        has_token: false,
                        server_needs_topic: true,
                    },
                    _ => TargetView::Email { to: vec![] },
                }
            }
            NotifyTarget::Webhook { url, secret } => TargetView::Webhook {
                url: masked(&url),
                has_secret: secret.is_some(),
            },
            NotifyTarget::Ntfy { server, token, .. } => TargetView::Ntfy {
                server_needs_topic: !same_server(&server, &origin(&server)),
                server: origin(&server),
                has_token: token.is_some(),
            },
            NotifyTarget::Email { to } => TargetView::Email { to },
        };
        Self {
            id: c.id,
            name: c.input.name,
            target,
            enabled: c.input.enabled,
            include_prereleases: c.input.include_prereleases,
            source_ids: c.input.source_ids,
            created_at: c.created_at,
            last_sent_at: c.last_sent_at,
            last_error: c.last_error,
            unreadable,
        }
    }
}

/// `scheme://host[:port]`: ntfy servers saved by earlier versions may
/// carry credentials.
fn origin(url: &str) -> String {
    reqwest::Url::parse(url).map_or_else(|_| "…".to_owned(), |u| u.origin().ascii_serialization())
}

/// A webhook URL without its path and query: chat webhooks (Slack,
/// Discord, Teams) carry their credential there.
fn masked(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(u) if u.path() == "/" && u.query().is_none() => {
            format!("{}/", u.origin().ascii_serialization())
        }
        Ok(u) => format!("{}/…", u.origin().ascii_serialization()),
        Err(_) => "…".to_owned(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelsView {
    /// Whether email channels can deliver (SMTP configured).
    email_configured: bool,
    channels: Vec<ChannelView>,
}

/// A secret field: absent keeps the stored value while the destination
/// stays the same, `""` removes it. A webhook URL or an ntfy topic, never
/// read back, is kept when absent from an update.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum TargetInput {
    Webhook {
        url: Option<String>,
        secret: Option<String>,
    },
    Ntfy {
        server: String,
        topic: Option<String>,
        token: Option<String>,
    },
    Email {
        to: Vec<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChannelRequest {
    name: String,
    target: TargetInput,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    include_prereleases: bool,
    #[serde(default)]
    source_ids: Vec<Uuid>,
}

fn yes() -> bool {
    true
}

async fn require_maintain(auth: &AuthUser, rbac: &Rbac) -> Result<(), ApiError> {
    auth.require(rbac, &[Object::Instance], GrantLevel::Maintain)
        .await
}

async fn http_url(notifier: &Notifier, url: &str, field: &str) -> Result<String, ApiError> {
    let url = url.trim();
    // Stored as parsed, so that what is checked, listed and delivered match.
    let Some(parsed) = reqwest::Url::parse(url).ok().filter(|u| {
        matches!(u.scheme(), "http" | "https") && u.host_str().is_some() && u.as_str().len() <= 2048
    }) else {
        return Err(ApiError::bad_request(format!(
            "{field} must be an http(s) address"
        )));
    };
    let url = parsed.as_str();
    match notifier.check_destination(url).await {
        Ok(()) => {}
        Err(DestinationError::Busy) => {
            return Err(ApiError::Busy(
                "too many addresses being checked: try again in a moment".into(),
                5,
            ));
        }
        Err(DestinationError::Internal(_)) => {
            return Err(ApiError::bad_request(format!(
                "{field} must not be an internal address (see FORGESHELF_NOTIFY_ALLOWED_HOSTS)"
            )));
        }
    }
    Ok(url.to_owned())
}

fn normalized(url: &str) -> String {
    reqwest::Url::parse(url).map_or_else(|_| url.to_owned(), String::from)
}

/// Whether the stored ntfy server `old` is `new`, written another way.
fn same_server(old: &str, new: &str) -> bool {
    normalized(old).trim_end_matches('/') == new
}

/// The ntfy server is listed: nothing secret may hide in it.
fn bare_origin(url: &str) -> bool {
    reqwest::Url::parse(url.trim()).is_ok_and(|u| {
        u.username().is_empty()
            && u.password().is_none()
            && u.path() == "/"
            && u.query().is_none()
            && u.fragment().is_none()
    })
}

/// `new` replaces, `""` removes, absent keeps `old`.
fn merge_secret(new: Option<String>, old: Option<String>) -> Option<String> {
    match new {
        None => old,
        Some(s) if s.trim().is_empty() => None,
        Some(s) => Some(s.trim().to_owned()),
    }
}

async fn validate(
    repo: &SeaOrmRepository,
    notifier: &Notifier,
    body: ChannelRequest,
    existing: Option<&NotifyTarget>,
) -> Result<ChannelInput, ApiError> {
    let name = body.name.trim().to_owned();
    if !(1..=100).contains(&name.chars().count()) {
        return Err(ApiError::bad_request("name must be 1 to 100 characters"));
    }
    let target = match body.target {
        TargetInput::Webhook { url, secret } => {
            let url = match (url, existing) {
                (Some(url), _) => url,
                (None, Some(NotifyTarget::Webhook { url, .. })) => url.clone(),
                (None, _) => return Err(ApiError::bad_request("url is required")),
            };
            let url = http_url(notifier, &url, "url").await?;
            let old = match existing {
                Some(NotifyTarget::Webhook {
                    url: old_url,
                    secret,
                }) if normalized(old_url) == url => secret.clone(),
                _ => None,
            };
            NotifyTarget::Webhook {
                url,
                secret: merge_secret(secret, old),
            }
        }
        TargetInput::Ntfy {
            server,
            topic,
            token,
        } => {
            // Trailing slashes are dropped, as the Notifications page does.
            let server = server.trim().trim_end_matches('/');
            if !bare_origin(server) {
                return Err(ApiError::bad_request(
                    "server must be a scheme, host and port only, without credentials, path or query",
                ));
            }
            let server = http_url(notifier, server, "server")
                .await?
                .trim_end_matches('/')
                .to_owned();
            // A kept topic never leaves for another server.
            let topic = match (topic, existing) {
                (Some(topic), _) => topic.trim().to_owned(),
                (
                    None,
                    Some(NotifyTarget::Ntfy {
                        server: old_server,
                        topic,
                        ..
                    }),
                ) if same_server(old_server, &server) => topic.clone(),
                (None, Some(NotifyTarget::Ntfy { .. })) => {
                    return Err(ApiError::bad_request(
                        "topic is required when the server changes",
                    ));
                }
                (None, _) => return Err(ApiError::bad_request("topic is required")),
            };
            let valid = (1..=64).contains(&topic.len())
                && topic
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
            if !valid {
                return Err(ApiError::bad_request(
                    "topic must be 1 to 64 letters, digits, dashes or underscores",
                ));
            }
            let old = match existing {
                Some(NotifyTarget::Ntfy {
                    server: old_server,
                    topic: old_topic,
                    token,
                }) if same_server(old_server, &server) && *old_topic == topic => token.clone(),
                _ => None,
            };
            NotifyTarget::Ntfy {
                server,
                topic,
                token: merge_secret(token, old),
            }
        }
        TargetInput::Email { to } => {
            let to: Vec<String> = to
                .iter()
                .map(|a| a.trim().to_owned())
                .filter(|a| !a.is_empty())
                .collect();
            if to.is_empty() || to.len() > MAX_RECIPIENTS {
                return Err(ApiError::bad_request(format!(
                    "give 1 to {MAX_RECIPIENTS} email addresses"
                )));
            }
            if let Some(bad) = to.iter().find(|a| a.parse::<lettre::Address>().is_err()) {
                return Err(ApiError::bad_request(format!(
                    "invalid email address {bad:?}"
                )));
            }
            NotifyTarget::Email { to }
        }
    };
    for id in &body.source_ids {
        if repo.find_source(*id).await?.is_none() {
            return Err(ApiError::bad_request(format!("unknown source {id}")));
        }
    }
    Ok(ChannelInput {
        name,
        target,
        enabled: body.enabled,
        include_prereleases: body.include_prereleases,
        source_ids: body.source_ids,
    })
}

/// `GET /api/v1/notifications`
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    notifier: web::Data<Notifier>,
) -> Result<web::Json<ChannelsView>, ApiError> {
    require_maintain(&auth, &rbac).await?;
    Ok(web::Json(ChannelsView {
        email_configured: notifier.email_configured(),
        channels: repo
            .list_channels()
            .await?
            .into_iter()
            .map(ChannelView::from)
            .collect(),
    }))
}

/// `POST /api/v1/notifications`: 201.
pub async fn create(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    notifier: web::Data<Notifier>,
    body: web::Json<ChannelRequest>,
) -> Result<HttpResponse, ApiError> {
    require_maintain(&auth, &rbac).await?;
    let input = validate(&repo, &notifier, body.into_inner(), None).await?;
    let channel = repo.create_channel(input).await?;
    log::info!(
        "notification channel {} created by {}",
        channel.id,
        auth.actor()
    );
    Ok(HttpResponse::Created().json(ChannelView::from(channel)))
}

/// `PUT /api/v1/notifications/{id}`
pub async fn update(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    notifier: web::Data<Notifier>,
    id: web::Path<Uuid>,
    body: web::Json<ChannelRequest>,
) -> Result<web::Json<ChannelView>, ApiError> {
    require_maintain(&auth, &rbac).await?;
    let id = id.into_inner();
    let existing = repo
        .find_channel(id)
        .await?
        .ok_or_else(|| ApiError::not_found("channel not found"))?;
    let input = validate(
        &repo,
        &notifier,
        body.into_inner(),
        Some(&existing.input.target),
    )
    .await?;
    let channel = repo.update_channel(id, input).await?;
    log::info!("notification channel {id} updated by {}", auth.actor());
    Ok(web::Json(channel.into()))
}

/// `DELETE /api/v1/notifications/{id}`: 204.
pub async fn delete(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    require_maintain(&auth, &rbac).await?;
    let id = id.into_inner();
    repo.delete_channel(id).await?;
    log::info!("notification channel {id} deleted by {}", auth.actor());
    Ok(HttpResponse::NoContent().finish())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestView {
    ok: bool,
    error: Option<String>,
}

/// `POST /api/v1/notifications/{id}/test`: sends an example release now,
/// enabled or not; the outcome is recorded like any delivery.
pub async fn test(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    notifier: web::Data<Notifier>,
    id: web::Path<Uuid>,
) -> Result<web::Json<TestView>, ApiError> {
    require_maintain(&auth, &rbac).await?;
    let channel = repo
        .find_channel(id.into_inner())
        .await?
        .ok_or_else(|| ApiError::not_found("channel not found"))?;
    let Ok(outcome) = notifier
        .try_deliver(&channel, &Announcement::sample())
        .await
    else {
        return Err(ApiError::Busy(
            "too many addresses being checked: try again in a moment".into(),
            5,
        ));
    };
    repo.record_delivery(channel.id, Utc::now(), outcome.clone().err())
        .await?;
    Ok(web::Json(TestView {
        ok: outcome.is_ok(),
        error: outcome.err(),
    }))
}
