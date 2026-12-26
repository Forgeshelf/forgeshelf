//! Release notifications: every new release is announced to the channels
//! that want it (webhook, ntfy, email). Each announcement is a task of the
//! hub, with one log line per channel.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use hmac::{Hmac, KeyInit, Mac};
use lettre::message::Mailbox;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde_json::json;
use sha2::Sha256;
use shelf_core::event::{EventPayload, ReleasePublished};
use shelf_core::notify::{NotificationChannel, NotifyTarget};
use shelf_core::repository::NotificationRepository;
use shelf_forge::Guard;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use crate::task_hub::{TaskHandle, TaskHub};

const TIMEOUT: Duration = Duration::from_secs(15);
/// Deliveries of one announcement made at once.
const CHANNELS_AT_ONCE: usize = 8;
/// Announcements delivered at once; the others wait their turn.
const ANNOUNCEMENTS_AT_ONCE: usize = 4;
/// Waits before each new attempt of a delivery that failed for a reason
/// that may pass (no answer, HTTP 408, 429 or 5xx, SMTP error).
const RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(10), Duration::from_secs(60)];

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

/// Where webhook and ntfy deliveries may go.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Egress {
    /// `FORGESHELF_NOTIFY_ALLOWED_HOSTS`: hosts allowed although they are,
    /// or resolve to, internal addresses.
    pub allowed_hosts: Vec<String>,
    /// `FORGESHELF_NOTIFY_PROXY`: the proxy deliveries go through
    /// (`http://`, `https://`, `socks5://` or `socks5h://`). The
    /// `HTTP_PROXY`/`HTTPS_PROXY` variables are ignored.
    pub proxy: Option<String>,
}

impl std::fmt::Debug for Egress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Egress")
            .field("allowed_hosts", &self.allowed_hosts)
            .field(
                "proxy",
                &self.proxy.as_deref().map(crate::config::redact_url),
            )
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DestinationError {
    Internal(String),
    /// Too many destinations being checked at once.
    Busy,
}

impl std::fmt::Display for DestinationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Internal(e) => f.write_str(e),
            Self::Busy => f.write_str("too many destination checks at once"),
        }
    }
}

enum Failure {
    /// No lookup slot free.
    Busy,
    Failed(String),
    /// May pass: worth another attempt.
    Transient(String),
}

impl Failure {
    fn into_message(self) -> String {
        match self {
            Self::Busy => UNREACHABLE.to_owned(),
            Self::Failed(e) | Self::Transient(e) => e,
        }
    }
}

/// What a failed delivery reports: the details only go to the logs, so
/// that deliveries do not probe the network for whoever sets channels.
const UNREACHABLE: &str = "the destination could not be reached (details in the server logs)";

pub struct Notifier {
    repo: Arc<dyn NotificationRepository>,
    http: reqwest::Client,
    guard: Guard,
    /// Through a proxy, which resolves destinations itself.
    proxied: bool,
    email: Option<Arc<dyn EmailSender>>,
    retry_delays: Vec<Duration>,
}

impl Notifier {
    pub fn new(repo: Arc<dyn NotificationRepository>, email: Option<Arc<dyn EmailSender>>) -> Self {
        Self::with_egress(repo, email, &Egress::default()).expect("HTTP client")
    }

    pub fn with_egress(
        repo: Arc<dyn NotificationRepository>,
        email: Option<Arc<dyn EmailSender>>,
        egress: &Egress,
    ) -> Result<Self, String> {
        let mut guard = Guard::strict();
        for host in &egress.allowed_hosts {
            guard = guard.exempting(host);
        }
        if let Some(proxy) = &egress.proxy {
            guard = guard
                .proxied_by(proxy)
                .map_err(|e| format!("FORGESHELF_NOTIFY_PROXY: {e}"))?;
        }
        let builder = guard
            .client()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT);
        let http = builder
            .build()
            .map_err(|e| format!("notification HTTP client: {e}"))?;
        Ok(Self {
            repo,
            http,
            guard,
            proxied: egress.proxy.is_some(),
            email,
            retry_delays: RETRY_DELAYS.to_vec(),
        })
    }

    /// Waits between the attempts of a delivery (tests shorten them).
    pub fn with_retry_delays(mut self, delays: Vec<Duration>) -> Self {
        self.retry_delays = delays;
        self
    }

    /// Refuses `url` when it is, or only resolves to, an internal address
    /// not in `FORGESHELF_NOTIFY_ALLOWED_HOSTS`.
    pub async fn check_destination(&self, url: &str) -> Result<(), DestinationError> {
        match self.guard.check_resolved(url).await {
            Ok(()) => Ok(()),
            Err(shelf_forge::ForgeError::RateLimited { .. }) => Err(DestinationError::Busy),
            Err(e) => Err(DestinationError::Internal(e.to_string())),
        }
    }

    async fn post(
        &self,
        channel: &NotificationChannel,
        url: &str,
        req: reqwest::RequestBuilder,
        wait: bool,
    ) -> Result<(), Failure> {
        // Without a proxy, the client's resolver refuses internal addresses:
        // only literal ones need a check. Through one, the destination is
        // looked up first, failing when no lookup slot frees up; a name
        // that does not resolve here goes to the proxy, which must filter it.
        let checked = match (self.proxied, wait) {
            (false, _) => self.guard.check(url),
            (true, true) => self.guard.check_resolved_waiting(url).await,
            (true, false) => self.guard.check_resolved(url).await,
        };
        match checked {
            Ok(()) => {}
            Err(shelf_forge::ForgeError::RateLimited { .. }) if !wait => return Err(Failure::Busy),
            Err(e) => {
                log::warn!("notification channel {}: {e}", channel.id);
                return Err(Failure::Failed(UNREACHABLE.to_owned()));
            }
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => Ok(()),
            Ok(resp) => {
                let status = resp.status();
                let message = format!("HTTP {}", status.as_u16());
                if status.is_server_error()
                    || status == reqwest::StatusCode::TOO_MANY_REQUESTS
                    || status == reqwest::StatusCode::REQUEST_TIMEOUT
                {
                    Err(Failure::Transient(message))
                } else {
                    Err(Failure::Failed(message))
                }
            }
            Err(e) => {
                log::warn!("notification channel {}: {}", channel.id, e.without_url());
                Err(Failure::Transient(UNREACHABLE.to_owned()))
            }
        }
    }

    /// Whether email channels can deliver.
    pub fn email_configured(&self) -> bool {
        self.email.is_some()
    }

    /// Sends `a` to `channel`, once.
    pub async fn deliver(
        &self,
        channel: &NotificationChannel,
        a: &Announcement,
    ) -> Result<(), String> {
        self.send(channel, a, true)
            .await
            .map_err(Failure::into_message)
    }

    /// Sends `a` to `channel`, trying again after each delay of
    /// `retry_delays` while the failure may pass.
    pub async fn deliver_with_retries(
        &self,
        channel: &NotificationChannel,
        a: &Announcement,
    ) -> Result<(), String> {
        let mut delays = self.retry_delays.iter();
        loop {
            match self.send(channel, a, true).await {
                Ok(()) => return Ok(()),
                Err(Failure::Transient(e)) => match delays.next() {
                    Some(delay) => {
                        log::info!(
                            "notification channel {}: {e}, trying again in {}s",
                            channel.id,
                            delay.as_secs()
                        );
                        tokio::time::sleep(*delay).await;
                    }
                    None => return Err(e),
                },
                Err(f) => return Err(f.into_message()),
            }
        }
    }

    /// Sends `a` to `channel` now, on the lookup slots of channel saves:
    /// `Err(Busy)` when none is free, so that tests never hold up
    /// deliveries.
    pub async fn try_deliver(
        &self,
        channel: &NotificationChannel,
        a: &Announcement,
    ) -> Result<Result<(), String>, DestinationError> {
        match self.send(channel, a, false).await {
            Ok(()) => Ok(Ok(())),
            Err(Failure::Busy) => Err(DestinationError::Busy),
            Err(Failure::Failed(e) | Failure::Transient(e)) => Ok(Err(e)),
        }
    }

    async fn send(
        &self,
        channel: &NotificationChannel,
        a: &Announcement,
        wait: bool,
    ) -> Result<(), Failure> {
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
                self.post(channel, url, req.body(body), wait).await
            }
            NotifyTarget::Ntfy {
                server,
                topic,
                token,
            } => {
                let url = format!("{}/{topic}", server.trim_end_matches('/'));
                let mut req = self
                    .http
                    .post(&url)
                    .header("Title", a.title())
                    .header("Click", a.url())
                    .header("Tags", "package");
                if let Some(token) = token {
                    req = req.bearer_auth(token);
                }
                self.post(channel, &url, req.body(a.text()), wait).await
            }
            NotifyTarget::Email { to } => {
                let sender = self.email.as_ref().ok_or_else(|| {
                    Failure::Failed(
                        "email is not configured (FORGESHELF_SMTP_URL, FORGESHELF_SMTP_FROM)"
                            .into(),
                    )
                })?;
                sender
                    .send(to, &a.title(), &a.text())
                    .await
                    .map_err(Failure::Transient)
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
        let mut deliveries = Vec::new();
        for channel in channels.iter().filter(|c| c.wants(source_id, a.prerelease)) {
            deliveries.push(async move { (channel, self.deliver_with_retries(channel, a).await) });
        }
        let outcomes: Vec<_> = futures_util::stream::iter(deliveries)
            .buffer_unordered(CHANNELS_AT_ONCE)
            .collect()
            .await;
        let (mut sent, mut failed) = (0, 0);
        for (channel, outcome) in outcomes {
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
    /// exits. Each event is taken off the bus at once, so that slow
    /// deliveries never make it drop events.
    pub fn spawn(self: Arc<Self>, bus: &shelf_sync::EventBus, hub: TaskHub) {
        let mut rx = bus.subscribe();
        let turns = Arc::new(tokio::sync::Semaphore::new(ANNOUNCEMENTS_AT_ONCE));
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
                let (notifier, hub, turns) = (self.clone(), hub.clone(), turns.clone());
                tokio::spawn(async move {
                    let Ok(_turn) = turns.acquire_owned().await else {
                        return;
                    };
                    let EventPayload::ReleasePublished(release) = &event.payload;
                    let announcement = Announcement::from_event(release);
                    let task = hub.begin("notify", event.source_id);
                    let outcome = match notifier
                        .announce(event.source_id, &announcement, &task)
                        .await
                    {
                        Ok((0, 0)) => Ok(None),
                        Ok((sent, failed)) => Ok(Some(format!(
                            "{}: {sent} sent, {failed} failed",
                            announcement.title()
                        ))),
                        Err(e) => Err(e),
                    };
                    task.finish(outcome).await;
                });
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
