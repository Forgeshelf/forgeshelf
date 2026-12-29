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
//!
//! Once cached, a file is still only served through the origins that
//! downloaded and verified it themselves: a digest is a claim anyone can
//! make, not a proof of access to the file. Another origin's first request
//! downloads the file from its own upstream; once verified, the stored blob
//! is shared and that origin is recorded as a proof.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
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
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

/// Longest wait for the store to take a write, the end of a blob or a new
/// writer: past it, the file is served without being cached. Beyond the
/// store's own timeout, so that the store's fires first and counts toward
/// its circuit breaker.
pub const STORE_TIMEOUT: std::time::Duration =
    shelf_storage::STORE_TIMEOUT.saturating_add(std::time::Duration::from_secs(5));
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
    #[error("too many downloads in progress")]
    Busy,
    /// The same file from the same origin was given up lately (too slow,
    /// too long, another size): not asked for again for that many seconds.
    #[error("this file failed lately, retry in {0} s")]
    Backoff(u64),
    #[error("not enough free space to download {needed} bytes ({available} available)")]
    NoSpace { needed: u64, available: u64 },
    /// The forge took the whole time allowed to answer and redirect.
    #[error("the download took too long to start")]
    Timeout,
}

pub const DEFAULT_MAX_DOWNLOADS: usize = 16;
const SPOOL_PREFIX: &str = "forgeshelf-spool-";
const SPOOL_LOCK: &str = "lock";
/// Far longer than a process takes to create its spool.
const STAGING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3600);

/// Where downloads are spooled, and how many may run at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpoolConfig {
    pub dir: PathBuf,
    pub max_downloads: usize,
    /// The `fs` cache directory: on the spool's file system, each download
    /// takes its size twice there.
    pub store_dir: Option<PathBuf>,
    /// Free bytes a download never eats into: the database and the cache
    /// often share the volume.
    pub min_free: u64,
    /// Downloads one client address may have started and still running.
    pub max_per_client: usize,
    /// How long a request waits for a download slot, its client's and the
    /// global one together.
    pub slot_wait: std::time::Duration,
    /// A download receiving fewer than `min_bytes` over any `window` is
    /// abandoned: a forge (or a host a release link points to) trickling
    /// bytes would hold a slot and its reserved space for days.
    pub min_bytes: u64,
    pub window: std::time::Duration,
    /// Whatever its pace, a download takes at most the time its size needs
    /// at that floor, plus a margin, and never more than this.
    pub max_time: std::time::Duration,
    /// How long a download given up for its pace, its time or its size is
    /// not tried again from the same origin.
    pub backoff: std::time::Duration,
    /// Downloads from one origin (forge and repository) at once: a
    /// repository with many hostile files cannot take every slot.
    pub max_per_origin: usize,
}

pub const DEFAULT_MAX_DOWNLOADS_PER_ORIGIN: usize = 4;

pub const DEFAULT_MAX_DOWNLOADS_PER_CLIENT: usize = 8;

pub const DEFAULT_MIN_FREE: u64 = 1 << 30;

impl Default for SpoolConfig {
    fn default() -> Self {
        Self {
            dir: std::env::temp_dir(),
            max_downloads: DEFAULT_MAX_DOWNLOADS,
            store_dir: None,
            min_free: DEFAULT_MIN_FREE,
            max_per_client: DEFAULT_MAX_DOWNLOADS_PER_CLIENT,
            slot_wait: std::time::Duration::from_secs(5),
            min_bytes: 1 << 20,
            window: std::time::Duration::from_secs(60),
            max_time: std::time::Duration::from_secs(6 * 3600),
            backoff: std::time::Duration::from_secs(300),
            max_per_origin: DEFAULT_MAX_DOWNLOADS_PER_ORIGIN,
        }
    }
}

/// The spool of one cache instance: its own directory under `root`, locked
/// while the instance lives so that [`remove_stale_spools`] tells it from
/// one a crashed process left.
struct Spool {
    root: PathBuf,
    store_dir: Option<PathBuf>,
    min_free: u64,
    max_per_client: usize,
    slot_wait: std::time::Duration,
    min_bytes: u64,
    window: std::time::Duration,
    max_time: std::time::Duration,
    backoff: std::time::Duration,
    /// Downloads given up lately, by when they may be tried again.
    failures: Failures,
    clients: Clients,
    max_per_origin: usize,
    origins: Slots<SourceOrigin>,
    /// Requests waiting for a slot of their client.
    waiting: Arc<std::sync::atomic::AtomicUsize>,
    dir: Mutex<Option<(PathBuf, std::fs::File)>>,
    slots: Arc<Semaphore>,
    /// Bytes the downloads in flight have still to write.
    reserved: Arc<AtomicU64>,
    /// Removals of partial blobs waiting on the store, and their limit.
    cleanups: Arc<Semaphore>,
    max_cleanups: usize,
}

impl Spool {
    fn new(config: SpoolConfig) -> Self {
        Self {
            root: config.dir,
            store_dir: config.store_dir,
            min_free: config.min_free,
            max_per_client: config.max_per_client.max(1),
            slot_wait: config.slot_wait,
            min_bytes: config.min_bytes,
            window: config.window,
            max_time: config.max_time,
            backoff: config.backoff,
            failures: Arc::default(),
            clients: Arc::default(),
            max_per_origin: config.max_per_origin.max(1),
            origins: Arc::default(),
            waiting: Arc::default(),
            dir: Mutex::default(),
            slots: Arc::new(Semaphore::new(config.max_downloads.max(1))),
            reserved: Arc::default(),
            cleanups: Arc::new(Semaphore::new(2 * config.max_downloads.max(1))),
            max_cleanups: 2 * config.max_downloads.max(1),
        }
    }

    fn dir(&self) -> std::io::Result<PathBuf> {
        let mut dir = lock(&self.dir);
        // Gone with its lock (removed by hand, or by a temporary files
        // cleaner): a new one, that the cleanup will not take for stale.
        if let Some((path, _)) = dir.as_ref()
            && path.join(SPOOL_LOCK).exists()
        {
            return Ok(path.clone());
        }
        std::fs::create_dir_all(&self.root)?;
        let id = uuid::Uuid::now_v7().simple();
        // Locked before it gets the name the cleanup looks for.
        let staging = self.root.join(format!(".{SPOOL_PREFIX}{id}"));
        std::fs::create_dir(&staging)?;
        // Named only once locked: the cleanup takes a staging directory
        // with an unlocked `lock` for a dead one.
        let unnamed = staging.join(format!("{SPOOL_LOCK}.new"));
        let lock = std::fs::File::create(&unnamed)?;
        lock.lock()?;
        std::fs::rename(&unnamed, staging.join(SPOOL_LOCK))?;
        let path = self.root.join(format!("{SPOOL_PREFIX}{id}"));
        std::fs::rename(&staging, &path)?;
        *dir = Some((path.clone(), lock));
        Ok(path)
    }

    /// The spool directory, its free bytes past the floor, and how many
    /// copies of a download its file system takes.
    fn room(&self) -> std::io::Result<(PathBuf, u64, u64)> {
        let dir = self.dir()?;
        let stat = rustix::fs::statvfs(&dir).map_err(std::io::Error::from)?;
        let available = stat
            .f_bavail
            .saturating_mul(stat.f_frsize)
            .saturating_sub(self.min_free);
        let device = |p: &Path| rustix::fs::stat(p).ok().map(|s| s.st_dev);
        let copies = match &self.store_dir {
            Some(store) if device(store).is_some() && device(store) == device(&dir) => 2,
            _ => 1,
        };
        Ok((dir, available, copies))
    }

    /// A download slot for `size` bytes, refused when no slot of the
    /// client, of the origin or of the server frees up within `slot_wait`,
    /// or when the spool's file system cannot hold it besides the downloads
    /// in flight.
    async fn reserve(
        self: &Arc<Self>,
        size: u64,
        client: Option<&str>,
        origin: &SourceOrigin,
    ) -> Result<(Slot, PathBuf), CacheError> {
        use std::sync::atomic::Ordering::SeqCst;
        let deadline = tokio::time::Instant::now() + self.slot_wait;
        let client = match client {
            Some(c) => {
                let _waiting = Waiting::new(&self.waiting);
                Some(
                    KeySlot::take(&self.clients, client_key(c), self.max_per_client, deadline)
                        .await?,
                )
            }
            None => None,
        };
        let origin =
            KeySlot::take(&self.origins, origin.clone(), self.max_per_origin, deadline).await?;
        let permit = tokio::time::timeout_at(deadline, self.slots.clone().acquire_owned())
            .await
            .map_err(|_| CacheError::Busy)?
            .map_err(|_| CacheError::Busy)?;
        // File system calls block: off the request's worker.
        let spool = self.clone();
        let (dir, available, copies) = tokio::task::spawn_blocking(move || spool.room())
            .await
            .map_err(std::io::Error::other)??;
        let need = size.saturating_mul(copies);
        let no_space = || CacheError::NoSpace {
            needed: need,
            available,
        };
        // Checked first: an announced size never inflates the shared count.
        if need > available {
            return Err(no_space());
        }
        let reserved = self.reserved.fetch_add(need, SeqCst).saturating_add(need);
        let slot = Slot {
            _permit: permit,
            _client: client,
            _origin: origin,
            reserved: self.reserved.clone(),
            left: need,
            copies,
        };
        if reserved > available {
            return Err(no_space());
        }
        Ok((slot, dir))
    }
}

/// A running download's share of the spool.
struct Slot {
    _permit: OwnedSemaphorePermit,
    _client: Option<KeySlot<String>>,
    _origin: KeySlot<SourceOrigin>,
    reserved: Arc<AtomicU64>,
    left: u64,
    copies: u64,
}

/// The key a client address is counted under: an IPv6 network (/64) is
/// one client, whose addresses are cheap; an IPv4-mapped address is the
/// IPv4 one.
pub fn client_key(address: &str) -> String {
    use std::net::{IpAddr, SocketAddr};
    let ip = address
        .parse::<IpAddr>()
        .or_else(|_| address.parse::<SocketAddr>().map(|s| s.ip()));
    match ip {
        Ok(IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
        Ok(ip) => ip.to_string(),
        Err(_) => address.to_owned(),
    }
}

/// Counts a request while it waits, however it stops waiting.
struct Waiting(Arc<std::sync::atomic::AtomicUsize>);

impl Waiting {
    fn new(count: &Arc<std::sync::atomic::AtomicUsize>) -> Self {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(count.clone())
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The download slots of each client address.
type Clients = Slots<String>;

/// The download slots of each client address or origin.
type Slots<K> = Arc<Mutex<HashMap<K, Arc<Semaphore>>>>;

/// One of the downloads a client address, or an origin, started.
struct KeySlot<K: std::hash::Hash + Eq + Clone> {
    permit: Option<OwnedSemaphorePermit>,
    clients: Slots<K>,
    client: K,
}

impl<K: std::hash::Hash + Eq + Clone> KeySlot<K> {
    async fn take(
        clients: &Slots<K>,
        client: K,
        max: usize,
        deadline: tokio::time::Instant,
    ) -> Result<Self, CacheError> {
        let slots = {
            let mut map = lock(clients);
            // Left by requests dropped or refused while they waited: nobody
            // holds or waits for their slots.
            map.retain(|_, slots| Arc::strong_count(slots) > 1);
            map.entry(client.clone())
                .or_insert_with(|| Arc::new(Semaphore::new(max)))
                .clone()
        };
        let permit = tokio::time::timeout_at(deadline, slots.acquire_owned())
            .await
            .map_err(|_| CacheError::Busy)?
            .map_err(|_| CacheError::Busy)?;
        Ok(Self {
            permit: Some(permit),
            clients: clients.clone(),
            client,
        })
    }
}

impl<K: std::hash::Hash + Eq + Clone> Drop for KeySlot<K> {
    /// The last one out forgets the client.
    fn drop(&mut self) {
        drop(self.permit.take());
        let mut map = lock(&self.clients);
        if map
            .get(&self.client)
            .is_some_and(|slots| Arc::strong_count(slots) == 1)
        {
            map.remove(&self.client);
        }
    }
}

impl Slot {
    /// `bytes` more were written: the file system already counts them.
    fn written(&mut self, bytes: u64) {
        let done = bytes.saturating_mul(self.copies).min(self.left);
        self.left -= done;
        self.reserved
            .fetch_sub(done, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.reserved
            .fetch_sub(self.left, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Removes the spool directories under `root` that no live process holds:
/// left by a crash, or by a version without locks. Returns how many.
pub fn remove_stale_spools(root: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let staging = name.starts_with(&format!(".{SPOOL_PREFIX}"));
        if !(staging || name.starts_with(SPOOL_PREFIX))
            || !entry.file_type().is_ok_and(|t| t.is_dir())
        {
            continue;
        }
        let path = entry.path();
        // A staging directory without its lock yet may be another process
        // starting: left alone, unless it was left so long ago that it was
        // a crash.
        let stale = match std::fs::File::open(path.join(SPOOL_LOCK)) {
            Ok(lock) => lock.try_lock().is_ok(),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => false,
            Err(_) if !staging => true,
            Err(_) => std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > STAGING_TIMEOUT),
        };
        if !stale {
            continue;
        }
        match std::fs::remove_dir_all(&path) {
            Ok(()) => removed += 1,
            Err(e) => log::warn!("removing the stale spool {} failed: {e}", path.display()),
        }
    }
    removed
}

/// How far a download got.
#[derive(Debug, Clone, Default)]
struct Progress {
    /// The forge answered: bytes are coming, or the download failed.
    opened: Option<Result<(), OpenFailure>>,
    /// Bytes already in the spool file.
    written: u64,
    /// The verified file is in the store: followers read the rest there.
    cached: bool,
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

/// A lock of the cache's own (downloads in flight, spool, clients): a
/// panic while it was held leaves what it guards usable, every change to it
/// being a single insert or remove, and a `Drop` never panics on it.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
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
    Size {
        announced: u64,
        expected: u64,
    },
    Forge(String),
    Internal(String),
    Timeout,
    /// The store is cut off: retry after that many seconds.
    Busy(u64),
}

impl From<CacheError> for OpenFailure {
    fn from(e: CacheError) -> Self {
        match e {
            CacheError::Storage(e) if e.retry_after().is_some() => {
                Self::Busy(e.retry_after().unwrap_or(1))
            }
            CacheError::Forge(ForgeError::NotFound) => Self::NotFound,
            CacheError::Size {
                announced,
                expected,
            } => Self::Size {
                announced,
                expected,
            },
            CacheError::Forge(e) => Self::Forge(e.to_string()),
            CacheError::Timeout => Self::Timeout,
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
            OpenFailure::Timeout => Self::Timeout,
            OpenFailure::Busy(secs) => Self::Storage(shelf_storage::StorageError::Unavailable(
                std::time::Duration::from_secs(secs),
            )),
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
    spool: Arc<Spool>,
    inflight: InflightMap,
    counters: Counters,
    store_timeout: std::time::Duration,
}

impl PackageCache {
    /// Creates and locks the spool directory now, so that a directory the
    /// server cannot write to stops it at startup.
    pub fn prepare_spool(&self) -> std::io::Result<PathBuf> {
        self.spool.dir()
    }

    /// Spool files go to a directory of the system temporary directory.
    pub fn new(store: BlobStore, forge: Arc<dyn Forge>, index: Arc<dyn CacheRepository>) -> Self {
        Self {
            store,
            forge,
            index,
            spool: Arc::new(Spool::new(SpoolConfig::default())),
            inflight: Arc::default(),
            counters: Counters::default(),
            store_timeout: STORE_TIMEOUT,
        }
    }

    #[must_use]
    pub fn with_spool(mut self, config: SpoolConfig) -> Self {
        self.spool = Arc::new(Spool::new(config));
        self
    }

    /// Waits at most `timeout` for each store operation of a download
    /// (`STORE_TIMEOUT` by default).
    #[must_use]
    pub fn with_store_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.store_timeout = timeout;
        self
    }

    /// Forgets the proofs of the origins no source watches any more, then
    /// evicts the files no origin proves (nothing can serve them), and what
    /// `policy` rejects, least recently used first. Returns the files and
    /// bytes removed.
    pub async fn evict(
        &self,
        policy: &shelf_core::cache::CachePolicy,
        now: chrono::DateTime<Utc>,
    ) -> Result<(u64, u64), CacheError> {
        self.index.prune_cache_proofs().await?;
        let unproven = self.index.list_unproven_cache_entries().await?;
        let entries = self.index.list_cache_entries().await?;
        let unproven_keys: std::collections::HashSet<&str> =
            unproven.iter().map(|e| e.storage_key.as_str()).collect();
        let rest: Vec<_> = entries
            .iter()
            .filter(|e| !unproven_keys.contains(e.storage_key.as_str()))
            .cloned()
            .collect();
        let selected = unproven
            .iter()
            .map(|e| (e, true))
            .chain(policy.select(&rest, now).into_iter().map(|e| (e, false)));
        let (mut files, mut bytes) = (0, 0);
        let mut refused = Vec::new();
        for (entry, unproven) in selected {
            // The index first: a request that misses the entry downloads
            // again rather than reading a blob being deleted. An entry
            // replaced meanwhile, proven meanwhile, or hit meanwhile (a
            // request records its hit before reading) is left alone.
            let deleted = if unproven {
                self.index
                    .delete_unproven_cache_entry(&entry.sha256, &entry.storage_key)
                    .await?
            } else {
                self.index
                    .evict_cache_entry(&entry.sha256, &entry.storage_key, entry.hit_count)
                    .await?
            };
            if !deleted {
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

    /// Client addresses with downloads running or waiting for a slot.
    pub fn download_clients(&self) -> usize {
        lock(&self.spool.clients).len()
    }

    /// Requests waiting for a download slot of their client.
    pub fn download_waiters(&self) -> usize {
        self.spool.waiting.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Removals of partial blobs waiting on the store.
    pub fn cleanups_in_flight(&self) -> usize {
        self.spool.max_cleanups - self.spool.cleanups.available_permits()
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

    /// When `asset` entered the cache, if it is there for `origin` (no
    /// side effect).
    pub async fn cached_at(
        &self,
        origin: &SourceOrigin,
        asset: &Asset,
    ) -> Result<Option<chrono::DateTime<Utc>>, CacheError> {
        Ok(self
            .index
            .find_proven_cache_entry(&asset.sha256, &origin.into())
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
        self.serve_range_for(origin, asset, range, None).await
    }

    /// Same, for a request from `client` (its address): a client starts a
    /// limited number of downloads at once.
    pub async fn serve_range_for(
        &self,
        origin: &SourceOrigin,
        asset: &Asset,
        range: std::ops::Range<u64>,
        client: Option<&str>,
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
        if let Some(served) = self.cached(origin, asset, range.clone()).await? {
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
                // Not even reserved: a host making its downloads fail on
                // purpose would otherwise hold the room again at every
                // request. Joining a download in flight costs nothing.
                if let Some(secs) = failed_lately(&self.spool.failures, &key) {
                    return Err(CacheError::Backoff(secs));
                }
                // The download would not be cached: the forge is not asked.
                if let Some(left) = self.store.cut_off() {
                    return Err(shelf_storage::StorageError::Unavailable(left).into());
                }
                let (inflight, started) = self.start(key, asset, client).await?;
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
            body: follow(inflight, self.store.clone(), asset.size, range.clone()).await?,
            range,
            hit: false,
            cached_at: None,
        })
    }

    /// The cached file of `asset`, if `origin` verified it.
    async fn cached(
        &self,
        origin: &SourceOrigin,
        asset: &Asset,
        range: std::ops::Range<u64>,
    ) -> Result<Option<Served>, CacheError> {
        let Some(entry) = self
            .index
            .find_proven_cache_entry(&asset.sha256, &origin.into())
            .await?
        else {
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
        // Recorded before reading: an eviction that listed the entry earlier
        // then leaves it, and one that came first makes this a miss.
        if !self
            .index
            .record_cache_hit(&entry.sha256, &entry.storage_key, Utc::now())
            .await?
        {
            return Ok(None);
        }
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
        client: Option<&str>,
    ) -> Result<(Arc<Inflight>, bool), CacheError> {
        let (slot, dir) = match self.spool.reserve(asset.size, client, &key.1).await {
            // Started meanwhile by another request: joining takes neither a
            // slot nor room.
            Err(e @ (CacheError::Busy | CacheError::NoSpace { .. })) => {
                let joined = lock(&self.inflight).get(&key).cloned();
                return joined.map(|i| (i, false)).ok_or(e);
            }
            other => other?,
        };
        // Counted from here, the opening included.
        let now = tokio::time::Instant::now();
        let deadline = now
            + allowed_time(
                asset.size,
                self.spool.min_bytes,
                self.spool.window,
                self.spool.max_time,
            );
        // One spool per download: a failed download's followers, removing
        // theirs when they leave, never touch the next download's.
        let path = dir.join(format!("{}-{}.part", asset.sha256, uuid::Uuid::now_v7()));
        // A blob per download: a concurrent one never touches it.
        let blob = format!("{}-{}", package_key(&asset.sha256), uuid::Uuid::now_v7());
        let (progress_tx, progress) = watch::channel(Progress::default());
        // The spool exists before others can join: they open it at once. A
        // request going away during the creation may leave it, empty: the
        // spool directory is the instance's own, removed with it (or at the
        // next start, after a crash).
        let spool = tokio::fs::File::create(&path).await?;
        // Started meanwhile by another request, or failed meanwhile (while
        // this one waited for its slot).
        let mut backoff = None;
        let registered = {
            let mut map = lock(&self.inflight);
            match map.get(&key) {
                Some(existing) => Err(Some(existing.clone())),
                None => {
                    backoff = failed_lately(&self.spool.failures, &key);
                    if backoff.is_some() {
                        Err(None)
                    } else {
                        let inflight = Arc::new(Inflight {
                            path: path.clone(),
                            progress,
                            blob: blob.clone(),
                        });
                        map.insert(key.clone(), inflight.clone());
                        Ok(inflight)
                    }
                }
            }
        };
        let inflight = match registered {
            Ok(inflight) => inflight,
            Err(existing) => {
                drop(spool);
                let _ = tokio::fs::remove_file(&path).await;
                return match (existing, backoff) {
                    (Some(existing), _) => Ok((existing, false)),
                    (None, secs) => Err(CacheError::Backoff(secs.unwrap_or(1))),
                };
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
            slot,
            min_rate: (self.spool.min_bytes, self.spool.window),
            deadline,
            max_end: now + self.spool.max_time,
            // A host answering its headers a byte at a time, redirect after
            // redirect, sends no body to judge a pace on: one window at most.
            open_by: deadline.min(tokio::time::Instant::now() + self.spool.window),
            cleanups: self.spool.cleanups.clone(),
            failures: self.spool.failures.clone(),
            backoff: self.spool.backoff,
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
                // The forge's answer and its redirects; the store has its
                // own timeout, and its slowness is not the forge's.
                let download = tokio::time::timeout_at(
                    fill.open_by,
                    forge.download(&fill.inflight_key.1, &url),
                )
                .await
                .map_err(|_| CacheError::Timeout)??;
                if let Some(length) = download.content_length
                    && length != fill.size
                {
                    return Err(CacheError::Size {
                        announced: length,
                        expected: fill.size,
                    });
                }
                let creating = tokio::time::Instant::now();
                let writer = tokio::time::timeout(fill.store_timeout, fill.store.writer(&fill.key))
                    .await
                    .map_err(|_| CacheError::Internal("the store does not answer".into()))??;
                Ok::<_, CacheError>((download, writer, creating.elapsed()))
            }
            .await;
            match opened {
                Ok((download, writer, own)) => {
                    progress_tx.send_modify(|p| p.opened = Some(Ok(())));
                    fill.run(download.body, writer, spool, progress_tx, held, own)
                        .await;
                }
                Err(e) => {
                    if matches!(e, CacheError::Timeout | CacheError::Size { .. }) {
                        fill.failed();
                    }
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
        if let Some((dir, _)) = lock(&self.spool.dir).as_ref() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// The download, the spool read so far, and whether the store may still
/// take over.
type FollowState = (
    Arc<Inflight>,
    watch::Receiver<Progress>,
    tokio::fs::File,
    u64,
    bool,
);

enum Follow {
    Spool(FollowState),
    Store(Body),
}

/// A client's view of a download: the spool from its start, then as it
/// grows. A range reaching the end of the file waits for the download to
/// be verified before its last byte: a client never gets a whole file the
/// digest does not vouch for, and a download that fails ends the body on
/// an error. A range before the end is complete once its own bytes arrived.
async fn follow(
    inflight: Arc<Inflight>,
    store: BlobStore,
    size: u64,
    range: std::ops::Range<u64>,
) -> Result<Body, CacheError> {
    let file = tokio::fs::File::open(&inflight.path).await?;
    let progress = inflight.progress.clone();
    let end = range.end;
    let state = Some(Follow::Spool((inflight, progress, file, range.start, true)));
    let body = stream::unfold(state, move |state| {
        let store = store.clone();
        async move {
            let (inflight, mut progress, mut file, read, mut from_store) = match state? {
                Follow::Store(mut rest) => {
                    let item = rest.next().await?;
                    return Some((item, Some(Follow::Store(rest))));
                }
                Follow::Spool(state) => state,
            };
            loop {
                let current = progress.borrow_and_update().clone();
                // A slow client must not hold the spool: once the file is
                // cached, the rest comes from the store. The store only fails
                // on its first read; the spool goes once the store gave bytes,
                // and stays the source otherwise.
                if from_store && current.cached && read < end {
                    let first = match store.read(&inflight.blob, read..end).await {
                        Ok(rest) => {
                            let mut rest = rest.map_err(std::io::Error::other).boxed();
                            match rest.next().await {
                                Some(Ok(chunk)) => Ok((chunk, rest)),
                                Some(Err(e)) => Err(e),
                                None => Err(std::io::Error::other("empty cached file")),
                            }
                        }
                        Err(e) => Err(std::io::Error::other(e)),
                    };
                    match first {
                        Ok((chunk, rest)) => {
                            drop((inflight, progress, file));
                            return Some((Ok(chunk), Some(Follow::Store(rest))));
                        }
                        // Evicted meanwhile: the spool is still there.
                        Err(e) => {
                            log::warn!(
                                "reading cached {} failed, going on from the spool: {e}",
                                inflight.blob
                            );
                            from_store = false;
                        }
                    }
                }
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
                            (
                                Ok(chunk),
                                Some(Follow::Spool((inflight, progress, file, next, from_store))),
                            )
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
                            return Some((
                                Err(std::io::Error::other("download interrupted")),
                                None,
                            ));
                        }
                    }
                }
            }
        }
    });
    Ok(body.boxed())
}

/// How long a download of `size` bytes may take: its size at the minimum
/// pace, plus a margin for slow starts, at most `max`.
fn allowed_time(
    size: u64,
    min_bytes: u64,
    window: std::time::Duration,
    max: std::time::Duration,
) -> std::time::Duration {
    let windows = u32::try_from(size.div_ceil(min_bytes.max(1))).unwrap_or(u32::MAX);
    window
        .saturating_mul(windows)
        .saturating_add(std::time::Duration::from_secs(300))
        .min(max)
}

/// When a download given up at `deadline` by the forge's time alone ends,
/// once the time our own writes took (`own`) is added back, at most at
/// `max_end`; and whether reaching it is the forge's doing: our own time
/// did not exceed what the cap left us, give or take a `window`.
fn upstream_end(
    deadline: tokio::time::Instant,
    own: std::time::Duration,
    max_end: tokio::time::Instant,
    window: std::time::Duration,
) -> (tokio::time::Instant, bool) {
    let cap = max_end.max(deadline);
    let end = (deadline + own).min(cap);
    (end, own <= (cap - deadline) + window)
}

/// The pace of a download, over the time spent waiting for the forge
/// only: writing to the spool or the store is not the forge's slowness.
struct Pace {
    min_bytes: u64,
    window: std::time::Duration,
    waited: std::time::Duration,
    bytes: u64,
    /// Since the body started.
    total_waited: std::time::Duration,
    total_bytes: u64,
    /// Windows in a row after which the rest could not arrive in time.
    late: u8,
}

impl Pace {
    fn new((min_bytes, window): (u64, std::time::Duration)) -> Self {
        Self {
            min_bytes,
            window,
            waited: std::time::Duration::ZERO,
            bytes: 0,
            total_waited: std::time::Duration::ZERO,
            total_bytes: 0,
            late: 0,
        }
    }

    /// How long to wait for the forge before judging the window.
    fn left(&self) -> std::time::Duration {
        self.window.saturating_sub(self.waited)
    }

    /// The forge took `waited` to send `bytes`; `remaining` bytes are
    /// still to come, within `time_left`.
    fn waited(
        &mut self,
        waited: std::time::Duration,
        bytes: u64,
        (remaining, time_left): (u64, std::time::Duration),
    ) -> Result<(), String> {
        self.waited += waited;
        self.bytes += bytes;
        self.total_waited += waited;
        self.total_bytes += bytes;
        if self.waited < self.window {
            return Ok(());
        }
        if self.bytes < self.min_bytes {
            return Err(format!(
                "too slow: {} bytes in {} s",
                self.bytes,
                self.window.as_secs()
            ));
        }
        // An announced size the average pace cannot bring in time, two
        // windows in a row: given up then, not after holding its slot and
        // its reserved space to the end. One slow window (a hiccup, a link
        // shared with other downloads) is forgiven, unless it falls short
        // fourfold: a size announced far beyond what is sent goes at once.
        let needed = u128::from(remaining).saturating_mul(self.total_waited.as_nanos());
        let within = u128::from(self.total_bytes).saturating_mul(time_left.as_nanos());
        let late = needed > within;
        self.late = if late { self.late + 1 } else { 0 };
        if self.late >= 2 || needed > within.saturating_mul(4) {
            return Err(format!(
                "too slow to finish in time: {} bytes in {} s, {remaining} bytes left",
                self.total_bytes,
                self.total_waited.as_secs()
            ));
        }
        self.waited = std::time::Duration::ZERO;
        self.bytes = 0;
        Ok(())
    }
}

/// Downloads given up lately, by when they may be tried again.
type Failures = Arc<Mutex<HashMap<InflightKey, tokio::time::Instant>>>;

/// Downloads remembered as failed at once, at most.
const MAX_FAILURES: usize = 4096;

/// Seconds, rounded up, until the download `key` may be tried again; None
/// when it may now.
fn failed_lately(failures: &Failures, key: &InflightKey) -> Option<u64> {
    let now = tokio::time::Instant::now();
    let until = *lock(failures).get(key)?;
    let left = until.checked_duration_since(now)?;
    Some(
        u64::try_from(left.as_millis().div_ceil(1000))
            .unwrap_or(u64::MAX)
            .max(1),
    )
}

/// Remembers `key` as failed until `until`, forgetting the expired ones,
/// and the soonest to expire past `max`.
fn remember_failure(
    failures: &Failures,
    key: InflightKey,
    until: tokio::time::Instant,
    max: usize,
) {
    let now = tokio::time::Instant::now();
    if until <= now {
        return;
    }
    let mut map = lock(failures);
    map.retain(|_, until| *until > now);
    while map.len() >= max {
        let Some(soonest) = map
            .iter()
            .min_by_key(|(_, until)| **until)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        map.remove(&soonest);
    }
    map.insert(key, until);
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
    slot: Slot,
    /// At least this many bytes over each window of this length.
    min_rate: (u64, std::time::Duration),
    /// When the download, its opening included, is given up, before the
    /// time our own writes took is added back.
    deadline: tokio::time::Instant,
    /// The latest the download may end, whoever is slow.
    max_end: tokio::time::Instant,
    /// When an opening that sent no body yet is given up.
    open_by: tokio::time::Instant,
    cleanups: Arc<Semaphore>,
    failures: Failures,
    backoff: std::time::Duration,
}

impl Fill {
    /// Not tried again from this origin for a while.
    fn failed(&self) {
        remember_failure(
            &self.failures,
            self.inflight_key.clone(),
            tokio::time::Instant::now() + self.backoff,
            MAX_FAILURES,
        );
    }

    async fn run(
        mut self,
        mut upstream: BoxStream<'static, Result<Bytes, ForgeError>>,
        writer: shelf_storage::BlobWriter,
        mut spool: tokio::fs::File,
        progress: watch::Sender<Progress>,
        inflight: Arc<Inflight>,
        // Time our own store took so far: added back to the forge's.
        mut own: std::time::Duration,
    ) {
        let mut hasher = Sha256::new();
        let mut received: u64 = 0;
        // A storage failure only stops the caching: clients still get the
        // file from the spool.
        let mut writer = Some(writer);
        // Given up for its pace, its time or its size: the host's doing.
        let mut hostile = false;
        let outcome: Result<(), String> = async {
            let mut pace = Pace::new(self.min_rate);
            loop {
                let started = tokio::time::Instant::now();
                let (end, forge_only) =
                    upstream_end(self.deadline, own, self.max_end, self.min_rate.1);
                if started >= end {
                    hostile = forge_only;
                    return Err("took too long".into());
                }
                let wait = pace.left().min(end - started);
                let next = tokio::time::timeout(wait, upstream.next()).await;
                let bytes = match &next {
                    Ok(Some(Ok(chunk))) => chunk.len() as u64,
                    _ => 0,
                };
                let now = tokio::time::Instant::now();
                let still = (
                    self.size.saturating_sub(received + bytes),
                    end.saturating_duration_since(now),
                );
                pace.waited(now - started, bytes, still).inspect_err(|_| hostile = true)?;
                let Ok(next) = next else { continue };
                let Some(chunk) = next else { break };
                let chunk = chunk.map_err(|e| format!("download: {e}"))?;
                received += chunk.len() as u64;
                if received > self.size {
                    hostile = true;
                    return Err(format!("larger than the announced {} bytes", self.size));
                }
                hasher.update(&chunk);
                // A spool write that never returns must not outlast the
                // download.
                let writing = tokio::time::Instant::now();
                tokio::time::timeout_at(end, async {
                    spool.write_all(&chunk).await?;
                    spool.flush().await
                })
                .await
                .map_err(|_| "took too long".to_owned())?
                .map_err(|e| format!("spool: {e}"))?;
                own += writing.elapsed();
                progress.send_modify(|p| p.written = received);
                self.slot.written(chunk.len() as u64);
                if let Some(w) = writer.as_mut() {
                    let writing = tokio::time::Instant::now();
                    let written = tokio::time::timeout(self.store_timeout, w.write(chunk)).await;
                    own += writing.elapsed();
                    let failure = match written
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
        let mut cached = false;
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
                        .commit_cache_entry(
                            &self.sha256,
                            self.size,
                            &self.key,
                            &(&self.inflight_key.1).into(),
                            Utc::now(),
                        )
                        .await
                    {
                        Ok(entry) if entry.storage_key == self.key => {
                            log::info!("cached {} ({} bytes)", self.sha256, self.size);
                            true
                        }
                        // The same bytes were cached first: this origin now
                        // shares them.
                        Ok(_) => false,
                        Err(e) => {
                            log::error!("indexing cached {} failed: {e}", self.sha256);
                            false
                        }
                    };
                if !stored {
                    self.prove_cached().await;
                }
                cached = kept;
                // Verified: clients may trust what they got.
                (Ok(()), (!kept).then_some(None))
            }
            (Ok(()), None) => {
                self.prove_cached().await;
                (Ok(()), None)
            }
            (Err(reason), writer) => {
                log::warn!("not caching {}: {reason}", self.sha256);
                // A writer already discarded mid-file is not discarded again.
                (Err(reason), writer.map(Some))
            }
        };
        if hostile {
            self.failed();
        }
        if outcome.is_ok() {
            // Verified: the origin gives this file after all.
            lock(&self.failures).remove(&self.inflight_key);
        }
        // Later requests go to the cache (or start a new download).
        forget(&self.inflight, &self.inflight_key, &inflight);
        // Clients end on an error unless the bytes were verified.
        progress.send_modify(|p| {
            p.cached = cached;
            p.done = Some(outcome);
        });
        drop(inflight);
        if let Some(writer) = discard {
            self.discard_later(writer);
        }
    }

    /// Verified but not stored: this origin may still share the copy already
    /// cached, if any.
    async fn prove_cached(&self) {
        let origin = (&self.inflight_key.1).into();
        if let Err(e) = self
            .index
            .add_cache_proof(&self.sha256, &origin, Utc::now())
            .await
        {
            log::warn!("recording the proof of {} failed: {e}", self.sha256);
        }
    }

    /// Removes this download's blob (aborting its writer if given) in the
    /// background, within `DISCARD_TIMEOUT`: a store that never answers
    /// holds neither the download nor its clients. The key is this
    /// download's own, never another's. Removals waiting on a store that
    /// stopped answering are bounded: past them, the blob is left to the
    /// sweep (and an S3 upload to the bucket's lifecycle rule).
    fn discard_later(&self, writer: Option<shelf_storage::BlobWriter>) {
        let (store, key) = (self.store.clone(), self.key.clone());
        let Ok(permit) = self.cleanups.clone().try_acquire_owned() else {
            log::warn!("too many partial blobs being removed: {key} is left to the sweep");
            return;
        };
        tokio::spawn(async move {
            let _permit = permit;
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Failures, Pace, allowed_time, failed_lately, remember_failure, upstream_end};

    #[test]
    fn our_own_slowness_is_added_back_and_never_blamed_on_the_forge() {
        let now = tokio::time::Instant::now();
        let deadline = now + Duration::from_secs(60);
        let max_end = now + Duration::from_secs(600);
        let window = Duration::from_secs(60);
        assert_eq!(
            upstream_end(deadline, Duration::ZERO, max_end, window),
            (deadline, true)
        );
        // A store that took 2 minutes gives the forge 2 more.
        let (end, forge) = upstream_end(deadline, Duration::from_secs(120), max_end, window);
        assert_eq!((end, forge), (deadline + Duration::from_secs(120), true));
        // Past the cap by more than a window, the end is ours: no backoff.
        let (end, forge) = upstream_end(deadline, Duration::from_secs(900), max_end, window);
        assert_eq!((end, forge), (max_end, false));
        // A large file whose deadline is the cap: a millisecond of ours, or
        // up to a window, still leaves the end to the forge.
        let (end, forge) = upstream_end(max_end, Duration::from_millis(1), max_end, window);
        assert_eq!((end, forge), (max_end, true));
        let (_, forge) = upstream_end(max_end, Duration::from_secs(61), max_end, window);
        assert!(!forge);
    }

    #[test]
    fn failures_are_remembered_for_a_while_and_bounded() {
        let failures = Failures::default();
        let key = |sha: &str| {
            (
                sha.to_owned(),
                shelf_forge::SourceOrigin::new(Default::default(), "o", "r"),
            )
        };
        let later = tokio::time::Instant::now() + Duration::from_millis(1500);
        remember_failure(&failures, key("a"), later, 2);
        // Rounded up (2), or 1 on a machine slow enough to take half a
        // second between the two lines.
        let secs = failed_lately(&failures, &key("a")).unwrap();
        assert!((1..=2).contains(&secs), "{secs}");
        assert_eq!(failed_lately(&failures, &key("b")), None);
        let soon = tokio::time::Instant::now() + Duration::from_secs(1);
        remember_failure(&failures, key("b"), later + Duration::from_secs(60), 2);
        remember_failure(&failures, key("c"), soon + Duration::from_secs(60), 2);
        // Two at most: the soonest to expire went.
        assert_eq!(failures.lock().unwrap().len(), 2);
        assert_eq!(failed_lately(&failures, &key("a")), None);
        let past = tokio::time::Instant::now();
        remember_failure(&failures, key("d"), past, 2);
        assert_eq!(failed_lately(&failures, &key("d")), None, "expired");
    }

    #[test]
    fn a_download_has_the_time_its_size_needs_at_the_minimum_pace() {
        let minute = Duration::from_secs(60);
        let cap = Duration::from_secs(6 * 3600);
        assert_eq!(
            allowed_time(10 << 20, 1 << 20, minute, cap),
            Duration::from_secs(15 * 60)
        );
        assert_eq!(allowed_time(1 << 40, 1 << 20, minute, cap), cap);
        assert_eq!(
            allowed_time(0, 1 << 20, minute, cap),
            Duration::from_secs(300)
        );
    }

    #[test]
    fn only_the_time_spent_waiting_for_the_forge_counts() {
        let mut pace = Pace::new((1000, Duration::from_secs(60)));
        // A fast forge, then a store stalling longer than the window between
        // two chunks: only the waits are counted.
        for _ in 0..10 {
            pace.waited(Duration::from_millis(10), 500, ANY).unwrap();
        }
        assert!(pace.left() > Duration::from_secs(59));
        pace.waited(Duration::from_secs(60), 600, ANY).unwrap();
        assert_eq!(pace.left(), Duration::from_secs(60), "a new window");
    }

    #[test]
    fn a_window_short_of_bytes_is_too_slow() {
        let mut pace = Pace::new((1000, Duration::from_secs(60)));
        pace.waited(Duration::from_secs(30), 400, ANY).unwrap();
        let err = pace.waited(Duration::from_secs(30), 400, ANY).unwrap_err();
        assert!(err.contains("too slow"), "{err}");
    }

    /// Nothing left, all the time in the world.
    const ANY: (u64, Duration) = (0, Duration::MAX);

    #[test]
    fn a_pace_that_cannot_bring_the_rest_in_time_is_given_up() {
        let minute = Duration::from_secs(60);
        // 2 MiB a minute, above the 1 MiB floor: 6 MiB more fit in 5
        // minutes, 20 MiB do not, two windows in a row.
        let mut pace = Pace::new((1 << 20, minute));
        pace.waited(minute, 2 << 20, (6 << 20, 5 * minute)).unwrap();
        pace.waited(minute, 2 << 20, (20 << 20, 5 * minute))
            .unwrap();
        let err = pace
            .waited(minute, 2 << 20, (18 << 20, 4 * minute))
            .unwrap_err();
        assert!(err.contains("finish in time"), "{err}");
    }

    #[test]
    fn one_slow_window_on_the_average_is_forgiven() {
        let minute = Duration::from_secs(60);
        // 40 MiB a minute for 10 minutes, then a 2 MiB minute: the average
        // still brings the remaining 600 MiB within 30 minutes.
        let mut pace = Pace::new((1 << 20, minute));
        for _ in 0..10 {
            pace.waited(minute, 40 << 20, (600 << 20, 30 * minute))
                .unwrap();
        }
        pace.waited(minute, 2 << 20, (600 << 20, 30 * minute))
            .unwrap();
        // A slow minute that the average cannot absorb, but only once.
        pace.waited(minute, 2 << 20, (2000 << 20, 30 * minute))
            .unwrap();
        pace.waited(minute, 40 << 20, (600 << 20, 30 * minute))
            .unwrap();
    }

    #[test]
    fn a_floor_trickle_against_a_huge_size_is_given_up_at_the_first_window() {
        let minute = Duration::from_secs(60);
        let mut pace = Pace::new((1 << 20, minute));
        let huge = 100 << 30;
        let err = pace
            .waited(minute, 1 << 20, (huge, 360 * minute))
            .unwrap_err();
        assert!(err.contains("finish in time"), "{err}");
    }

    #[test]
    fn a_marginal_gap_gets_a_second_window_a_gross_one_does_not() {
        let minute = Duration::from_secs(60);
        // 1 MiB/min with 30 MiB left in 10 minutes: three times short.
        let mut pace = Pace::new((1 << 20, minute));
        pace.waited(minute, 1 << 20, (30 << 20, 10 * minute))
            .unwrap();
        // Five times short: at once.
        let mut pace = Pace::new((1 << 20, minute));
        let err = pace
            .waited(minute, 1 << 20, (50 << 20, 10 * minute))
            .unwrap_err();
        assert!(err.contains("finish in time"), "{err}");
    }
}
