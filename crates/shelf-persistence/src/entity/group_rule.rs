use sea_orm::entity::prelude::*;

/// A rule from a provider's group to the `admin` role or to a grant.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "group_rules")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub provider: String,
    pub group_name: String,
    pub role: Option<String>,
    pub object_kind: Option<String>,
    pub object_id: Option<Uuid>,
    pub level: Option<String>,
    pub created_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
