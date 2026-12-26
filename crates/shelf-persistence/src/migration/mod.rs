use sea_orm_migration::prelude::*;

mod m0001_init;
mod m0002_events;
mod m0003_package_index;
mod m0004_signing_keys;
mod m0005_blobs;
mod m0006_package_meta_sha_index;
mod m0007_signing_key_kind;
mod m0008_notification_channels;
mod m0009_environments;
mod m0010_source_shelves;
mod m0011_external_accounts;
mod m0012_group_rules;
mod m0013_new_formats;
mod m0014_api_tokens;
mod m0015_recipes;
mod m0016_package_meta_name_index;
mod m0017_claimed_digests;
mod m0018_private_sources;
mod m0019_source_visibility_check;
mod m0020_source_republish_pending;
mod m0021_rebuild_recipe_packages;
mod m0022_recipe_publish_floor;
mod m0023_cache_proofs;
mod m0024_event_source_index;
mod m0025_user_session_epoch;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m0001_init::Migration),
            Box::new(m0002_events::Migration),
            Box::new(m0003_package_index::Migration),
            Box::new(m0004_signing_keys::Migration),
            Box::new(m0005_blobs::Migration),
            Box::new(m0006_package_meta_sha_index::Migration),
            Box::new(m0007_signing_key_kind::Migration),
            Box::new(m0008_notification_channels::Migration),
            Box::new(m0009_environments::Migration),
            Box::new(m0010_source_shelves::Migration),
            Box::new(m0011_external_accounts::Migration),
            Box::new(m0012_group_rules::Migration),
            Box::new(m0013_new_formats::Migration),
            Box::new(m0014_api_tokens::Migration),
            Box::new(m0015_recipes::Migration),
            Box::new(m0016_package_meta_name_index::Migration),
            Box::new(m0017_claimed_digests::Migration),
            Box::new(m0018_private_sources::Migration),
            Box::new(m0019_source_visibility_check::Migration),
            Box::new(m0020_source_republish_pending::Migration),
            Box::new(m0021_rebuild_recipe_packages::Migration),
            Box::new(m0022_recipe_publish_floor::Migration),
            Box::new(m0023_cache_proofs::Migration),
            Box::new(m0024_event_source_index::Migration),
            Box::new(m0025_user_session_epoch::Migration),
        ]
    }
}
