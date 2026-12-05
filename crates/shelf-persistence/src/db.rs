use sea_orm::{ConnectOptions, Database, DatabaseConnection, DbErr};
use sea_orm_migration::MigratorTrait;

use crate::migration::Migrator;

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
    Migrator::up(conn, None).await
}
