use sea_orm::entity::prelude::*;

/// The recipe of a source, as JSON, with its revision.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "recipes")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub source_id: Uuid,
    #[sea_orm(column_type = "JsonBinary")]
    pub recipe: Json,
    pub revision: i32,
    /// Built packages of older revisions are never published: those of a
    /// recipe replaced while it broke a rule set since it was stored.
    pub published_from: i32,
    pub updated_at: DateTimeUtc,
    /// Removed; kept for its revision.
    pub deleted_at: Option<DateTimeUtc>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
