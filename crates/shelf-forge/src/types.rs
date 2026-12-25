use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use futures_util::stream::BoxStream;
use shelf_core::model::ForgeKind;
use shelf_core::range::RangeReader;
use uuid::Uuid;

/// `owner/repo` on a forge.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoRef {
    pub owner: String,
    pub repo: String,
}

impl RepoRef {
    pub fn new(owner: impl Into<String>, repo: impl Into<String>) -> Self {
        Self {
            owner: owner.into(),
            repo: repo.into(),
        }
    }
}

impl std::fmt::Display for RepoRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.owner, self.repo)
    }
}

/// The source an asset belongs to: its forge and repository. Credentials
/// only ever go with the files of that repository.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceOrigin {
    pub forge_id: Uuid,
    pub repo: RepoRef,
}

impl SourceOrigin {
    pub fn new(forge_id: Uuid, owner: impl Into<String>, repo: impl Into<String>) -> Self {
        Self {
            forge_id,
            repo: RepoRef::new(owner, repo),
        }
    }
}

impl From<&shelf_core::source::Source> for SourceOrigin {
    fn from(source: &shelf_core::source::Source) -> Self {
        Self {
            forge_id: source.forge_id,
            repo: RepoRef::new(&source.owner, &source.repo),
        }
    }
}

impl From<&SourceOrigin> for shelf_core::cache::CacheOrigin {
    fn from(origin: &SourceOrigin) -> Self {
        Self {
            forge_id: origin.forge_id,
            owner: origin.repo.owner.clone(),
            repo: origin.repo.repo.clone(),
        }
    }
}

/// A published release. Drafts are never returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeRelease {
    /// Forge-side id, stable across tag renames.
    pub id: String,
    pub tag: String,
    pub name: Option<String>,
    pub prerelease: bool,
    pub published_at: DateTime<Utc>,
    pub assets: Vec<ForgeAsset>,
    /// The release's web page, when the forge gives it.
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeAsset {
    pub id: String,
    pub name: String,
    pub size: u64,
    /// Lowercase hex SHA-256 when the forge publishes it.
    pub sha256: Option<String>,
    /// The SHA-256 comes from a checksum file of the release, not from
    /// the forge: only its publisher vouches for it.
    pub sha256_claimed: bool,
    /// Public download URL (may redirect to a CDN).
    pub download_url: String,
    pub content_type: Option<String>,
}

/// A repository found by `Forge::search_repositories`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoSummary {
    pub owner: String,
    pub repo: String,
    pub description: Option<String>,
    pub stars: u64,
    pub private: bool,
}

/// Result of a conditional request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Changed<T> {
    /// The forge answered 304 to `If-None-Match`: nothing changed.
    NotModified,
    Modified {
        value: T,
        /// Send back on the next request.
        etag: Option<String>,
    },
}

/// API quota reported by the forge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit {
    pub remaining: u32,
    pub reset_at: DateTime<Utc>,
}

/// `Forge::list_releases` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseList {
    pub releases: Changed<Vec<ForgeRelease>>,
    /// Quota after the last request, when the forge reports it.
    pub rate_limit: Option<RateLimit>,
}

#[derive(Debug, thiserror::Error)]
pub enum ForgeError {
    #[error("repository not found or not accessible")]
    NotFound,
    #[error("the forge rejected the credentials")]
    Unauthorized,
    /// Quota exhausted: retry after `reset_at`.
    #[error("rate limited until {reset_at}")]
    RateLimited { reset_at: DateTime<Utc> },
    #[error("unexpected HTTP status {status}")]
    Status { status: u16 },
    #[error("network error: {0}")]
    Network(String),
    #[error("unexpected response: {0}")]
    Decode(String),
}

impl ForgeError {
    /// Whether retrying later may succeed (as opposed to fixing the source).
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::RateLimited { .. } | Self::Network(_) | Self::Status { status: 500.. }
        )
    }
}

#[async_trait]
pub trait Forge: Send + Sync {
    fn kind(&self) -> ForgeKind;

    /// Whether downloads from `url` belong to this forge (its scheme, host
    /// and port), and may carry its credentials.
    fn serves(&self, _url: &str) -> bool {
        false
    }

    /// Published releases of `repo`, newest first: the `max_releases` newest
    /// stable releases, with the prereleases published since the oldest of
    /// them (prereleases do not count towards the limit).
    /// `etag` is the value returned by the previous call: when nothing
    /// changed, the forge answers `NotModified` without counting the request
    /// against the quota (GitHub).
    async fn list_releases(
        &self,
        repo: &RepoRef,
        etag: Option<&str>,
        max_releases: usize,
    ) -> Result<ReleaseList, ForgeError>;

    /// Ranged reads of an asset of `origin`, from its `download_url`:
    /// package headers are parsed without downloading the package. Private
    /// assets are read through the forge's authenticated route, never with
    /// a token in a URL, and only when `download_url` is a file of
    /// `origin`'s own repository: any other URL is read anonymously.
    fn range_reader(&self, origin: &SourceOrigin, download_url: &str) -> Box<dyn RangeReader>;

    /// Downloads a whole asset, as a stream: the binary cache fills itself
    /// while serving the first client. Credentials as for `range_reader`.
    async fn download(
        &self,
        origin: &SourceOrigin,
        download_url: &str,
    ) -> Result<Download, ForgeError>;

    /// The Sigstore bundles (JSON) of the build provenance attestations
    /// `repo` holds for the file whose SHA-256 is `sha256`, made by its
    /// own workflows: GitHub's artifact attestations. Forges without
    /// attestations have none.
    async fn attestations(
        &self,
        _repo: &RepoRef,
        _sha256: &str,
    ) -> Result<Vec<Vec<u8>>, ForgeError> {
        Ok(Vec::new())
    }

    /// Whether `repo` is private (not readable anonymously); `None` when
    /// the forge cannot tell.
    async fn is_private(&self, _repo: &RepoRef) -> Result<Option<bool>, ForgeError> {
        Ok(None)
    }

    /// Repositories matching `query` (`name`, or `owner/name` to search one
    /// owner's repositories), at most `limit`. Forges without a search
    /// return nothing.
    async fn search_repositories(
        &self,
        _query: &str,
        _limit: usize,
    ) -> Result<Vec<RepoSummary>, ForgeError> {
        Ok(Vec::new())
    }
}

/// An asset download in progress.
pub struct Download {
    /// Announced by the forge, when it does.
    pub content_length: Option<u64>,
    pub body: BoxStream<'static, Result<Bytes, ForgeError>>,
}
