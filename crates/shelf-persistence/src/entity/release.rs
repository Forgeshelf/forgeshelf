use sea_orm::entity::prelude::*;

/// A release published on the forge.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "releases")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub source_id: Uuid,
    pub forge_release_id: String,
    pub tag: String,
    pub name: Option<String>,
    pub prerelease: bool,
    pub published_at: DateTimeUtc,
    pub created_at: DateTimeUtc,
    /// Gone from the forge, kept for the packages Forgeshelf built from it.
    pub removed_at: Option<DateTimeUtc>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
