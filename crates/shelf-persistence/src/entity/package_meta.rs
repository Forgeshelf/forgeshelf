use sea_orm::entity::prelude::*;

/// Indexing record of a package header, keyed by format, parser version and
/// asset SHA-256: the parsed header, or the last failure.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "package_meta")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub format: String,
    #[sea_orm(primary_key, auto_increment = false)]
    pub parser_version: i32,
    #[sea_orm(primary_key, auto_increment = false)]
    pub sha256: String,
    /// The source a claimed digest belongs to, empty for a forge's digest.
    #[sea_orm(primary_key, auto_increment = false)]
    pub scope: String,
    /// `indexed` or `failed`.
    pub status: String,
    pub package_name: Option<String>,
    pub package_version: Option<String>,
    pub package_arch: Option<String>,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub data: Option<Json>,
    #[sea_orm(column_type = "Text", nullable)]
    pub error: Option<String>,
    pub attempts: i32,
    pub retry_at: Option<DateTimeUtc>,
    pub updated_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
