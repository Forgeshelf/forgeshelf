//! `/api/v1/events`: activity feed (new releases).

use actix_web::web;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::event::{Event, EventPayload};
use shelf_core::model::GrantLevel;
use shelf_core::repository::EventRepository;
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::rbac::Rbac;

const DEFAULT_LIMIT: u64 = 50;
const MAX_LIMIT: u64 = 500;

#[derive(Deserialize)]
pub struct EventsQuery {
    limit: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventView {
    id: Uuid,
    kind: &'static str,
    source_id: Option<Uuid>,
    created_at: DateTime<Utc>,
    #[serde(flatten)]
    payload: PayloadView,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase", untagged)]
enum PayloadView {
    #[serde(rename_all = "camelCase")]
    ReleasePublished {
        owner: String,
        repo: String,
        tag: String,
        name: Option<String>,
        prerelease: bool,
        published_at: DateTime<Utc>,
        packages: usize,
    },
}

impl From<Event> for EventView {
    fn from(e: Event) -> Self {
        let kind = e.payload.kind();
        let payload = match e.payload {
            EventPayload::ReleasePublished(r) => PayloadView::ReleasePublished {
                owner: r.owner,
                repo: r.repo,
                tag: r.tag,
                name: r.name,
                prerelease: r.prerelease,
                published_at: r.published_at,
                packages: r.packages,
            },
        };
        Self {
            id: e.id,
            kind,
            source_id: e.source_id,
            created_at: e.created_at,
            payload,
        }
    }
}

/// `GET /api/v1/events?limit=50`: newest first, at most 500.
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    query: web::Query<EventsQuery>,
) -> Result<web::Json<Vec<EventView>>, ApiError> {
    auth.require(&rbac, &[Object::Instance], GrantLevel::Read)
        .await?;
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let events = repo.list_events(limit).await?;
    Ok(web::Json(events.into_iter().map(EventView::from).collect()))
}

#[derive(Deserialize)]
pub struct SummaryQuery {
    days: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryView {
    days: i64,
    since: DateTime<Utc>,
    /// New releases detected over the period (every one, not only the
    /// latest events).
    releases_published: u64,
}

/// `GET /api/v1/events/summary?days=7`: activity counts over the last days
/// (1 to 365, default 7).
pub async fn summary(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    query: web::Query<SummaryQuery>,
) -> Result<web::Json<SummaryView>, ApiError> {
    auth.require(&rbac, &[Object::Instance], GrantLevel::Read)
        .await?;
    let days = query.days.unwrap_or(7).clamp(1, 365);
    let since = Utc::now() - chrono::Duration::days(days);
    let releases_published = repo.count_events_since("release_published", since).await?;
    Ok(web::Json(SummaryView {
        days,
        since,
        releases_published,
    }))
}
