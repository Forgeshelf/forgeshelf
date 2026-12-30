//! Notification channels: where new releases are announced.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Where and how a channel delivers.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NotifyTarget {
    /// A JSON POST; signed with HMAC-SHA256 when a secret is set.
    Webhook { url: String, secret: Option<String> },
    /// A message to an ntfy topic.
    Ntfy {
        server: String,
        topic: String,
        token: Option<String>,
    },
    /// An email to these addresses, through the configured SMTP server.
    Email { to: Vec<String> },
    /// Stored encrypted, and none of the configured keys decrypts it: its
    /// settings must be entered again. Never stored.
    #[serde(skip)]
    Unreadable { kind: String, reason: String },
}

impl NotifyTarget {
    pub fn kind(&self) -> &str {
        match self {
            Self::Webhook { .. } => "webhook",
            Self::Ntfy { .. } => "ntfy",
            Self::Email { .. } => "email",
            Self::Unreadable { kind, .. } => kind,
        }
    }
}

/// `scheme://host:port`: credentials, path and query may be secrets.
fn origin(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return "…".to_owned();
    };
    // `\` ends the authority too: URL parsers read it as `/` in http(s).
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    format!("{scheme}://{host}")
}

/// Never prints secrets, credentials, webhook paths or ntfy topics.
impl std::fmt::Debug for NotifyTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Webhook { url, secret } => f
                .debug_struct("Webhook")
                .field("url", &format!("{}/…", origin(url)))
                .field("secret", &secret.as_ref().map(|_| "***"))
                .finish(),
            Self::Ntfy { server, token, .. } => f
                .debug_struct("Ntfy")
                .field("server", &origin(server))
                .field("topic", &"***")
                .field("token", &token.as_ref().map(|_| "***"))
                .finish(),
            Self::Email { to } => f.debug_struct("Email").field("to", to).finish(),
            Self::Unreadable { kind, reason } => f
                .debug_struct("Unreadable")
                .field("kind", kind)
                .field("reason", reason)
                .finish(),
        }
    }
}

/// What a channel announces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelInput {
    pub name: String,
    pub target: NotifyTarget,
    pub enabled: bool,
    pub include_prereleases: bool,
    /// Sources to announce; empty: every source.
    pub source_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationChannel {
    pub id: Uuid,
    pub input: ChannelInput,
    pub created_at: DateTime<Utc>,
    pub last_sent_at: Option<DateTime<Utc>>,
    /// Error of the last delivery; None after a success.
    pub last_error: Option<String>,
}

impl NotificationChannel {
    /// Whether a release of `source_id` goes to this channel.
    pub fn wants(&self, source_id: Option<Uuid>, prerelease: bool) -> bool {
        self.input.enabled
            && (self.input.include_prereleases || !prerelease)
            && (self.input.source_ids.is_empty()
                || source_id.is_some_and(|id| self.input.source_ids.contains(&id)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(
        source_ids: Vec<Uuid>,
        include_prereleases: bool,
        enabled: bool,
    ) -> NotificationChannel {
        NotificationChannel {
            id: Uuid::nil(),
            input: ChannelInput {
                name: "c".into(),
                target: NotifyTarget::Email { to: vec![] },
                enabled,
                include_prereleases,
                source_ids,
            },
            created_at: Utc::now(),
            last_sent_at: None,
            last_error: None,
        }
    }

    #[test]
    fn channels_filter_by_source_prerelease_and_state() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        assert!(channel(vec![], false, true).wants(Some(a), false));
        assert!(!channel(vec![], false, true).wants(Some(a), true));
        assert!(channel(vec![], true, true).wants(Some(a), true));
        assert!(channel(vec![a], false, true).wants(Some(a), false));
        assert!(!channel(vec![a], false, true).wants(Some(b), false));
        assert!(!channel(vec![a], false, true).wants(None, false));
        assert!(!channel(vec![], true, false).wants(Some(a), false));
    }

    #[test]
    fn secrets_never_show_in_debug_output() {
        let t = NotifyTarget::Ntfy {
            server: "https://ntfy.sh".into(),
            topic: "t".into(),
            token: Some("tk_secret".into()),
        };
        assert!(!format!("{t:?}").contains("tk_secret"));
        let w = NotifyTarget::Webhook {
            url: "https://x".into(),
            secret: Some("whsec".into()),
        };
        assert!(!format!("{w:?}").contains("whsec"));
    }

    #[test]
    fn debug_output_hides_secrets_webhook_paths_and_topics() {
        let webhook = NotifyTarget::Webhook {
            url: "https://bot:pw@hooks.slack.com/services/T0/B0/XXXX?x=1".into(),
            secret: Some("whsec".into()),
        };
        let ntfy = NotifyTarget::Ntfy {
            server: "https://alice:pa55@ntfy.sh".into(),
            topic: "s3cr3t-topic".into(),
            token: Some("tk_1".into()),
        };
        let out = format!("{webhook:?} {ntfy:?}");
        assert!(out.contains("https://hooks.slack.com/…"), "{out}");
        assert!(out.contains("https://ntfy.sh"), "{out}");
        for secret in [
            "pw",
            "XXXX",
            "whsec",
            "s3cr3t-topic",
            "tk_1",
            "alice",
            "pa55",
        ] {
            assert!(!out.contains(secret), "{secret} in {out}");
        }
        let backslashed = NotifyTarget::Webhook {
            url: "https://hooks.slack.com\\services\\XXXX@evil.example/x".into(),
            secret: None,
        };
        let out = format!("{backslashed:?}");
        assert!(out.contains("https://hooks.slack.com/…"), "{out}");
        assert!(!out.contains("XXXX") && !out.contains("evil"), "{out}");
    }
}
