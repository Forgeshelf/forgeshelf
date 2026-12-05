use sea_orm::entity::prelude::*;

/// An immutable, signed state of a shelf channel. `channel` is a `Channel`, `status` a `SnapshotStatus`.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "snapshots")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub shelf_id: Uuid,
    pub channel: String,
    pub status: String,
    #[sea_orm(column_type = "JsonBinary")]
    pub manifest: Json,
    pub created_at: DateTimeUtc,
    pub published_at: Option<DateTimeUtc>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
