use sea_orm::entity::prelude::*;

/// A published repository. `format` is a `ShelfFormat`, `visibility` a `Visibility`.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "shelves")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub format: String,
    pub slug: String,
    pub name: String,
    pub visibility: String,
    pub auto_include: bool,
    /// The source a managed shelf publishes alone (`/gh/{owner}/{repo}`).
    pub source_id: Option<Uuid>,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
