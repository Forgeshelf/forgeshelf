//! Background tasks: history, details with logs, and a live stream (SSE).

use std::time::Duration;

use actix_web::{HttpResponse, web};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use futures_util::stream;
use serde::Serialize;
use shelf_core::access::Object;
use shelf_core::model::GrantLevel;
use shelf_core::repository::TaskRepository;
use shelf_core::task::{Task, TaskLogLine};
use shelf_persistence::SeaOrmRepository;
use tokio::sync::broadcast::error::RecvError;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::rbac::Rbac;
use crate::task_hub::{TaskEvent, TaskHub};

/// Finished tasks listed.
const HISTORY: u64 = 50;
/// A comment line this often keeps proxies from closing an idle stream.
const KEEPALIVE: Duration = Duration::from_secs(15);

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LogView {
    at: DateTime<Utc>,
    level: &'static str,
    message: String,
}

impl From<&TaskLogLine> for LogView {
    fn from(l: &TaskLogLine) -> Self {
        Self {
            at: l.at,
            level: l.level,
            message: l.message.clone(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    id: Uuid,
    kind: String,
    status: &'static str,
    source_id: Option<Uuid>,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    summary: Option<String>,
    error: Option<String>,
    /// Only in the details and the live stream.
    #[serde(skip_serializing_if = "Option::is_none")]
    logs: Option<Vec<LogView>>,
}

fn view(task: &Task, with_logs: bool) -> TaskView {
    TaskView {
        id: task.id,
        kind: task.kind.clone(),
        status: task.status.as_str(),
        source_id: task.source_id,
        started_at: task.started_at,
        finished_at: task.finished_at,
        summary: task.summary.clone(),
        error: task.error.clone(),
        logs: with_logs.then(|| task.logs.iter().map(LogView::from).collect()),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TasksView {
    running: Vec<TaskView>,
    /// Finished tasks that did something or failed, newest first.
    recent: Vec<TaskView>,
}

async fn require_read(auth: &AuthUser, rbac: &Rbac) -> Result<(), ApiError> {
    auth.require(rbac, &[Object::Instance], GrantLevel::Read)
        .await
}

/// `GET /api/v1/tasks`
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    hub: web::Data<TaskHub>,
) -> Result<web::Json<TasksView>, ApiError> {
    require_read(&auth, &rbac).await?;
    Ok(web::Json(TasksView {
        running: hub.running().iter().map(|t| view(t, false)).collect(),
        recent: repo
            .list_tasks(HISTORY)
            .await?
            .iter()
            .map(|t| view(t, false))
            .collect(),
    }))
}

/// `GET /api/v1/tasks/{id}`: with its logs, running or finished.
pub async fn get(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    hub: web::Data<TaskHub>,
    id: web::Path<Uuid>,
) -> Result<web::Json<TaskView>, ApiError> {
    require_read(&auth, &rbac).await?;
    let id = id.into_inner();
    let task = match hub.find_running(id) {
        Some(task) => task,
        None => repo
            .find_task(id)
            .await?
            .ok_or_else(|| ApiError::not_found("task not found"))?,
    };
    Ok(web::Json(view(&task, true)))
}

fn sse(event: &str, data: &impl Serialize) -> Bytes {
    let json = serde_json::to_string(data).unwrap_or_else(|_| "null".into());
    Bytes::from(format!("event: {event}\ndata: {json}\n\n"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogEvent {
    task_id: Uuid,
    #[serde(flatten)]
    line: LogView,
}

/// `GET /api/v1/tasks/events`: `task` events (started or finished, without
/// logs) and `log` events (one line of a running task), as server-sent
/// events. A client that falls behind gets a `lagged` event and should
/// reload the list.
pub async fn events(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    hub: web::Data<TaskHub>,
) -> Result<HttpResponse, ApiError> {
    require_read(&auth, &rbac).await?;
    let receiver = hub.subscribe();
    let keepalive = tokio::time::interval_at(tokio::time::Instant::now() + KEEPALIVE, KEEPALIVE);
    let body = stream::unfold((receiver, keepalive), |(mut rx, mut tick)| async move {
        let chunk = tokio::select! {
            event = rx.recv() => match event {
                Ok(TaskEvent::Task(task)) => sse("task", &view(&task, false)),
                Ok(TaskEvent::Log { task_id, line }) => sse(
                    "log",
                    &LogEvent { task_id, line: LogView::from(&line) },
                ),
                Err(RecvError::Lagged(skipped)) => sse("lagged", &skipped),
                Err(RecvError::Closed) => return None,
            },
            _ = tick.tick() => Bytes::from_static(b": keepalive\n\n"),
        };
        Some((Ok::<_, actix_web::Error>(chunk), (rx, tick)))
    });
    // A first chunk right away: proxies and browsers see the stream open
    // before the first event. `retry` paces the browser's reconnections.
    let hello = stream::once(async { Ok(Bytes::from_static(b"retry: 5000\n: connected\n\n")) });
    let body = futures_util::StreamExt::chain(hello, body);
    Ok(HttpResponse::Ok()
        .content_type("text/event-stream")
        .insert_header(("Cache-Control", "no-cache"))
        // Reverse proxies must not buffer the stream.
        .insert_header(("X-Accel-Buffering", "no"))
        .streaming(body))
}
