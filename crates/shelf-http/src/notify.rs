//! Release notifications: every new release is announced to the channels
//! that want it (webhook, ntfy, email). Each announcement is a task of the
//! hub, with one log line per channel.

use std::collections::HashMap;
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
use shelf_forge::Guard;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use crate::task_hub::{TaskHandle, TaskHub};

const TIMEOUT: Duration = Duration::from_secs(15);
/// Sends in flight at once, all channels together.
const ATTEMPTS_AT_ONCE: usize = 16;
/// Delivery attempts in flight at once to one channel: a dead destination
/// takes no more, however many releases wait for it.
const ATTEMPTS_PER_CHANNEL: usize = 2;
/// Deliveries started and not finished (waiting, sending or between
/// attempts) at most; past that, new releases wait in the queue.
const MAX_PENDING: usize = 1024;
/// Releases waiting for their deliveries to start at most; past that, new
/// ones are dropped (and logged).
const QUEUE: usize = 256;
/// Through a proxy, the lookups of deliveries in flight, all notifiers
/// together: no more than the slots they wait for.
static PROXIED_TURNS: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(shelf_forge::WAITING_LOOKUP_SLOTS);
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
    async fn send(&self, to: &[String], subject: &str, body: &str) -> Result<(), EmailError>;
}

/// Why an email was not sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmailError {
    /// Sending it again would fail the same way: an invalid address, a
    /// recipient the server refuses for good.
    Permanent(String),
    /// May pass: the server unreachable or refusing for now.
    Transient(String),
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
    async fn send(&self, to: &[String], subject: &str, body: &str) -> Result<(), EmailError> {
        let mut message = Message::builder().from(self.from.clone()).subject(subject);
        for address in to {
            let mailbox: Mailbox = address
                .parse()
                .map_err(|e| EmailError::Permanent(format!("recipient {address:?}: {e}")))?;
            message = message.to(mailbox);
        }
        let message = message
            .body(body.to_owned())
            .map_err(|e| EmailError::Permanent(format!("building the email: {e}")))?;
        self.transport.send(message).await.map(|_| ()).map_err(|e| {
            let message = format!("SMTP: {e}");
            if e.is_permanent() {
                EmailError::Permanent(message)
            } else {
                EmailError::Transient(message)
            }
        })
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
    attempts: tokio::sync::Semaphore,
    per_channel: std::sync::Mutex<HashMap<Uuid, Arc<tokio::sync::Semaphore>>>,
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
            attempts: tokio::sync::Semaphore::new(ATTEMPTS_AT_ONCE),
            per_channel: std::sync::Mutex::default(),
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
            (true, true) => {
                // A turn per lookup slot, given back with the slot when the
                // lookup really ends: a delivery waits for its turn rather
                // than being refused for want of a slot. The send takes none.
                let turn = PROXIED_TURNS.acquire().await.expect("never closed");
                self.guard.check_resolved_in_turn(url, turn).await
            }
            (true, false) => self.guard.check_resolved(url).await,
        };
        match checked {
            Ok(()) => {}
            Err(shelf_forge::ForgeError::RateLimited { .. }) if !wait => return Err(Failure::Busy),
            Err(shelf_forge::ForgeError::RateLimited { .. }) => {
                log::warn!("notification channel {}: no lookup slot free", channel.id);
                return Err(Failure::Transient(UNREACHABLE.to_owned()));
            }
            Err(e) => {
                log::warn!("notification channel {}: {e}", channel.id);
                return Err(Failure::Failed(UNREACHABLE.to_owned()));
            }
        }
        let _turn = self.attempts.acquire().await.expect("never closed");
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

    /// One attempt, within the channel's share of the attempts in flight;
    /// the send itself takes one of the turns shared by all channels.
    async fn attempt(
        &self,
        channel: &NotificationChannel,
        a: &Announcement,
    ) -> Result<(), Failure> {
        let mine = crate::cache::lock(&self.per_channel)
            .entry(channel.id)
            .or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(ATTEMPTS_PER_CHANNEL)))
            .clone();
        let outcome = {
            let _channel_turn = mine.acquire().await.expect("never closed");
            self.send(channel, a, true).await
        };
        // Every clone is taken under this lock: the map's and ours alone
        // mean no attempt waits for this channel.
        let mut per_channel = crate::cache::lock(&self.per_channel);
        if Arc::strong_count(&mine) == 2 {
            per_channel.remove(&channel.id);
        }
        // Under the lock too, so that the last attempt to finish sees 2.
        drop(mine);
        drop(per_channel);
        outcome
    }

    /// Sends `a` to `channel`, trying again after each delay of
    /// `retry_delays` while the failure may pass. No turn is held between
    /// attempts.
    pub async fn deliver_with_retries(
        &self,
        channel: &NotificationChannel,
        a: &Announcement,
    ) -> Result<(), String> {
        let mut delays = self.retry_delays.iter();
        loop {
            match self.attempt(channel, a).await {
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
            NotifyTarget::Unreadable { reason, .. } => Err(Failure::Failed(unreadable(reason))),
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
                let _turn = self.attempts.acquire().await.expect("never closed");
                sender
                    .send(to, &a.title(), &a.text())
                    .await
                    .map_err(|e| match e {
                        EmailError::Permanent(e) => Failure::Failed(e),
                        EmailError::Transient(e) => Failure::Transient(e),
                    })
            }
        }
    }

    /// The channels that want a release of `source_id`.
    async fn channels_for(
        &self,
        source_id: Option<Uuid>,
        a: &Announcement,
    ) -> Result<Vec<NotificationChannel>, String> {
        Ok(self
            .repo
            .list_channels()
            .await
            .map_err(|e| format!("reading the channels failed: {e}"))?
            .into_iter()
            .filter(|c| c.wants(source_id, a.prerelease))
            .collect())
    }

    /// Announces `a` to every channel that wants it, recording each
    /// outcome. Returns how many deliveries succeeded and failed.
    pub async fn announce(
        &self,
        source_id: Option<Uuid>,
        a: &Announcement,
        task: &TaskHandle,
    ) -> Result<(usize, usize), String> {
        let channels = self.channels_for(source_id, a).await?;
        Ok(self.deliver_all(&channels, a, task, Vec::new()).await)
    }

    /// Delivers `a` to `channels` together, each outcome recorded as soon
    /// as it is known. Each delivery gives one of `pending` back when done.
    async fn deliver_all(
        &self,
        channels: &[NotificationChannel],
        a: &Announcement,
        task: &TaskHandle,
        mut pending: Vec<tokio::sync::OwnedSemaphorePermit>,
    ) -> (usize, usize) {
        let mut deliveries = Vec::new();
        for channel in channels {
            let permit = pending.pop();
            deliveries.push(async move {
                let _permit = permit;
                let outcome = self.deliver_with_retries(channel, a).await;
                match &outcome {
                    Ok(()) => task.info(format!("{}: sent", channel.input.name)),
                    Err(e) => task.warn(format!("{}: {e}", channel.input.name)),
                }
                let sent = outcome.is_ok();
                if let Err(e) = self
                    .repo
                    .record_delivery(channel.id, Utc::now(), outcome.err())
                    .await
                {
                    log::error!("recording a delivery failed: {e}");
                }
                sent
            });
        }
        let sent = futures_util::future::join_all(deliveries)
            .await
            .into_iter()
            .filter(|sent| *sent)
            .count();
        (sent, channels.len() - sent)
    }

    /// Announces every new release published on `bus` until the process
    /// exits. Events are taken off the bus at once into a bounded queue,
    /// whose releases start their deliveries while fewer than
    /// `MAX_PENDING` are under way.
    pub fn spawn(self: Arc<Self>, bus: &shelf_sync::EventBus, hub: TaskHub) {
        let mut rx = bus.subscribe();
        let (queue, mut queued) = tokio::sync::mpsc::channel::<shelf_core::event::Event>(QUEUE);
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
                if let Err(tokio::sync::mpsc::error::TrySendError::Full(event)) =
                    queue.try_send(event)
                {
                    log::warn!(
                        "notifications: queue full, release event {} not announced",
                        event.id
                    );
                }
            }
        });
        let pending = Arc::new(tokio::sync::Semaphore::new(MAX_PENDING));
        tokio::spawn(async move {
            while let Some(event) = queued.recv().await {
                let EventPayload::ReleasePublished(release) = &event.payload;
                let announcement = Announcement::from_event(release);
                let task = hub.begin("notify", event.source_id);
                let channels = match self.channels_for(event.source_id, &announcement).await {
                    Ok(channels) if channels.is_empty() => {
                        task.finish(Ok(None)).await;
                        continue;
                    }
                    Ok(channels) => channels,
                    Err(e) => {
                        task.finish(Err(e)).await;
                        continue;
                    }
                };
                let wanted = u32::try_from(channels.len().min(MAX_PENDING)).unwrap_or(1);
                let Ok(mut all) = pending.clone().acquire_many_owned(wanted).await else {
                    return;
                };
                let mut permits = Vec::new();
                while all.num_permits() > 1 {
                    permits.extend(all.split(1));
                }
                permits.push(all);
                let notifier = self.clone();
                tokio::spawn(async move {
                    let (sent, failed) = notifier
                        .deliver_all(&channels, &announcement, &task, permits)
                        .await;
                    task.finish(Ok(Some(format!(
                        "{}: {sent} sent, {failed} failed",
                        announcement.title()
                    ))))
                    .await;
                });
            }
        });
    }
}

/// `sha256=<hex HMAC-SHA256 of the body>`, as GitHub signs webhooks.
/// Why a channel whose settings do not decrypt cannot deliver.
pub fn unreadable(reason: &str) -> String {
    format!(
        "{reason}: configure the key that encrypted them \
         (FORGESHELF_SECRETS_OLD_KEYS), or enter the channel settings again"
    )
}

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
