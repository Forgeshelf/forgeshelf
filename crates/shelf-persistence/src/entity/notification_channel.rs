use sea_orm::entity::prelude::*;

/// A notification channel. `target` is a `NotifyTarget` as JSON,
/// `source_ids` a JSON array of source ids (empty: every source).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "notification_channels")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub name: String,
    #[sea_orm(column_type = "JsonBinary")]
    pub target: Json,
    pub enabled: bool,
    pub include_prereleases: bool,
    #[sea_orm(column_type = "JsonBinary")]
    pub source_ids: Json,
    pub created_at: DateTimeUtc,
    pub last_sent_at: Option<DateTimeUtc>,
    #[sea_orm(column_type = "Text")]
    pub last_error: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
