use sea_orm::entity::prelude::*;

/// A file attached to a release. `format` is a `PackageFormat`, or None when unsupported.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "assets")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub release_id: Uuid,
    pub forge_asset_id: String,
    pub name: String,
    pub size: i64,
    pub sha256: Option<String>,
    /// The digest comes from a checksum file, not from the forge.
    pub sha256_claimed: bool,
    #[sea_orm(column_type = "Text")]
    pub download_url: String,
    pub content_type: Option<String>,
    pub format: Option<String>,
    pub created_at: DateTimeUtc,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
