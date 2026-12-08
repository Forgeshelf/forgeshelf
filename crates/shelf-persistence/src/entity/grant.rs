use sea_orm::entity::prelude::*;

/// A permission grant, mirrored into casbin. Kinds and level are `SubjectKind`, `ObjectKind` and `GrantLevel`; ids are the nil UUID for `anonymous` and `instance`.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "grants")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub subject_kind: String,
    pub subject_id: Uuid,
    pub object_kind: String,
    pub object_id: Uuid,
    pub level: String,
    pub created_by: Option<Uuid>,
    /// `local` for grants given by hand, else the provider that gave them.
    pub origin: String,
    pub created_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
