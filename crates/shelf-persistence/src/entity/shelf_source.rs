use sea_orm::entity::prelude::*;

/// Explicit source membership of a shelf (when `auto_include` is off).
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "shelf_sources")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub shelf_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    pub source_id: Uuid,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
