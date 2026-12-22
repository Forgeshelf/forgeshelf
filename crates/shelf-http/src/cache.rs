//! The lazy binary cache: package files are downloaded from the forge on
//! their first request only, streamed to clients while they are written to
//! the store, and served from the store afterwards.
//!
//! A stored file becomes servable when its cache entry is committed, which
//! happens only after its size and SHA-256 matched the forge's: a partial or
//! corrupt download is deleted, never served.
//!
//! One download per file and origin (forge and repository) at a time
//! (single-flight): the download writes a local spool file as well, and
//! every client of that file and origin while it is in flight (the first
//! one included) follows the spool as it grows. Clients come and go without
//! affecting the download, and memory stays flat whatever the package size.
//! Until verified, a download's bytes are only its origin's: another
//! origin's request for the same digest downloads its own file, into its
//! own blob, and the first verified one enters the cache.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use bytes::{Bytes, BytesMut};
use chrono::Utc;
use futures_util::stream::{self, BoxStream};
use futures_util::{StreamExt, TryStreamExt};
use sha2::{Digest, Sha256};
use shelf_core::release::Asset;
use shelf_core::repository::CacheRepository;
use shelf_forge::{Forge, ForgeError, SourceOrigin};
use shelf_storage::{BlobStore, package_key};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::watch;

/// Longest wait for the store to take a write, the end of a blob or a new
/// writer: past it, the file is served without being cached.
pub const STORE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
/// Longest wait for the store to remove a blob left by a download.
const DISCARD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Bytes read from the spool per chunk sent to a client.
const CHUNK: usize = 64 * 1024;

pub type Body = BoxStream<'static, Result<Bytes, std::io::Error>>;

/// A package file (or a range of it) to send.
pub struct Served {
    /// Size of the whole file.
    pub size: u64,
    /// The bytes sent: the whole file, or the requested range.
    pub range: std::ops::Range<u64>,
    pub body: Body,
    /// Served from the cache (as opposed to downloaded for this request).
    pub hit: bool,
    /// When the file entered the cache, when it is there.
    pub cached_at: Option<chrono::DateTime<Utc>>,
}

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("forge: {0}")]
    Forge(#[from] ForgeError),
    #[error("cache storage: {0}")]
    Storage(#[from] shelf_storage::StorageError),
    #[error("cache index: {0}")]
    Index(#[from] shelf_core::repository::PersistenceError),
    #[error("spool: {0}")]
    Spool(#[from] std::io::Error),
    #[error("built packages: {0}")]
    Build(String),
    #[error("the forge announces {announced} bytes, {expected} expected")]
    Size { announced: u64, expected: u64 },
    /// The forge's answer, for a download another request started.
    #[error("download: {0}")]
    Open(String),
    /// Ours (the store, the spool), for a download another request
    /// started: never shown to clients.
    #[error("download: {0}")]
    Internal(String),
}

/// How far a download got.
#[derive(Debug, Clone, Default)]
struct Progress {
    /// The forge answered: bytes are coming, or the download failed.
    opened: Option<Result<(), OpenFailure>>,
    /// Bytes already in the spool file.
    written: u64,
    /// Set when the download is over: Ok once verified (clients may trust
    /// every byte), Err otherwise.
    done: Option<Result<(), String>>,
}

/// A download in flight. The spool file goes away with the last holder: a
/// client that joins at the very end still finds it.
struct Inflight {
    path: PathBuf,
    progress: watch::Receiver<Progress>,
    /// The blob it writes.
    blob: String,
}

impl Inflight {
    /// Waits for the forge's answer: a download that could not start fails
    /// the request (a `502`), not only its body.
    async fn opened(&self) -> Result<(), CacheError> {
        let mut progress = self.progress.clone();
        loop {
            if let Some(opened) = progress.borrow_and_update().opened.clone() {
                return opened.map_err(CacheError::from);
            }
            if progress.changed().await.is_err() {
                // The download's task is gone (a panic): ours, not the forge's.
                return Err(CacheError::Internal("download interrupted".into()));
            }
        }
    }
}

impl Drop for Inflight {
    fn drop(&mut self) {
        let path = std::mem::take(&mut self.path);
        let remove = move || {
            if let Err(e) = std::fs::remove_file(&path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("removing spool {} failed: {e}", path.display());
            }
        };
        // Dropped by a request or a download task: off the runtime's
        // workers, a slow disk never holds them.
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(remove)),
            Err(_) => remove(),
        }
    }
}

type InflightKey = (String, SourceOrigin);
type InflightMap = Arc<Mutex<HashMap<InflightKey, Arc<Inflight>>>>;

/// Forgets a download when its task ends, however it does (a panic
/// included): later requests start another one.
struct Forgetting {
    map: InflightMap,
    key: InflightKey,
    inflight: Arc<Inflight>,
}

impl Drop for Forgetting {
    fn drop(&mut self) {
        forget(&self.map, &self.key, &self.inflight);
    }
}

/// The map of downloads in flight; a panic while it was held leaves it
/// usable (every change to it is a single insert or remove).
fn lock(map: &InflightMap) -> std::sync::MutexGuard<'_, HashMap<InflightKey, Arc<Inflight>>> {
    map.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Removes `key` from `map` if it still holds `inflight`.
fn forget(map: &InflightMap, key: &InflightKey, inflight: &Arc<Inflight>) {
    let mut map = lock(map);
    if map.get(key).is_some_and(|i| Arc::ptr_eq(i, inflight)) {
        map.remove(key);
    }
}

/// Why a download could not start.
#[derive(Debug, Clone)]
enum OpenFailure {
    NotFound,
    Size { announced: u64, expected: u64 },
    Forge(String),
    Internal(String),
}

impl From<CacheError> for OpenFailure {
    fn from(e: CacheError) -> Self {
        match e {
            CacheError::Forge(ForgeError::NotFound) => Self::NotFound,
            CacheError::Size {
                announced,
                expected,
            } => Self::Size {
                announced,
                expected,
            },
            CacheError::Forge(e) => Self::Forge(e.to_string()),
            other => Self::Internal(other.to_string()),
        }
    }
}

impl From<OpenFailure> for CacheError {
    fn from(e: OpenFailure) -> Self {
        match e {
            OpenFailure::NotFound => Self::Forge(ForgeError::NotFound),
            OpenFailure::Size {
                announced,
                expected,
            } => Self::Size {
                announced,
                expected,
            },
            OpenFailure::Forge(reason) => Self::Open(reason),
            OpenFailure::Internal(reason) => Self::Internal(reason),
        }
    }
}

/// Requests served since the process started.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheCounters {
    /// Served from the cache.
    pub hits: u64,
    /// Started a download from the forge.
    pub downloads: u64,
    /// Joined a download already in flight.
    pub joined: u64,
}

#[derive(Default)]
struct Counters {
    hits: std::sync::atomic::AtomicU64,
    downloads: std::sync::atomic::AtomicU64,
    joined: std::sync::atomic::AtomicU64,
}

pub struct PackageCache {
    store: BlobStore,
    forge: Arc<dyn Forge>,
    index: Arc<dyn CacheRepository>,
    spool_dir: PathBuf,
    inflight: InflightMap,
    counters: Counters,
    store_timeout: std::time::Duration,
}

impl PackageCache {
    /// Spool files go to a directory of the system temporary directory.
    pub fn new(store: BlobStore, forge: Arc<dyn Forge>, index: Arc<dyn CacheRepository>) -> Self {
        // One directory per cache instance: two caches (tests, or two
        // processes) never share a spool file.
        let spool_dir = std::env::temp_dir().join(format!(
            "forgeshelf-spool-{}-{}",
            std::process::id(),
            uuid::Uuid::now_v7().simple()
        ));
        Self {
            store,
            forge,
            index,
            spool_dir,
            inflight: Arc::default(),
            counters: Counters::default(),
            store_timeout: STORE_TIMEOUT,
        }
    }

    /// Waits at most `timeout` for each store operation of a download
    /// (`STORE_TIMEOUT` by default).
    #[must_use]
    pub fn with_store_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.store_timeout = timeout;
        self
    }

    /// Evicts what `policy` rejects, least recently used first. Returns the
    /// files and bytes removed.
    pub async fn evict(
        &self,
        policy: &shelf_core::cache::CachePolicy,
        now: chrono::DateTime<Utc>,
    ) -> Result<(u64, u64), CacheError> {
        let entries = self.index.list_cache_entries().await?;
        let (mut files, mut bytes) = (0, 0);
        let mut refused = Vec::new();
        for entry in policy.select(&entries, now) {
            // The index first: a request that misses the entry downloads
            // again rather than reading a blob being deleted. An entry
            // replaced meanwhile is left alone.
            if !self
                .index
                .delete_cache_entry(&entry.sha256, &entry.storage_key)
                .await?
            {
                continue;
            }
            // No longer served: a blob the store refuses to delete still
            // takes its room, left to the sweep, and the round goes on.
            match self.store.delete(&entry.storage_key).await {
                Ok(()) => {
                    files += 1;
                    bytes += entry.size;
                }
                Err(e) => refused.push(e.to_string()),
            }
        }
        if let Some(first) = refused.first() {
            log::warn!(
                "the store refused to delete {} evicted file(s): {first}",
                refused.len()
            );
        }
        Ok((files, bytes))
    }

    /// Deletes the package blobs no cache entry names and no download in
    /// flight writes, last written before `before` (a blob whose date the
    /// store does not tell is kept): those of downloads cut short by a
    /// restart, which nothing else would ever remove. Returns how many.
    pub async fn sweep(&self, before: chrono::DateTime<Utc>) -> Result<u64, CacheError> {
        let blobs = self.store.list("packages/").await?;
        let indexed: std::collections::HashSet<String> = self
            .index
            .list_cache_entries()
            .await?
            .into_iter()
            .map(|e| e.storage_key)
            .collect();
        let before = std::time::SystemTime::from(before);
        let mut removed = 0;
        let mut refused = Vec::new();
        for (key, modified) in blobs {
            if indexed.contains(&key) || modified.is_none_or(|m| m >= before) {
                continue;
            }
            let writing = lock(&self.inflight).values().any(|i| i.blob == key);
            // Committed since the listing, maybe: the index decides.
            if writing || self.committed(&key).await? {
                continue;
            }
            match self.store.delete(&key).await {
                Ok(()) => removed += 1,
                Err(e) => refused.push(e.to_string()),
            }
        }
        if let Some(first) = refused.first() {
            log::warn!(
                "the store refused to delete {} unfinished download(s): {first}",
                refused.len()
            );
        }
        Ok(removed)
    }

    /// Whether the cache entry of the blob `key` (`packages/xx/<sha>-…`)
    /// names it.
    async fn committed(&self, key: &str) -> Result<bool, CacheError> {
        let Some(sha) = key.rsplit('/').next().and_then(|name| name.get(..64)) else {
            return Ok(false);
        };
        Ok(self
            .index
            .find_cache_entry(sha)
            .await?
            .is_some_and(|e| e.storage_key == key))
    }

    /// Whether the storage answers (readiness probe).
    pub async fn storage_ready(&self) -> Result<(), CacheError> {
        self.store.size("readiness-probe").await?;
        Ok(())
    }

    /// Requests served since the process started.
    pub fn counters(&self) -> CacheCounters {
        use std::sync::atomic::Ordering::Relaxed;
        CacheCounters {
            hits: self.counters.hits.load(Relaxed),
            downloads: self.counters.downloads.load(Relaxed),
            joined: self.counters.joined.load(Relaxed),
        }
    }

    /// Downloads in flight right now.
    pub fn downloads_in_flight(&self) -> usize {
        lock(&self.inflight).len()
    }

    /// The file of `asset`, published by `origin`: from the cache, or
    /// downloaded once (joining the download in flight if there is one).
    pub async fn serve(&self, origin: &SourceOrigin, asset: &Asset) -> Result<Served, CacheError> {
        self.serve_range(origin, asset, 0..asset.size).await
    }

    /// Delete a stored file outside the cache index (a built package).
    pub async fn delete_stored(&self, key: &str) -> Result<(), CacheError> {
        Ok(self.store.delete(key).await?)
    }

    /// When `asset` entered the cache, if it is there (no side effect).
    pub async fn cached_at(
        &self,
        asset: &Asset,
    ) -> Result<Option<chrono::DateTime<Utc>>, CacheError> {
        Ok(self
            .index
            .find_cache_entry(&asset.sha256)
            .await?
            .map(|e| e.created_at))
    }

    /// `range` (within the file) of `asset`. A miss still downloads the
    /// whole file into the cache; the range is cut from it as it arrives.
    pub async fn serve_range(
        &self,
        origin: &SourceOrigin,
        asset: &Asset,
        range: std::ops::Range<u64>,
    ) -> Result<Served, CacheError> {
        use std::sync::atomic::Ordering::Relaxed;
        // A package Forgeshelf built is stored, not cached: read it there.
        if let Some(key) = asset.built_storage_key() {
            let body = self
                .store
                .read(key, range.clone())
                .await?
                .map_err(std::io::Error::other)
                .boxed();
            return Ok(Served {
                size: asset.size,
                range,
                body,
                hit: true,
                cached_at: None,
            });
        }
        if let Some(served) = self.cached(asset, range.clone()).await? {
            self.counters.hits.fetch_add(1, Relaxed);
            return Ok(served);
        }
        let key = (asset.sha256.clone(), origin.clone());
        let joined = lock(&self.inflight).get(&key).cloned();
        let inflight = match joined {
            Some(inflight) => {
                self.counters.joined.fetch_add(1, Relaxed);
                inflight
            }
            None => {
                let (inflight, started) = self.start(key, asset).await?;
                if started {
                    self.counters.downloads.fetch_add(1, Relaxed);
                } else {
                    self.counters.joined.fetch_add(1, Relaxed);
                }
                inflight
            }
        };
        inflight.opened().await?;
        Ok(Served {
            size: asset.size,
            body: follow(inflight, asset.size, range.clone()).await?,
            range,
            hit: false,
            cached_at: None,
        })
    }

    async fn cached(
        &self,
        asset: &Asset,
        range: std::ops::Range<u64>,
    ) -> Result<Option<Served>, CacheError> {
        let Some(entry) = self.index.find_cache_entry(&asset.sha256).await? else {
            return Ok(None);
        };
        // The blob may have been removed behind our back: forget the entry.
        if self.store.size(&entry.storage_key).await? != Some(entry.size) {
            log::warn!(
                "cached {} is missing or truncated: downloading again",
                entry.sha256
            );
            self.index
                .delete_cache_entry(&entry.sha256, &entry.storage_key)
                .await?;
            return Ok(None);
        }
        self.index
            .record_cache_hit(&entry.sha256, Utc::now())
            .await?;
        let body = self
            .store
            .read(&entry.storage_key, range.clone())
            .await?
            .map_err(std::io::Error::other)
            .boxed();
        Ok(Some(Served {
            size: entry.size,
            range,
            body,
            hit: true,
            cached_at: Some(entry.created_at),
        }))
    }

    /// Starts the download of `asset` from `key`'s origin; true unless
    /// another request started it meanwhile. The download runs on its own:
    /// the requests following it come and go without affecting it.
    async fn start(
        &self,
        key: InflightKey,
        asset: &Asset,
    ) -> Result<(Arc<Inflight>, bool), CacheError> {
        tokio::fs::create_dir_all(&self.spool_dir).await?;
        // One spool per download: a failed download's followers, removing
        // theirs when they leave, never touch the next download's.
        let path = self
            .spool_dir
            .join(format!("{}-{}.part", asset.sha256, uuid::Uuid::now_v7()));
        // A blob per download: a concurrent one never touches it.
        let blob = format!("{}-{}", package_key(&asset.sha256), uuid::Uuid::now_v7());
        let (progress_tx, progress) = watch::channel(Progress::default());
        // The spool exists before others can join: they open it at once. A
        // request going away during the creation may leave it, empty: the
        // spool directory is the instance's own, removed with it.
        let spool = tokio::fs::File::create(&path).await?;
        let registered = {
            let mut map = lock(&self.inflight);
            match map.get(&key) {
                Some(existing) => Err(existing.clone()),
                None => {
                    let inflight = Arc::new(Inflight {
                        path: path.clone(),
                        progress,
                        blob: blob.clone(),
                    });
                    map.insert(key.clone(), inflight.clone());
                    Ok(inflight)
                }
            }
        };
        let inflight = match registered {
            Ok(inflight) => inflight,
            Err(existing) => {
                drop(spool);
                let _ = tokio::fs::remove_file(&path).await;
                return Ok((existing, false));
            }
        };
        let fill = Fill {
            store: self.store.clone(),
            store_timeout: self.store_timeout,
            index: self.index.clone(),
            inflight: self.inflight.clone(),
            inflight_key: key,
            key: blob,
            sha256: asset.sha256.clone(),
            size: asset.size,
        };
        let forge = self.forge.clone();
        let url = asset.download_url.clone();
        let held = inflight.clone();
        let forgetting = Forgetting {
            map: self.inflight.clone(),
            key: fill.inflight_key.clone(),
            inflight: inflight.clone(),
        };
        tokio::spawn(async move {
            let _forgetting = forgetting;
            let opened = async {
                let download = forge.download(&fill.inflight_key.1, &url).await?;
                if let Some(length) = download.content_length
                    && length != fill.size
                {
                    return Err(CacheError::Size {
                        announced: length,
                        expected: fill.size,
                    });
                }
                let writer = tokio::time::timeout(fill.store_timeout, fill.store.writer(&fill.key))
                    .await
                    .map_err(|_| CacheError::Internal("the store does not answer".into()))??;
                Ok::<_, CacheError>((download, writer))
            }
            .await;
            match opened {
                Ok((download, writer)) => {
                    progress_tx.send_modify(|p| p.opened = Some(Ok(())));
                    fill.run(download.body, writer, spool, progress_tx, held)
                        .await;
                }
                Err(e) => {
                    forget(&fill.inflight, &fill.inflight_key, &held);
                    let reason = e.to_string();
                    progress_tx.send_modify(|p| {
                        p.opened = Some(Err(OpenFailure::from(e)));
                        p.done = Some(Err(reason));
                    });
                }
            }
        });
        Ok((inflight, true))
    }
}

impl Drop for PackageCache {
    /// The spool directory is per instance: remove it with the instance
    /// (downloads still running keep their open files).
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.spool_dir);
    }
}

type FollowState = (
    Arc<Inflight>,
    watch::Receiver<Progress>,
    tokio::fs::File,
    u64,
);

/// A client's view of a download: the spool from its start, then as it
/// grows. A range reaching the end of the file waits for the download to
/// be verified before its last byte: a client never gets a whole file the
/// digest does not vouch for, and a download that fails ends the body on
/// an error. A range before the end is complete once its own bytes arrived.
async fn follow(
    inflight: Arc<Inflight>,
    size: u64,
    range: std::ops::Range<u64>,
) -> Result<Body, CacheError> {
    let file = tokio::fs::File::open(&inflight.path).await?;
    let progress = inflight.progress.clone();
    let end = range.end;
    let state: Option<FollowState> = Some((inflight, progress, file, range.start));
    let body = stream::unfold(state, move |state| async move {
        let (inflight, mut progress, mut file, read) = state?;
        loop {
            let current = progress.borrow_and_update().clone();
            let verified = matches!(current.done, Some(Ok(())));
            let available = if verified || end < size {
                current.written.min(end)
            } else {
                current.written.min(end.saturating_sub(1))
            };
            if read < available {
                let want = usize::try_from(available - read)
                    .unwrap_or(CHUNK)
                    .min(CHUNK);
                let mut buf = BytesMut::zeroed(want);
                let item = async {
                    file.seek(std::io::SeekFrom::Start(read)).await?;
                    file.read_exact(&mut buf).await?;
                    Ok::<_, std::io::Error>(buf.freeze())
                }
                .await;
                return Some(match item {
                    Ok(chunk) => {
                        let next = read + chunk.len() as u64;
                        (Ok(chunk), Some((inflight, progress, file, next)))
                    }
                    Err(e) => (Err(e), None),
                });
            }
            if read >= end {
                return None;
            }
            match current.done {
                Some(Ok(())) => {
                    return Some((Err(std::io::Error::other("download ended early")), None));
                }
                Some(Err(reason)) => return Some((Err(std::io::Error::other(reason)), None)),
                None => {
                    if progress.changed().await.is_err() {
                        return Some((Err(std::io::Error::other("download interrupted")), None));
                    }
                }
            }
        }
    });
    Ok(body.boxed())
}

/// One download filling the cache.
struct Fill {
    store: BlobStore,
    /// Longest wait for one write to the store, or its completion.
    store_timeout: std::time::Duration,
    index: Arc<dyn CacheRepository>,
    inflight: InflightMap,
    inflight_key: InflightKey,
    /// This download's own blob.
    key: String,
    sha256: String,
    size: u64,
}

impl Fill {
    async fn run(
        self,
        mut upstream: BoxStream<'static, Result<Bytes, ForgeError>>,
        writer: shelf_storage::BlobWriter,
        mut spool: tokio::fs::File,
        progress: watch::Sender<Progress>,
        inflight: Arc<Inflight>,
    ) {
        let mut hasher = Sha256::new();
        let mut received: u64 = 0;
        // A storage failure only stops the caching: clients still get the
        // file from the spool.
        let mut writer = Some(writer);
        let outcome: Result<(), String> = async {
            while let Some(chunk) = upstream.next().await {
                let chunk = chunk.map_err(|e| format!("download: {e}"))?;
                received += chunk.len() as u64;
                if received > self.size {
                    return Err(format!("larger than the announced {} bytes", self.size));
                }
                hasher.update(&chunk);
                spool
                    .write_all(&chunk)
                    .await
                    .map_err(|e| format!("spool: {e}"))?;
                spool.flush().await.map_err(|e| format!("spool: {e}"))?;
                progress.send_modify(|p| p.written = received);
                if let Some(w) = writer.as_mut() {
                    let failure = match tokio::time::timeout(self.store_timeout, w.write(chunk)).await
                    {
                        Ok(Ok(())) => None,
                        Ok(Err(e)) => Some(e.to_string()),
                        Err(_) => Some("the store does not answer".into()),
                    };
                    if let Some(e) = failure {
                        log::error!("caching {} failed, serving without cache: {e}", self.sha256);
                        self.discard_later(writer.take());
                    }
                }
            }
            let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
            if received != self.size || digest != self.sha256 {
                return Err(format!(
                    "checksum mismatch: {received} bytes with SHA-256 {digest}, expected {} bytes with {}",
                    self.size, self.sha256
                ));
            }
            Ok(())
        }
        .await;

        // What to remove of the blob, once the clients are told: its
        // writer to abort as well, or the blob alone.
        let (outcome, discard) = match (outcome, writer) {
            (Ok(()), Some(writer)) => {
                let stored = match tokio::time::timeout(self.store_timeout, writer.finish()).await {
                    Ok(Ok(_)) => true,
                    Ok(Err(e)) => {
                        log::error!("storing {} failed: {e}", self.sha256);
                        false
                    }
                    Err(_) => {
                        log::error!("storing {} failed: the store does not answer", self.sha256);
                        false
                    }
                };
                let kept = stored
                    && match self
                        .index
                        .commit_cache_entry(&self.sha256, self.size, &self.key, Utc::now())
                        .await
                    {
                        Ok(entry) if entry.storage_key == self.key => {
                            log::info!("cached {} ({} bytes)", self.sha256, self.size);
                            true
                        }
                        // Another download of these bytes was cached first.
                        Ok(_) => false,
                        Err(e) => {
                            log::error!("indexing cached {} failed: {e}", self.sha256);
                            false
                        }
                    };
                // Verified: clients may trust what they got.
                (Ok(()), (!kept).then_some(None))
            }
            (Ok(()), None) => (Ok(()), None),
            (Err(reason), writer) => {
                log::warn!("not caching {}: {reason}", self.sha256);
                // A writer already discarded mid-file is not discarded again.
                (Err(reason), writer.map(Some))
            }
        };
        // Later requests go to the cache (or start a new download).
        forget(&self.inflight, &self.inflight_key, &inflight);
        // Clients end on an error unless the bytes were verified.
        progress.send_modify(|p| p.done = Some(outcome));
        drop(inflight);
        if let Some(writer) = discard {
            self.discard_later(writer);
        }
    }

    /// Removes this download's blob (aborting its writer if given) in the
    /// background, within `DISCARD_TIMEOUT`: a store that never answers
    /// holds neither the download nor its clients. The key is this
    /// download's own, never another's.
    fn discard_later(&self, writer: Option<shelf_storage::BlobWriter>) {
        let (store, key) = (self.store.clone(), self.key.clone());
        tokio::spawn(async move {
            let removed = tokio::time::timeout(DISCARD_TIMEOUT, async {
                if let Some(w) = writer {
                    let _ = w.abort().await;
                }
                store.delete(&key).await
            })
            .await;
            match removed {
                Ok(Ok(())) => {}
                Ok(Err(e)) => log::warn!("removing the partial {key} failed: {e}"),
                Err(_) => {
                    log::warn!("removing the partial {key} failed: the store does not answer")
                }
            }
        });
    }
}
