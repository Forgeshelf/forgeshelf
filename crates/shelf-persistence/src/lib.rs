//! Persistence: sea-orm entities, migrations and repository
//! implementations for SQLite and PostgreSQL.

mod api_tokens;
mod cache_entries;
pub mod db;
pub mod entity;
mod environments;
mod group_rules;
pub mod migration;
mod notifications;
mod package_index;
mod read_tokens;
mod recipes;
mod repository;
pub mod secrets;
mod shelves;
mod signing_keys;
mod snapshots;
mod tasks;

pub use db::{connect, run_migrations};
pub use migration::Migrator;
pub use notifications::{ChannelSealing, UnreadableChannel};
pub use repository::{
    ExpectedSource, PrivacySwitch, RepublishMark, SOURCE_CHANGED, SeaOrmRepository,
};
pub use sea_orm::DatabaseConnection;
pub use snapshots::BLOB_LOCK;
