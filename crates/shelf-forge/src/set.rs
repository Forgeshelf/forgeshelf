//! The configured forges, by id. An asset is read through the forge of its
//! source, whatever its URL names: that forge decides whether its
//! credentials go with it.

use std::sync::Arc;

use async_trait::async_trait;
use shelf_core::model::ForgeKind;
use shelf_core::range::{RangeError, RangeReader};
use uuid::Uuid;

use crate::types::{Download, Forge, ForgeError, ReleaseList, RepoRef, RepoSummary, SourceOrigin};

/// A configured forge.
#[derive(Clone)]
pub struct ForgeEntry {
    pub id: Uuid,
    /// `github`, `codeberg`…
    pub name: String,
    pub client: Arc<dyn Forge>,
}

pub struct ForgeSet {
    /// The first is the default (GitHub).
    entries: Vec<ForgeEntry>,
}

impl ForgeSet {
    pub fn new(entries: Vec<ForgeEntry>) -> Result<Self, ForgeError> {
        assert!(!entries.is_empty(), "at least one forge");
        Ok(Self { entries })
    }

    /// One forge, for tests and single-forge setups.
    pub fn single(id: Uuid, name: &str, client: Arc<dyn Forge>) -> Self {
        Self::new(vec![ForgeEntry {
            id,
            name: name.to_owned(),
            client,
        }])
        .expect("one forge")
    }

    pub fn entries(&self) -> &[ForgeEntry] {
        &self.entries
    }

    pub fn get(&self, id: Uuid) -> Option<&ForgeEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn by_name(&self, name: &str) -> Option<&ForgeEntry> {
        self.entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
    }

    fn default_forge(&self) -> &dyn Forge {
        self.entries[0].client.as_ref()
    }
}

/// A source whose forge is not configured (any more): nothing to read.
struct NoForge;

#[async_trait]
impl RangeReader for NoForge {
    async fn read_at(&self, _offset: u64, _len: u64) -> Result<Vec<u8>, RangeError> {
        Err(RangeError::NotFound)
    }
}

/// Downloads and ranged reads go to the forge of the asset's source;
/// listing, search and attestations go to the default forge: use `get`
/// for another one.
#[async_trait]
impl Forge for ForgeSet {
    fn kind(&self) -> ForgeKind {
        self.default_forge().kind()
    }

    fn serves(&self, url: &str) -> bool {
        self.entries.iter().any(|e| e.client.serves(url))
    }

    async fn list_releases(
        &self,
        repo: &RepoRef,
        etag: Option<&str>,
        max_releases: usize,
    ) -> Result<ReleaseList, ForgeError> {
        self.default_forge()
            .list_releases(repo, etag, max_releases)
            .await
    }

    fn range_reader(&self, origin: &SourceOrigin, download_url: &str) -> Box<dyn RangeReader> {
        match self.get(origin.forge_id) {
            Some(entry) => entry.client.range_reader(origin, download_url),
            None => Box::new(NoForge),
        }
    }

    async fn download(
        &self,
        origin: &SourceOrigin,
        download_url: &str,
    ) -> Result<Download, ForgeError> {
        match self.get(origin.forge_id) {
            Some(entry) => entry.client.download(origin, download_url).await,
            None => Err(ForgeError::NotFound),
        }
    }

    async fn search_repositories(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<RepoSummary>, ForgeError> {
        self.default_forge().search_repositories(query, limit).await
    }

    /// Unknown: a repository reference does not say which forge it is on;
    /// ask `get(forge_id)` instead.
    async fn is_private(&self, _repo: &RepoRef) -> Result<Option<bool>, ForgeError> {
        Ok(None)
    }

    /// GitHub's, the default forge: the only one with attestations.
    async fn attestations(&self, repo: &RepoRef, sha256: &str) -> Result<Vec<Vec<u8>>, ForgeError> {
        self.default_forge().attestations(repo, sha256).await
    }
}
