//! Background tasks (polls, header indexing, publications, janitor) and
//! their logs, as shown on the Tasks page.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::model::TaskStatus;

/// Log lines kept per task.
pub const MAX_TASK_LOGS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskLogLine {
    pub at: DateTime<Utc>,
    /// `info`, `warn` or `error`.
    pub level: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: Uuid,
    /// `poll`, `index`, `publish` or `janitor`.
    pub kind: String,
    pub status: TaskStatus,
    /// The source a poll on demand was about.
    pub source_id: Option<Uuid>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// What the task did, in one line.
    pub summary: Option<String>,
    pub error: Option<String>,
    pub logs: Vec<TaskLogLine>,
}
