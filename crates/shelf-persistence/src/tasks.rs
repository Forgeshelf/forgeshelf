//! `TaskRepository`: finished background tasks and their logs.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::ActiveValue::Set;
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use serde_json::{Value, json};
use shelf_core::repository::{PersistenceError, Result, TaskRepository};
use shelf_core::task::{Task, TaskLogLine};
use uuid::Uuid;

use crate::SeaOrmRepository;
use crate::db::{map_db_err, parse_enum};
use crate::entity::task;

fn level(raw: &str) -> &'static str {
    match raw {
        "warn" => "warn",
        "error" => "error",
        _ => "info",
    }
}

fn from_row(row: task::Model) -> Result<Task> {
    let logs = row.payload["logs"]
        .as_array()
        .map(|lines| {
            lines
                .iter()
                .filter_map(|l| {
                    Some(TaskLogLine {
                        at: l["at"].as_str()?.parse().ok()?,
                        level: level(l["level"].as_str()?),
                        message: l["message"].as_str()?.to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Task {
        id: row.id,
        kind: row.kind,
        status: parse_enum(&row.status)?,
        source_id: row.source_id,
        started_at: row
            .started_at
            .ok_or_else(|| PersistenceError::Mapping("task without start".into()))?,
        finished_at: row.finished_at,
        summary: row.payload["summary"].as_str().map(str::to_owned),
        error: row.error,
        logs,
    })
}

#[async_trait]
impl TaskRepository for SeaOrmRepository {
    async fn save_task(&self, t: &Task) -> Result<()> {
        let logs: Vec<Value> = t
            .logs
            .iter()
            .map(|l| json!({"at": l.at.to_rfc3339(), "level": l.level, "message": l.message}))
            .collect();
        task::ActiveModel {
            id: Set(t.id),
            kind: Set(t.kind.clone()),
            status: Set(t.status.as_str().to_owned()),
            payload: Set(json!({"summary": t.summary, "logs": logs})),
            source_id: Set(t.source_id),
            shelf_id: Set(None),
            created_at: Set(t.started_at),
            started_at: Set(Some(t.started_at)),
            finished_at: Set(t.finished_at),
            error: Set(t.error.clone()),
        }
        .insert(self.connection())
        .await
        .map_err(map_db_err)?;
        Ok(())
    }

    async fn list_tasks(&self, limit: u64) -> Result<Vec<Task>> {
        task::Entity::find()
            .order_by_desc(task::Column::CreatedAt)
            .order_by_desc(task::Column::Id)
            .limit(limit)
            .all(self.connection())
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(from_row)
            .collect()
    }

    async fn find_task(&self, id: Uuid) -> Result<Option<Task>> {
        task::Entity::find_by_id(id)
            .one(self.connection())
            .await
            .map_err(map_db_err)?
            .map(from_row)
            .transpose()
    }

    async fn prune_tasks(&self, before: DateTime<Utc>) -> Result<u64> {
        Ok(task::Entity::delete_many()
            .filter(task::Column::CreatedAt.lt(before))
            .exec(self.connection())
            .await
            .map_err(map_db_err)?
            .rows_affected)
    }
}
