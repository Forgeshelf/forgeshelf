use sea_orm::{ConnectOptions, Database, DatabaseConnection, DbErr};
use sea_orm_migration::MigratorTrait;

use crate::migration::{Migrator, m0026_source_repo_nocase};

/// Open a connection pool. The backend follows the URL scheme:
/// `sqlite://…` or `postgres://…`.
pub async fn connect(database_url: &str) -> Result<DatabaseConnection, DbErr> {
    let mut opts = ConnectOptions::new(database_url.to_owned());
    opts.sqlx_logging(false);
    // A shared in-memory SQLite database lives only as long as its single
    // connection: a larger pool would hand each query its own empty database.
    if database_url.contains(":memory:") {
        opts.max_connections(1);
    }
    Database::connect(opts).await
}

/// Apply every pending migration.
pub async fn run_migrations(conn: &DatabaseConnection) -> Result<(), DbErr> {
    // sea-orm commits each migration on its own: checked before any runs,
    // so a refused upgrade leaves a database the previous version opens.
    let pending: Vec<String> = Migrator::get_pending_migrations(conn)
        .await?
        .iter()
        .map(|m| m.name().to_owned())
        .collect();
    let has = |name: &str| pending.iter().any(|p| p == name);
    if has("m0026_source_repo_nocase") && !has("m0001_init") {
        m0026_source_repo_nocase::refuse_case_duplicates(conn).await?;
    }
    Migrator::up(conn, None).await
}

use shelf_core::repository::PersistenceError;

/// Translate a driver error into the domain error. Only field names leave
/// this function: driver messages may quote stored values.
pub(crate) fn map_db_err(err: DbErr) -> PersistenceError {
    use sea_orm::SqlErr;

    if matches!(err, DbErr::RecordNotFound(_) | DbErr::RecordNotUpdated) {
        return PersistenceError::NotFound;
    }
    if let Some(SqlErr::UniqueConstraintViolation(detail)) = err.sql_err() {
        log::debug!("unique violation: {detail}");
        return PersistenceError::UniqueViolation(unique_violation_message(&detail).into());
    }
    let message = err.to_string();
    if [
        "deadlock detected",
        "could not serialize access",
        "database is locked",
    ]
    .iter()
    .any(|lost| message.contains(lost))
    {
        log::debug!("lost a write race: {message}");
        return PersistenceError::Conflict("a concurrent change won, reload and retry".into());
    }
    PersistenceError::Db(message)
}

fn unique_violation_message(detail: &str) -> &'static str {
    let lower = detail.to_lowercase();
    if lower.contains("username") {
        "this username is already taken"
    } else if lower.contains("uq_sources_repo") || lower.contains("sources.repo") {
        "this repository is already watched"
    } else {
        "a record with the same value already exists"
    }
}

/// Parse a stored enum string.
pub(crate) fn parse_enum<T>(raw: &str) -> Result<T, PersistenceError>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    raw.parse()
        .map_err(|e: T::Err| PersistenceError::Mapping(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::unique_violation_message;

    #[test]
    fn a_repository_watched_in_another_case_is_already_watched() {
        for detail in [
            "UNIQUE constraint failed: index 'uq_sources_repo_nocase'",
            "duplicate key value violates unique constraint \"uq_sources_repo_nocase\"",
            "UNIQUE constraint failed: sources.forge_id, sources.owner, sources.repo",
        ] {
            assert_eq!(
                unique_violation_message(detail),
                "this repository is already watched"
            );
        }
    }
}
