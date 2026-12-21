//! The configured forges, by id, and the routing of downloads: an asset
//! URL goes to the forge serving its origin, with that forge's credentials;
//! a URL no forge serves is downloaded anonymously.

use std::sync::Arc;

use async_trait::async_trait;
use shelf_core::model::ForgeKind;
use shelf_core::range::RangeReader;
use uuid::Uuid;

use crate::anonymous::Anonymous;
use crate::types::{Download, Forge, ForgeError, ReleaseList, RepoRef, RepoSummary};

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
    anonymous: Anonymous,
}

impl ForgeSet {
    pub fn new(entries: Vec<ForgeEntry>) -> Result<Self, ForgeError> {
        assert!(!entries.is_empty(), "at least one forge");
        Ok(Self {
            entries,
            anonymous: Anonymous::new()?,
        })
    }

    /// One forge, for tests and single-forge setups.
    pub fn single(id: Uuid, name: &str, client: Arc<dyn Forge>) -> Self {
        Self::new(vec![ForgeEntry {
            id,
            name: name.to_owned(),
            client,
        }])
        .expect("anonymous client")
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

    /// The forge serving `url`: the first claiming its origin, else the
    /// default one when it does, else none (anonymous).
    fn route(&self, url: &str) -> &dyn Forge {
        self.entries
            .iter()
            .find(|e| e.client.serves(url))
            .map_or(&self.anonymous as &dyn Forge, |e| e.client.as_ref())
    }
}

/// Downloads and ranged reads are routed by URL; listing, search and
/// attestations go to the default forge: use `get` for another one.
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

    fn range_reader(&self, download_url: &str) -> Box<dyn RangeReader> {
        self.route(download_url).range_reader(download_url)
    }

    async fn download(&self, download_url: &str) -> Result<Download, ForgeError> {
        self.route(download_url).download(download_url).await
    }

    async fn search_repositories(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<RepoSummary>, ForgeError> {
        self.default_forge().search_repositories(query, limit).await
    }

    /// GitHub's, the default forge: the only one with attestations.
    async fn attestations(&self, repo: &RepoRef, sha256: &str) -> Result<Vec<Vec<u8>>, ForgeError> {
        self.default_forge().attestations(repo, sha256).await
    }
}
