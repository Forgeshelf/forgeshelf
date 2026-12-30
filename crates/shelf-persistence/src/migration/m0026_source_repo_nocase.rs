//! Two sources may not watch one repository, whatever the case of its
//! names: the database refuses it too. A database from before 0.10.0 may
//! hold such sources already: the migration names them and stops.

use sea_orm::{ConnectionTrait, Statement};
use sea_orm_migration::prelude::*;
use uuid::Uuid;

#[derive(DeriveMigrationName)]
pub struct Migration;

const INDEX: &str = "uq_sources_repo_nocase";

/// Fails naming the sources that watch one repository in different cases.
pub(crate) async fn refuse_case_duplicates(conn: &impl ConnectionTrait) -> Result<(), DbErr> {
    let rows = conn
        .query_all_raw(Statement::from_string(
            conn.get_database_backend(),
            "SELECT f.name AS forge, s.owner, s.repo, s.id FROM sources s \
             JOIN forges f ON f.id = s.forge_id \
             WHERE EXISTS (SELECT 1 FROM sources t WHERE t.forge_id = s.forge_id \
             AND lower(t.owner) = lower(s.owner) AND lower(t.repo) = lower(s.repo) \
             AND t.id <> s.id) \
             ORDER BY f.name, lower(s.owner), lower(s.repo), s.owner, s.repo",
        ))
        .await?;
    if rows.is_empty() {
        return Ok(());
    }
    let mut listed = Vec::with_capacity(rows.len());
    for row in rows {
        let forge: String = row.try_get("", "forge")?;
        let owner: String = row.try_get("", "owner")?;
        let repo: String = row.try_get("", "repo")?;
        let id: Uuid = row.try_get("", "id")?;
        listed.push(format!("{forge}: {owner}/{repo} (id {id})"));
    }
    Err(DbErr::Migration(format!(
        "these sources watch the same repository in different cases: start the \
         previous version, delete all but one of each, then upgrade again: {}",
        listed.join(", ")
    )))
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let conn = manager.get_connection();
        refuse_case_duplicates(conn).await?;
        conn.execute_unprepared(&format!(
            "CREATE UNIQUE INDEX {INDEX} ON sources (forge_id, lower(owner), lower(repo))"
        ))
        .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_index(Index::drop().name(INDEX).table("sources").to_owned())
            .await
    }
}
