use sea_orm::entity::prelude::*;

/// A watched repository and its selection rules. `formats` is a JSON array of `PackageFormat`.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "sources")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub forge_id: Uuid,
    pub owner: String,
    pub repo: String,
    pub enabled: bool,
    pub private: bool,
    /// Whether the forge was asked if the repository is private: at
    /// creation, or once for the sources created before.
    pub visibility_checked: bool,
    /// Made private since the last complete publication of every public
    /// shelf: their indexes may still list it.
    pub republish_pending: bool,
    /// Grows with every mark: a publication clears only the one it read.
    pub republish_generation: i64,
    #[sea_orm(column_type = "JsonBinary")]
    pub formats: Json,
    #[sea_orm(column_type = "JsonBinary")]
    pub architectures: Json,
    #[sea_orm(column_type = "Text")]
    pub include_pattern: Option<String>,
    #[sea_orm(column_type = "Text")]
    pub exclude_pattern: Option<String>,
    pub keep_releases: Option<i32>,
    pub include_prereleases: bool,
    pub poll_interval_secs: i32,
    pub etag: Option<String>,
    pub last_polled_at: Option<DateTimeUtc>,
    #[sea_orm(column_type = "Text")]
    pub last_error: Option<String>,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
