//! Activity events: the base of the activity feed and of notifications.

use chrono::{DateTime, Utc};
use uuid::Uuid;

/// A new release appeared on a source that was already synchronized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePublished {
    pub owner: String,
    pub repo: String,
    pub tag: String,
    pub name: Option<String>,
    pub prerelease: bool,
    pub published_at: DateTime<Utc>,
    /// Package assets stored for the release.
    pub packages: usize,
    /// The release's web page, when the forge gave it.
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventPayload {
    ReleasePublished(ReleasePublished),
}

impl EventPayload {
    /// Stored and API name of the event kind.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::ReleasePublished(_) => "release_published",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: Uuid,
    /// None once the source is deleted, or moved to another repository.
    pub source_id: Option<Uuid>,
    pub payload: EventPayload,
    pub created_at: DateTime<Utc>,
}

/// Input of `EventRepository::record_events`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEvent {
    pub source_id: Option<Uuid>,
    pub payload: EventPayload,
}
