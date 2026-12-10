//! Release notifications: every new release is announced to the channels
//! that want it (webhook, ntfy, email). Each announcement is a task of the
//! hub, with one log line per channel.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use lettre::message::Mailbox;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde_json::json;
use sha2::Sha256;
use shelf_core::event::{EventPayload, ReleasePublished};
use shelf_core::notify::{NotificationChannel, NotifyTarget};
use shelf_core::repository::NotificationRepository;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use crate::task_hub::{TaskHandle, TaskHub};

const TIMEOUT: Duration = Duration::from_secs(15);

/// A release to announce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    pub owner: String,
    pub repo: String,
    pub tag: String,
    pub name: Option<String>,
    pub prerelease: bool,
    pub published_at: DateTime<Utc>,
    pub packages: usize,
    /// The release's web page from the forge; else a GitHub address.
    pub page: Option<String>,
}

impl Announcement {
    pub fn from_event(e: &ReleasePublished) -> Self {
        Self {
            owner: e.owner.clone(),
            repo: e.repo.clone(),
            tag: e.tag.clone(),
            name: e.name.clone(),
            prerelease: e.prerelease,
            published_at: e.published_at,
            packages: e.packages,
            page: e.url.clone(),
        }
    }

    /// An example, for `test` deliveries.
    pub fn sample() -> Self {
        Self {
            owner: "forgeshelf".into(),
            repo: "test".into(),
            tag: "v1.0.0".into(),
            name: Some("Test notification".into()),
            prerelease: false,
            published_at: Utc::now(),
            packages: 2,
            page: None,
        }
    }

    /// Where the announcement links: the release page.
    pub fn url(&self) -> String {
        if let Some(page) = &self.page {
            return page.clone();
        }
        format!(
            "https://github.com/{}/{}/releases/tag/{}",
            self.owner, self.repo, self.tag
        )
    }

    fn title(&self) -> String {
        let kind = if self.prerelease {
            "prerelease"
        } else {
            "release"
        };
        format!("{}/{} {} ({kind})", self.owner, self.repo, self.tag)
    }

    fn text(&self) -> String {
        format!(
            "{} {} is out: {} package(s) now in the repositories.\n{}",
            format_args!("{}/{}", self.owner, self.repo),
            self.name.as_deref().unwrap_or(&self.tag),
            self.packages,
            self.url()
        )
    }
}

/// Sends an email. The SMTP implementation is `SmtpSender`.
#[async_trait]
pub trait EmailSender: Send + Sync {
    async fn send(&self, to: &[String], subject: &str, body: &str) -> Result<(), String>;
}

/// Email through an SMTP server: `smtp://user:pass@host:587` (STARTTLS),
/// `smtps://…:465` (TLS), `smtp://host:25` (plain, local relays only).
pub struct SmtpSender {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl SmtpSender {
    pub fn new(url: &str, from: &str) -> Result<Self, String> {
        let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(url)
            .map_err(|e| format!("FORGESHELF_SMTP_URL: {e}"))?
            .timeout(Some(TIMEOUT))
            .build();
        let from = from
            .parse()
            .map_err(|e| format!("FORGESHELF_SMTP_FROM {from:?}: {e}"))?;
        Ok(Self { transport, from })
    }
}

#[async_trait]
impl EmailSender for SmtpSender {
    async fn send(&self, to: &[String], subject: &str, body: &str) -> Result<(), String> {
        let mut message = Message::builder().from(self.from.clone()).subject(subject);
        for address in to {
            let mailbox: Mailbox = address
                .parse()
                .map_err(|e| format!("recipient {address:?}: {e}"))?;
            message = message.to(mailbox);
        }
        let message = message
            .body(body.to_owned())
            .map_err(|e| format!("building the email: {e}"))?;
        self.transport
            .send(message)
            .await
            .map(|_| ())
            .map_err(|e| format!("SMTP: {e}"))
    }
}

pub struct Notifier {
    repo: Arc<dyn NotificationRepository>,
    http: reqwest::Client,
    email: Option<Arc<dyn EmailSender>>,
}

impl Notifier {
    pub fn new(repo: Arc<dyn NotificationRepository>, email: Option<Arc<dyn EmailSender>>) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("forgeshelf/", env!("CARGO_PKG_VERSION")))
            .timeout(TIMEOUT)
            .build()
            .expect("HTTP client");
        Self { repo, http, email }
    }

    /// Whether email channels can deliver.
    pub fn email_configured(&self) -> bool {
        self.email.is_some()
    }

    /// Sends `a` to `channel`.
    pub async fn deliver(
        &self,
        channel: &NotificationChannel,
        a: &Announcement,
    ) -> Result<(), String> {
        match &channel.input.target {
            NotifyTarget::Webhook { url, secret } => {
                let body = serde_json::to_vec(&json!({
                    "event": "release.published",
                    "source": { "owner": a.owner, "repo": a.repo },
                    "release": {
                        "tag": a.tag,
                        "name": a.name,
                        "prerelease": a.prerelease,
                        "publishedAt": a.published_at,
                        "packages": a.packages,
                        "url": a.url(),
                    },
                }))
                .expect("JSON in memory");
                let mut req = self
                    .http
                    .post(url)
                    .header("Content-Type", "application/json")
                    .header("X-Forgeshelf-Event", "release.published");
                if let Some(secret) = secret {
                    req = req.header("X-Forgeshelf-Signature", signature(secret, &body));
                }
                check(req.body(body).send().await).await
            }
            NotifyTarget::Ntfy {
                server,
                topic,
                token,
            } => {
                let mut req = self
                    .http
                    .post(format!("{}/{topic}", server.trim_end_matches('/')))
                    .header("Title", a.title())
                    .header("Click", a.url())
                    .header("Tags", "package");
                if let Some(token) = token {
                    req = req.bearer_auth(token);
                }
                check(req.body(a.text()).send().await).await
            }
            NotifyTarget::Email { to } => {
                let sender = self
                    .email
                    .as_ref()
                    .ok_or("email is not configured (FORGESHELF_SMTP_URL, FORGESHELF_SMTP_FROM)")?;
                sender.send(to, &a.title(), &a.text()).await
            }
        }
    }

    /// Announces `a` to every channel that wants it, recording each
    /// outcome. Returns how many deliveries succeeded and failed.
    pub async fn announce(
        &self,
        source_id: Option<Uuid>,
        a: &Announcement,
        task: &TaskHandle,
    ) -> Result<(usize, usize), String> {
        let channels = self
            .repo
            .list_channels()
            .await
            .map_err(|e| format!("reading the channels failed: {e}"))?;
        let (mut sent, mut failed) = (0, 0);
        for channel in channels.iter().filter(|c| c.wants(source_id, a.prerelease)) {
            let outcome = self.deliver(channel, a).await;
            match &outcome {
                Ok(()) => {
                    sent += 1;
                    task.info(format!("{}: sent", channel.input.name));
                }
                Err(e) => {
                    failed += 1;
                    task.warn(format!("{}: {e}", channel.input.name));
                }
            }
            if let Err(e) = self
                .repo
                .record_delivery(channel.id, Utc::now(), outcome.err())
                .await
            {
                log::error!("recording a delivery failed: {e}");
            }
        }
        Ok((sent, failed))
    }

    /// Announces every new release published on `bus` until the process
    /// exits.
    pub fn spawn(self: Arc<Self>, bus: &shelf_sync::EventBus, hub: TaskHub) {
        let mut rx = bus.subscribe();
        tokio::spawn(async move {
            loop {
                let event = match rx.recv().await {
                    Ok(event) => event,
                    Err(RecvError::Lagged(n)) => {
                        log::warn!("notifications: {n} events skipped (too many at once)");
                        continue;
                    }
                    Err(RecvError::Closed) => return,
                };
                let EventPayload::ReleasePublished(release) = &event.payload;
                let announcement = Announcement::from_event(release);
                let task = hub.begin("notify", event.source_id);
                let outcome = match self.announce(event.source_id, &announcement, &task).await {
                    Ok((0, 0)) => Ok(None),
                    Ok((sent, failed)) => Ok(Some(format!(
                        "{}: {sent} sent, {failed} failed",
                        announcement.title()
                    ))),
                    Err(e) => Err(e),
                };
                task.finish(outcome).await;
            }
        });
    }
}

/// `sha256=<hex HMAC-SHA256 of the body>`, as GitHub signs webhooks.
pub fn signature(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key");
    mac.update(body);
    let hex: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256={hex}")
}

async fn check(resp: Result<reqwest::Response, reqwest::Error>) -> Result<(), String> {
    let resp = resp.map_err(|e| e.without_url().to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("HTTP {}", resp.status().as_u16()))
    }
}
