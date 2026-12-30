//! Storage interfaces implemented by `shelf-persistence`.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::access::{Grant, Object, ShelfAccess, TokenCreator};
use crate::api_token::{ApiToken, NewApiToken};
use crate::cache::{CacheEntry, CacheOrigin};
use crate::environment::{Environment, EnvironmentVersion, NewEnvironmentVersion};
use crate::event::{Event, NewEvent};
use crate::model::{Channel, ForgeKind, GrantLevel, ShelfFormat, Visibility};
use crate::notify::{ChannelInput, NotificationChannel};
use crate::package::{IndexJob, IndexState, MetaKey, ParsedMeta, ParserVersions};
use crate::recipe::{Recipe, SourceRecipe};
use crate::release::{Asset, AssetData, Release, ReleaseData, SyncReport};
use crate::shelf::{Shelf, ShelfInput, SourceShelf};
use crate::signing::{NewSigningKey, SigningKey};
use crate::snapshot::{NewSnapshot, PruneSummary, Snapshot};
use crate::source::{PollRecord, Source, SourceInput};
use crate::task::Task;
use crate::token::{NewReadToken, ReadToken};
use crate::user::{ExternalIdentity, NewExternalUser, NewUser, User, UserUpdate};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PersistenceError {
    #[error("not found")]
    NotFound,
    /// A unique constraint rejected the write; the message names the field.
    #[error("{0}")]
    UniqueViolation(String),
    /// A concurrent write won; reload and retry.
    #[error("{0}")]
    Conflict(String),
    /// The change would leave no active administrator.
    #[error("the last administrator must stay")]
    LastAdmin,
    /// A stored value does not map to the domain (unknown enum, bad JSON).
    #[error("mapping error: {0}")]
    Mapping(String),
    #[error("database error: {0}")]
    Db(String),
}

pub type Result<T> = std::result::Result<T, PersistenceError>;

#[async_trait]
pub trait UserRepository: Send + Sync {
    async fn count_users(&self) -> Result<u64>;
    async fn find_user(&self, id: Uuid) -> Result<Option<User>>;
    async fn find_user_by_username(&self, username: &str) -> Result<Option<User>>;
    async fn create_user(&self, user: NewUser) -> Result<User>;
    /// Every account, by user name.
    async fn list_users(&self) -> Result<Vec<User>>;
    /// `NotFound` if the user is gone. Disabling keeps the first date.
    /// A new password, disabling or enabling ends the account's sessions.
    /// `LastAdmin` when no other active administrator would be left,
    /// checked in the same transaction.
    async fn update_user(&self, id: Uuid, update: UserUpdate, at: DateTime<Utc>) -> Result<User>;
    /// Bumps the session epoch: every session issued so far is void.
    /// `NotFound` if the user is gone.
    async fn end_sessions(&self, id: Uuid) -> Result<()>;
    /// The account linked to this external identity.
    async fn find_user_by_external(&self, identity: &ExternalIdentity) -> Result<Option<User>>;
    /// An account without password, linked to `identity`; `UniqueViolation`
    /// when the user name or the identity is taken.
    async fn create_external_user(&self, user: NewExternalUser) -> Result<User>;
    /// Links an existing account to an external identity (`None` unlinks),
    /// which ends its sessions; `UniqueViolation` when another account has
    /// it.
    /// With `clear_password`, a link also removes the local password, which
    /// someone else may know: the provider's rules may promote the account.
    async fn link_external_identity(
        &self,
        user_id: Uuid,
        identity: Option<ExternalIdentity>,
        clear_password: bool,
    ) -> Result<User>;
}

/// Everything the permission layer loads into casbin.
#[async_trait]
pub trait AccessRepository: Send + Sync {
    async fn list_grants(&self) -> Result<Vec<Grant>>;
    async fn list_shelf_access(&self) -> Result<Vec<ShelfAccess>>;
    /// The account behind each read token not revoked.
    async fn list_token_creators(&self) -> Result<Vec<TokenCreator>>;
    /// Replace every grant of `user` with `grants`, in one transaction.
    /// Reload the permissions afterwards.
    async fn replace_user_grants(
        &self,
        user: Uuid,
        grants: Vec<(Object, GrantLevel)>,
        by: Uuid,
    ) -> Result<()>;
}

#[async_trait]
pub trait SourceRepository: Send + Sync {
    /// Id of the configured forge of `kind` (seeded by the migrations).
    async fn forge_id(&self, kind: ForgeKind) -> Result<Uuid>;
    async fn list_sources(&self) -> Result<Vec<Source>>;
    async fn find_source(&self, id: Uuid) -> Result<Option<Source>>;
    /// `UniqueViolation` when the repository is already watched on this forge.
    async fn create_source(&self, forge_id: Uuid, input: SourceInput) -> Result<Source>;
    /// Replace the editable fields; `NotFound` if the source is gone.
    async fn update_source(&self, id: Uuid, input: SourceInput) -> Result<Source>;
    /// `NotFound` if the source is gone.
    async fn delete_source(&self, id: Uuid) -> Result<()>;
    /// Store the outcome of a poll of `source` made at `at`. `Unchanged`
    /// and `Changed` clear the last error; `Failed` keeps the ETag. Nothing
    /// is stored once the source points at another repository than the one
    /// polled.
    async fn record_poll(
        &self,
        source: &Source,
        at: DateTime<Utc>,
        record: PollRecord,
    ) -> Result<()>;
}

/// A configured forge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeInfo {
    pub id: Uuid,
    pub kind: ForgeKind,
    /// `GitHub`, `codeberg`…: how sources and the API name it.
    pub name: String,
    /// API root, e.g. `https://api.github.com`.
    pub base_url: String,
}

impl ForgeInfo {
    /// Where repositories are browsed: `{web_url}/{owner}/{repo}`.
    pub fn web_url(&self) -> String {
        web_url(&self.base_url)
    }
}

/// The web address of a forge from its API root.
pub fn web_url(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base == "https://api.github.com" {
        return "https://github.com".to_owned();
    }
    base.strip_suffix("/api/v3").unwrap_or(base).to_owned()
}

#[async_trait]
pub trait ForgeRepository: Send + Sync {
    async fn find_forge(&self, kind: ForgeKind) -> Result<ForgeInfo>;
    /// Every forge known to the database.
    async fn list_forges(&self) -> Result<Vec<ForgeInfo>>;
    /// The forge named `name` (case ignored), created or updated to `kind`
    /// and `base_url`.
    async fn upsert_forge(&self, kind: ForgeKind, name: &str, base_url: &str) -> Result<ForgeInfo>;
}

#[async_trait]
pub trait ReleaseRepository: Send + Sync {
    /// Make the stored releases of `source_id` match `releases` (the full
    /// list fetched from the forge), in one transaction: insert new ones,
    /// update changed ones, mark the others removed (hidden, assets kept).
    async fn sync_releases(
        &self,
        source_id: Uuid,
        releases: Vec<ReleaseData>,
    ) -> Result<SyncReport>;
    /// `sync_releases` of a list fetched from `source`'s repository: `None`,
    /// and nothing stored, once the source points at another one.
    async fn sync_polled_releases(
        &self,
        source: &Source,
        releases: Vec<ReleaseData>,
    ) -> Result<Option<SyncReport>>;
    /// Stored releases of a source with their assets, newest first. Built
    /// packages appear only for the current revision of the source's
    /// recipe.
    async fn list_releases(&self, source_id: Uuid) -> Result<Vec<Release>>;
    /// A stored package asset with these bytes published by one of
    /// `sources`, with the id of its source: one of a release still on the
    /// forge first, then one whose digest the forge computed, then the
    /// oldest.
    async fn find_asset_by_sha256(
        &self,
        format: crate::model::PackageFormat,
        sha256: &str,
        sources: &[Uuid],
    ) -> Result<Option<(crate::release::Asset, Uuid)>>;
    /// `find_asset_by_sha256` among the releases of the repository each
    /// source watches now: none a move left behind.
    async fn find_current_asset_by_sha256(
        &self,
        format: crate::model::PackageFormat,
        sha256: &str,
        sources: &[Uuid],
    ) -> Result<Option<(crate::release::Asset, Uuid)>>;
    /// Name and source of every asset with one of these hashes: those of
    /// removed releases first, then live ones, oldest first in each (the
    /// last of a hash is the one to show).
    async fn asset_origins(&self, sha256s: &[String]) -> Result<Vec<crate::release::AssetOrigin>>;
    /// Delete the forge assets of releases removed before `removed_before`
    /// whose SHA-256 is not in `listed`, or that a live release of the same
    /// source also holds, then those releases left without assets. Built
    /// packages are the builder's. Returns the number of assets deleted.
    async fn prune_removed_assets(
        &self,
        listed: &std::collections::HashSet<String>,
        removed_before: chrono::DateTime<chrono::Utc>,
    ) -> Result<u64>;
}

/// The release that first built a version of a source's package: no other
/// release publishes a package under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionClaim {
    pub format: crate::model::PackageFormat,
    pub architecture: String,
    /// As [`crate::recipe::format_version`] gives it.
    pub version: String,
    pub revision: u32,
    pub release_id: Uuid,
    /// The built package holding the version.
    pub asset_id: Uuid,
    pub tag: String,
}

/// A package built from a recipe, with where it belongs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltAsset {
    pub source_id: Uuid,
    pub release_id: Uuid,
    pub asset: Asset,
}

#[async_trait]
pub trait RecipeRepository: Send + Sync {
    /// The recipe of a source, if it has one.
    async fn find_recipe(&self, source_id: Uuid) -> Result<Option<SourceRecipe>>;
    /// When the recipe of a source last changed, if it has one, without
    /// reading the recipe itself.
    async fn recipe_updated_at(&self, source_id: Uuid) -> Result<Option<DateTime<Utc>>>;
    /// Every recipe.
    async fn list_recipes(&self) -> Result<Vec<SourceRecipe>>;
    /// Create or replace the recipe of a source. A change raises its
    /// revision and forgets the source's ETag, so the next poll fetches
    /// every release again and keeps the assets the recipe now wants.
    async fn set_recipe(&self, source_id: Uuid, recipe: Recipe) -> Result<SourceRecipe>;
    /// Remove the recipe of a source; false when it had none. Its packages
    /// stop being published; the janitor deletes them once no kept
    /// snapshot lists them.
    async fn delete_recipe(&self, source_id: Uuid) -> Result<bool>;
    /// Store a package built for a release. `asset.forge_asset_id` comes
    /// from [`crate::recipe::built_asset_id`]: synchronizations with the
    /// forge leave it alone.
    async fn record_built_asset(&self, release_id: Uuid, asset: AssetData) -> Result<Asset>;
    /// Every built package, whatever its revision.
    async fn list_built_assets(&self) -> Result<Vec<BuiltAsset>>;
    /// The versions the source's built packages hold, removed releases
    /// included, with the release that built each first.
    async fn version_claims(&self, source_id: Uuid) -> Result<Vec<VersionClaim>>;
    /// Forget a built package (its stored file is the caller's to delete).
    async fn delete_built_asset(&self, asset_id: Uuid) -> Result<()>;
    /// The other sources (id, `owner/repo`) publishing a Debian or RPM
    /// package named `name`, as their indexed headers say.
    async fn sources_publishing(&self, name: &str, except: Uuid) -> Result<Vec<(Uuid, String)>>;
    /// The revision `recipe` would get if set on the source now.
    async fn next_revision(&self, source_id: Uuid, recipe: &Recipe) -> Result<u32>;
}

#[async_trait]
pub trait EventRepository: Send + Sync {
    /// Store events in order and return them with their ids and dates.
    async fn record_events(&self, events: Vec<NewEvent>) -> Result<Vec<Event>>;
    /// `record_events` of news polled from `source`'s repository: none is
    /// stored once the source points at another one.
    async fn record_polled_events(
        &self,
        source: &Source,
        events: Vec<NewEvent>,
    ) -> Result<Vec<Event>>;
    /// The `limit` most recent events, newest first; with `sources`, only
    /// the events of those sources.
    async fn list_events(&self, limit: u64, sources: Option<&[Uuid]>) -> Result<Vec<Event>>;
    /// How many events of `kind` were recorded since `since`; with
    /// `sources`, only those of these sources.
    async fn count_events_since(
        &self,
        kind: &str,
        since: DateTime<Utc>,
        sources: Option<&[Uuid]>,
    ) -> Result<u64>;
    /// Delete the events recorded before `before`; returns how many.
    async fn prune_events(&self, before: DateTime<Utc>) -> Result<u64>;
}

#[async_trait]
pub trait PackageMetaRepository: Send + Sync {
    /// Headers to parse, at most `limit`: one per key, for the package
    /// assets of enabled sources that have no entry for the current parser
    /// version, or a failed one whose retry time has come.
    async fn pending_index_jobs(
        &self,
        versions: &ParserVersions,
        now: DateTime<Utc>,
        limit: u64,
    ) -> Result<Vec<IndexJob>>;
    /// Store a parsed header, replacing a previous failure.
    async fn store_package_meta(&self, key: &MetaKey, meta: ParsedMeta) -> Result<()>;
    /// `store_package_meta` of a header read for `job`: dropped, `false`,
    /// once its source points at another repository than the job's.
    async fn store_indexed_meta(&self, job: &IndexJob, meta: ParsedMeta) -> Result<bool>;
    /// Record a failed attempt. `transient`: retry later with a growing
    /// delay, up to `MAX_INDEX_ATTEMPTS`; otherwise (or past that) never
    /// retry with this parser version.
    async fn record_index_failure(
        &self,
        key: &MetaKey,
        error: &str,
        transient: bool,
        now: DateTime<Utc>,
    ) -> Result<()>;
    /// The full parser output (JSON) of an indexed header.
    async fn package_meta(&self, key: &MetaKey) -> Result<Option<String>>;
    /// Indexing state of each key; keys without an entry are `Pending`.
    async fn index_states(&self, keys: &[MetaKey]) -> Result<Vec<IndexState>>;
    /// Delete the entries last written before `before` that nothing needs
    /// any more: from a parser version other than the current one of their
    /// format, or for bytes no asset has. Returns how many.
    async fn prune_package_meta(
        &self,
        versions: &ParserVersions,
        before: DateTime<Utc>,
    ) -> Result<u64>;
}

#[async_trait]
pub trait SigningKeyRepository: Send + Sync {
    /// The key signing every shelf without its own key.
    async fn instance_signing_key(&self) -> Result<Option<SigningKey>>;
    /// Replace the instance key.
    async fn save_instance_signing_key(&self, key: NewSigningKey) -> Result<SigningKey>;
    /// The key signing F-Droid indexes (JAR signatures).
    async fn instance_jar_signing_key(&self) -> Result<Option<SigningKey>>;
    /// Replace the F-Droid signing key.
    async fn save_instance_jar_signing_key(&self, key: NewSigningKey) -> Result<SigningKey>;
    /// The key of a shelf that signs with its own (OpenPGP for apt and rpm,
    /// JAR for F-Droid).
    async fn shelf_signing_key(&self, shelf_id: Uuid) -> Result<Option<SigningKey>>;
    /// Gives a shelf its own key (`kind`: `openpgp` or `jar`), replacing
    /// the previous one.
    async fn save_shelf_signing_key(
        &self,
        shelf_id: Uuid,
        kind: &str,
        key: NewSigningKey,
    ) -> Result<SigningKey>;
    /// Back to the instance key; `NotFound` if the shelf had none of its own.
    async fn delete_shelf_signing_key(&self, shelf_id: Uuid) -> Result<()>;
}

#[async_trait]
pub trait ShelfRepository: Send + Sync {
    /// Every shelf, by format then slug.
    async fn list_shelves(&self) -> Result<Vec<Shelf>>;
    async fn find_shelf(&self, format: ShelfFormat, slug: &str) -> Result<Option<Shelf>>;
    /// Sources listed explicitly for a shelf without `auto_include`.
    async fn shelf_source_ids(&self, shelf_id: Uuid) -> Result<Vec<Uuid>>;
    /// `NotFound` if the shelf is gone. Reload the permissions afterwards.
    async fn set_shelf_visibility(&self, shelf_id: Uuid, visibility: Visibility) -> Result<Shelf>;
    /// `UniqueViolation` when the format has a shelf with this slug.
    async fn create_shelf(
        &self,
        format: ShelfFormat,
        slug: &str,
        input: ShelfInput,
    ) -> Result<Shelf>;
    /// Replaces the editable fields and the source list; `NotFound` if gone.
    async fn update_shelf(&self, shelf_id: Uuid, input: ShelfInput) -> Result<Shelf>;
    /// Deletes the shelf with its sources list, snapshots, environments,
    /// signing key and grants; `NotFound` if gone. Reload the permissions
    /// afterwards.
    async fn delete_shelf(&self, shelf_id: Uuid) -> Result<()>;
    /// Makes the managed per-source shelves match `wanted`: creates the
    /// missing ones (with `visibility`), deletes those no longer wanted.
    /// Returns how many were created and deleted.
    async fn sync_source_shelves(
        &self,
        wanted: &[SourceShelf],
        visibility: &(dyn Fn(ShelfFormat) -> Visibility + Send + Sync),
    ) -> Result<(usize, usize)>;
}

#[async_trait]
pub trait SnapshotRepository: Send + Sync {
    /// The last published snapshot of a shelf channel.
    async fn current_snapshot(&self, shelf_id: Uuid, channel: Channel) -> Result<Option<Snapshot>>;
    /// Store the blobs (each once) and the snapshot in one transaction:
    /// clients switch from the previous snapshot to this one atomically.
    async fn publish_snapshot(&self, snapshot: NewSnapshot) -> Result<Snapshot>;
    /// Replace the files of a snapshot, signed again at `signed_at` (a new
    /// `Valid-Until`), storing the blobs (each once); `NotFound` if gone.
    async fn resign_snapshot(
        &self,
        snapshot_id: Uuid,
        files: Vec<(String, Vec<u8>)>,
        signed_at: DateTime<Utc>,
        valid_until: Option<DateTime<Utc>>,
    ) -> Result<()>;
    /// A blob by SHA-256.
    async fn blob(&self, sha256: &str) -> Result<Option<Vec<u8>>>;
    /// Whether one of the `recent` last snapshots of this shelf channel lists
    /// the blob: old `by-hash` paths keep working after a switch, without
    /// exposing another shelf's files.
    async fn recently_published(
        &self,
        shelf_id: Uuid,
        channel: Channel,
        sha256: &str,
        recent: u64,
    ) -> Result<bool>;
    /// Delete the published snapshots of each shelf channel but the `keep`
    /// last ones, then the blobs no remaining snapshot lists.
    async fn prune_snapshots(&self, keep: u64) -> Result<PruneSummary>;
    /// Path and blob SHA-256 of the files whose path ends with one of
    /// `suffixes` (each blob once) in every stored snapshot and environment
    /// version, of `shelf` only when set: what a client can still be
    /// served, a rollback included.
    async fn listed_files(
        &self,
        shelf: Option<Uuid>,
        suffixes: &[&str],
    ) -> Result<Vec<(String, String)>>;
}

#[async_trait]
pub trait ReadTokenRepository: Send + Sync {
    /// Store a token with its read grant (the whole instance until
    /// per-shelf tokens). Reload the permissions afterwards.
    async fn create_read_token(&self, token: NewReadToken) -> Result<ReadToken>;
    /// Every token, newest first, revoked ones included.
    async fn list_read_tokens(&self) -> Result<Vec<ReadToken>>;
    /// Mark revoked and drop its grants; `NotFound` if unknown. Reload the
    /// permissions afterwards.
    async fn revoke_read_token(&self, id: Uuid, at: DateTime<Utc>) -> Result<ReadToken>;
    async fn find_read_token_by_hash(&self, token_hash: &str) -> Result<Option<ReadToken>>;
    async fn touch_read_token(&self, id: Uuid, at: DateTime<Utc>) -> Result<()>;
    /// The shelves each token is limited to, by token id; tokens that read
    /// every shelf are absent.
    async fn read_token_shelves(&self) -> Result<std::collections::HashMap<Uuid, Vec<Uuid>>>;
}

#[async_trait]
pub trait ApiTokenRepository: Send + Sync {
    /// Store a token with its scope.
    async fn create_api_token(&self, token: NewApiToken) -> Result<ApiToken>;
    /// Tokens created by `created_by`, or every token with `None`; newest
    /// first, revoked ones included.
    async fn list_api_tokens(&self, created_by: Option<Uuid>) -> Result<Vec<ApiToken>>;
    async fn find_api_token(&self, id: Uuid) -> Result<Option<ApiToken>>;
    async fn find_api_token_by_hash(&self, token_hash: &str) -> Result<Option<ApiToken>>;
    /// Mark revoked; keeps the first date. `NotFound` if unknown.
    async fn revoke_api_token(&self, id: Uuid, at: DateTime<Utc>) -> Result<ApiToken>;
    async fn touch_api_token(&self, id: Uuid, at: DateTime<Utc>) -> Result<()>;
}

#[async_trait]
pub trait CacheRepository: Send + Sync {
    async fn find_cache_entry(&self, sha256: &str) -> Result<Option<CacheEntry>>;
    /// The entry of `sha256`, if `origin` verified it, dated from when it
    /// did: another origin's date is never revealed.
    async fn find_proven_cache_entry(
        &self,
        sha256: &str,
        origin: &CacheOrigin,
    ) -> Result<Option<CacheEntry>>;
    /// Every entry, least recently used first.
    async fn list_cache_entries(&self) -> Result<Vec<CacheEntry>>;
    /// The entries no origin verified, least recently used first.
    async fn list_unproven_cache_entries(&self) -> Result<Vec<CacheEntry>>;
    /// The origins that verified each of `sha256s`.
    async fn list_cache_proofs(&self, sha256s: &[String]) -> Result<Vec<(String, CacheOrigin)>>;
    /// Record a file `origin` downloaded and verified, unless a file with
    /// the same hash is recorded already, and that `origin` verified it:
    /// returns the recorded entry.
    async fn commit_cache_entry(
        &self,
        sha256: &str,
        size: u64,
        storage_key: &str,
        origin: &CacheOrigin,
        at: DateTime<Utc>,
    ) -> Result<CacheEntry>;
    /// Records that `origin` verified the file of the entry of `sha256`,
    /// if there is one; whether there was.
    async fn add_cache_proof(
        &self,
        sha256: &str,
        origin: &CacheOrigin,
        at: DateTime<Utc>,
    ) -> Result<bool>;
    /// A request served from the cache, from the blob `storage_key`; false
    /// when the entry is gone or names another blob (replaced meanwhile).
    async fn record_cache_hit(
        &self,
        sha256: &str,
        storage_key: &str,
        at: DateTime<Utc>,
    ) -> Result<bool>;
    /// Forgets the entry of `sha256` if it still points at `storage_key`
    /// (it may have been replaced meanwhile), and its proofs; whether it did.
    async fn delete_cache_entry(&self, sha256: &str, storage_key: &str) -> Result<bool>;
    /// Same, only while it has served no request since it counted
    /// `hit_count`: a file a request is about to read stays.
    async fn evict_cache_entry(
        &self,
        sha256: &str,
        storage_key: &str,
        hit_count: u64,
    ) -> Result<bool>;
    /// Same as `delete_cache_entry`, only while no origin verified it.
    async fn delete_unproven_cache_entry(&self, sha256: &str, storage_key: &str) -> Result<bool>;
    /// Forgets the proofs of the origins no source watches any more.
    async fn prune_cache_proofs(&self) -> Result<u64>;
}

#[async_trait]
pub trait TaskRepository: Send + Sync {
    /// Store a finished task with its logs.
    async fn save_task(&self, task: &Task) -> Result<()>;
    /// The `limit` most recent tasks, newest first, logs included.
    async fn list_tasks(&self, limit: u64) -> Result<Vec<Task>>;
    async fn find_task(&self, id: Uuid) -> Result<Option<Task>>;
    /// Delete the tasks started before `before`; returns how many.
    async fn prune_tasks(&self, before: DateTime<Utc>) -> Result<u64>;
}

#[async_trait]
pub trait NotificationRepository: Send + Sync {
    /// Every channel, by name.
    async fn list_channels(&self) -> Result<Vec<NotificationChannel>>;
    async fn find_channel(&self, id: Uuid) -> Result<Option<NotificationChannel>>;
    async fn create_channel(&self, input: ChannelInput) -> Result<NotificationChannel>;
    /// `NotFound` if the channel is gone.
    async fn update_channel(&self, id: Uuid, input: ChannelInput) -> Result<NotificationChannel>;
    /// `NotFound` if the channel is gone.
    async fn delete_channel(&self, id: Uuid) -> Result<()>;
    /// The outcome of a delivery: `error` None for a success. Ignored when
    /// the channel already holds one recorded later (deliveries finish in
    /// any order).
    async fn record_delivery(
        &self,
        id: Uuid,
        at: DateTime<Utc>,
        error: Option<String>,
    ) -> Result<()>;
}

#[async_trait]
pub trait EnvironmentRepository: Send + Sync {
    /// Environments of a shelf, by name.
    async fn list_environments(&self, shelf_id: Uuid) -> Result<Vec<Environment>>;
    async fn find_environment(&self, id: Uuid) -> Result<Option<Environment>>;
    async fn find_environment_by_name(
        &self,
        shelf_id: Uuid,
        name: &str,
    ) -> Result<Option<Environment>>;
    /// `UniqueViolation` when the shelf has one with this name.
    async fn create_environment(
        &self,
        shelf_id: Uuid,
        name: &str,
        channel: Channel,
    ) -> Result<Environment>;
    /// `NotFound` if gone; its versions go with it.
    async fn delete_environment(&self, id: Uuid) -> Result<()>;
    /// Store the blobs (each once) and the version in one transaction.
    async fn promote_environment(
        &self,
        version: NewEnvironmentVersion,
    ) -> Result<EnvironmentVersion>;
    /// Replace the files of a version, signed again at `signed_at` (a new
    /// `Valid-Until`), storing the blobs (each once); `NotFound` if gone.
    async fn resign_environment_version(
        &self,
        version_id: Uuid,
        files: Vec<(String, Vec<u8>)>,
        signed_at: DateTime<Utc>,
        valid_until: Option<DateTime<Utc>>,
    ) -> Result<()>;
    /// The `limit` latest versions, newest first; the first is current.
    async fn environment_versions(
        &self,
        environment_id: Uuid,
        limit: u64,
    ) -> Result<Vec<EnvironmentVersion>>;
    /// Whether one of the `recent` latest versions lists the blob: older
    /// `by-hash` paths keep working after a promotion.
    async fn environment_recently_listed(
        &self,
        environment_id: Uuid,
        sha256: &str,
        recent: u64,
    ) -> Result<bool>;
}
