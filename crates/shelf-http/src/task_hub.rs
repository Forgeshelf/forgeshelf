//! Live view of the background tasks: running ones are kept in memory and
//! every change is broadcast (the Tasks page follows them over SSE).
//!
//! Rounds run every minute; only those that did something, or failed, are
//! stored with their logs, so the history stays readable.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use shelf_core::model::TaskStatus;
use shelf_core::repository::TaskRepository;
use shelf_core::task::{MAX_TASK_LOGS, Task, TaskLogLine};
use tokio::sync::broadcast;
use uuid::Uuid;

/// Events buffered for a slow subscriber before it skips some.
const CHANNEL_CAPACITY: usize = 256;

#[derive(Debug, Clone)]
pub enum TaskEvent {
    /// A task started, or ended (`status` tells).
    Task(Task),
    Log {
        task_id: Uuid,
        line: TaskLogLine,
    },
}

#[derive(Clone)]
pub struct TaskHub {
    inner: Arc<Inner>,
}

struct Inner {
    running: Mutex<BTreeMap<Uuid, Task>>,
    /// Finished tasks since the start, by kind and status.
    finished: Mutex<BTreeMap<(String, &'static str), u64>>,
    events: broadcast::Sender<TaskEvent>,
    store: Arc<dyn TaskRepository>,
}

impl TaskHub {
    pub fn new(store: Arc<dyn TaskRepository>) -> Self {
        Self {
            inner: Arc::new(Inner {
                running: Mutex::default(),
                finished: Mutex::default(),
                events: broadcast::channel(CHANNEL_CAPACITY).0,
                store,
            }),
        }
    }

    /// Every change from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<TaskEvent> {
        self.inner.events.subscribe()
    }

    /// Tasks running right now, oldest first.
    pub fn running(&self) -> Vec<Task> {
        self.lock().values().cloned().collect()
    }

    /// Finished tasks since the start, by kind and status.
    pub fn finished_counts(&self) -> BTreeMap<(String, &'static str), u64> {
        self.inner.finished.lock().expect("task hub lock").clone()
    }

    fn count_finished(&self, task: &Task) {
        *self
            .inner
            .finished
            .lock()
            .expect("task hub lock")
            .entry((task.kind.clone(), task.status.as_str()))
            .or_default() += 1;
    }

    /// A running task, logs included.
    pub fn find_running(&self, id: Uuid) -> Option<Task> {
        self.lock().get(&id).cloned()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<Uuid, Task>> {
        self.inner.running.lock().expect("task hub lock")
    }

    pub fn begin(&self, kind: &str, source_id: Option<Uuid>) -> TaskHandle {
        let task = Task {
            id: Uuid::now_v7(),
            kind: kind.to_owned(),
            status: TaskStatus::Running,
            source_id,
            started_at: Utc::now(),
            finished_at: None,
            summary: None,
            error: None,
            logs: Vec::new(),
        };
        self.lock().insert(task.id, task.clone());
        let _ = self.inner.events.send(TaskEvent::Task(task.clone()));
        TaskHandle {
            hub: self.clone(),
            id: task.id,
        }
    }
}

/// One running task. Dropped without `finish`, it ends as failed.
pub struct TaskHandle {
    hub: TaskHub,
    id: Uuid,
}

impl TaskHandle {
    pub fn info(&self, message: impl Into<String>) {
        self.log("info", message.into());
    }

    pub fn warn(&self, message: impl Into<String>) {
        self.log("warn", message.into());
    }

    pub fn error(&self, message: impl Into<String>) {
        self.log("error", message.into());
    }

    fn log(&self, level: &'static str, message: String) {
        let kind = self.hub.lock().get(&self.id).map(|t| t.kind.clone());
        let kind = kind.unwrap_or_default();
        match level {
            "error" => log::error!("{kind}: {message}"),
            "warn" => log::warn!("{kind}: {message}"),
            _ => log::info!("{kind}: {message}"),
        }
        let line = TaskLogLine {
            at: Utc::now(),
            level,
            message,
        };
        if let Some(task) = self.hub.lock().get_mut(&self.id)
            && task.logs.len() < MAX_TASK_LOGS
        {
            task.logs.push(line.clone());
        }
        let _ = self.hub.inner.events.send(TaskEvent::Log {
            task_id: self.id,
            line,
        });
    }

    /// Ends the task: `Ok(None)` when it found nothing to do (not kept),
    /// `Ok(Some(summary))` when it did something, `Err` when it failed.
    pub async fn finish(self, outcome: Result<Option<String>, String>) {
        let Some(mut task) = self.hub.lock().remove(&self.id) else {
            return;
        };
        // Removed from the running list: `Drop` has nothing left to do.
        task.finished_at = Some(Utc::now());
        let keep = match outcome {
            Ok(None) => {
                task.status = TaskStatus::Succeeded;
                false
            }
            Ok(Some(summary)) => {
                task.status = TaskStatus::Succeeded;
                task.summary = Some(summary);
                true
            }
            Err(error) => {
                task.status = TaskStatus::Failed;
                task.error = Some(error);
                true
            }
        };
        self.hub.count_finished(&task);
        if keep && let Err(e) = self.hub.inner.store.save_task(&task).await {
            log::error!("storing task {} failed: {e}", task.id);
        }
        let _ = self.hub.inner.events.send(TaskEvent::Task(task));
    }
}

impl Drop for TaskHandle {
    /// A task that panicked or was cancelled leaves the running list.
    fn drop(&mut self) {
        let Some(mut task) = self.hub.lock().remove(&self.id) else {
            return;
        };
        task.status = TaskStatus::Failed;
        task.finished_at = Some(Utc::now());
        task.error = Some("interrupted".into());
        self.hub.count_finished(&task);
        let _ = self.hub.inner.events.send(TaskEvent::Task(task));
    }
}
