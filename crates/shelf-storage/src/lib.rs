//! Blob storage for the lazy binary cache: local disk or S3-compatible
//! object storage, behind one interface (OpenDAL).
//!
//! The store only holds bytes. Whether a stored file is a complete,
//! verified package is the cache index's business (`cache_entries`): a
//! file is served only once its entry exists, so a half-written or corrupt
//! upload is never visible.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use opendal::{ErrorKind, Operator, services};

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("storage configuration: {0}")]
    Config(String),
    #[error("storage error: {0}")]
    Backend(#[from] opendal::Error),
    #[error("storage unavailable after repeated failures, tried again in {} s", retry_secs(*.0))]
    Unavailable(Duration),
}

impl StorageError {
    /// Seconds to wait before asking again, when the store is cut off.
    pub fn retry_after(&self) -> Option<u64> {
        match self {
            Self::Unavailable(left) => Some(retry_secs(*left)),
            _ => None,
        }
    }
}

fn retry_secs(left: Duration) -> u64 {
    left.as_secs_f64().ceil().max(1.0) as u64
}

/// Where the cache lives.
#[derive(Clone, PartialEq, Eq)]
pub enum StorageConfig {
    /// A directory on the local disk.
    Fs { root: PathBuf },
    /// An S3-compatible bucket (AWS, MinIO, Garage…). Credentials fall back
    /// to the usual AWS environment and files when not given.
    S3 {
        bucket: String,
        region: Option<String>,
        endpoint: Option<String>,
        prefix: String,
        access_key_id: Option<String>,
        secret_access_key: Option<String>,
    },
    /// In memory, for tests.
    Memory,
}

/// Never prints credentials.
impl std::fmt::Debug for StorageConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.describe())
    }
}

impl StorageConfig {
    /// Human-readable location, without credentials.
    pub fn describe(&self) -> String {
        match self {
            Self::Fs { root } => format!("fs:{}", root.display()),
            Self::S3 {
                bucket,
                prefix,
                endpoint,
                ..
            } => match endpoint {
                Some(e) => format!("s3://{bucket}/{prefix} ({e})"),
                None => format!("s3://{bucket}/{prefix}"),
            },
            Self::Memory => "memory".to_owned(),
        }
    }
}

/// Longest a store call (a whole call with its retries, or one read or
/// write of a stream) may take: a stalled store fails instead of hanging.
pub const STORE_TIMEOUT: Duration = Duration::from_secs(60);

/// Consecutive failures of an S3 store after which calls fail at once,
/// for `BREAKER_COOL_DOWN`.
pub const BREAKER_THRESHOLD: u32 = 5;
pub const BREAKER_COOL_DOWN: Duration = Duration::from_secs(30);

/// A circuit breaker: past `threshold` consecutive failures, calls fail
/// without reaching the store until `cool_down` has passed; then a single
/// call goes through, which closes it if the store answers and opens it
/// again otherwise.
struct Breaker {
    threshold: u32,
    cool_down: Duration,
    failures: AtomicU32,
    open_until: Mutex<Option<Instant>>,
    trial: AtomicBool,
}

impl Breaker {
    fn new(threshold: u32, cool_down: Duration) -> Self {
        Self {
            threshold,
            cool_down,
            failures: AtomicU32::new(0),
            open_until: Mutex::new(None),
            trial: AtomicBool::new(false),
        }
    }

    fn open_until(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        self.open_until.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn check(&self) -> Result<(), StorageError> {
        if self.failures.load(Ordering::Relaxed) < self.threshold {
            return Ok(());
        }
        let now = Instant::now();
        let mut open_until = self.open_until();
        match *open_until {
            Some(until) if until > now => Err(StorageError::Unavailable(until - now)),
            _ => {
                *open_until = Some(now + self.cool_down);
                self.trial.store(true, Ordering::Relaxed);
                Ok(())
            }
        }
    }

    /// Time left while cut off, without taking the trial call.
    fn cut_off(&self) -> Option<Duration> {
        if self.failures.load(Ordering::Relaxed) < self.threshold {
            return None;
        }
        let until = (*self.open_until())?;
        until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
    }

    /// Only a store that did not answer (or asks to slow down) counts:
    /// an absent key or a refusal is an answer.
    fn counts(error: &opendal::Error) -> bool {
        matches!(error.kind(), ErrorKind::Unexpected | ErrorKind::RateLimited)
    }

    fn failed(&self) {
        let failures = self
            .failures
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        if failures >= self.threshold {
            if failures == self.threshold {
                log::warn!(
                    "storage failed {failures} times in a row: calls fail at once for {} s",
                    self.cool_down.as_secs()
                );
            } else if self.trial.swap(false, Ordering::Relaxed) {
                log::warn!(
                    "storage still failing after {} s: calls fail at once for {} s more",
                    self.cool_down.as_secs(),
                    self.cool_down.as_secs()
                );
            }
            *self.open_until() = Some(Instant::now() + self.cool_down);
        }
    }

    fn answered(&self) {
        self.trial.store(false, Ordering::Relaxed);
        if self.failures.swap(0, Ordering::Relaxed) >= self.threshold {
            *self.open_until() = None;
            log::info!("storage answers again");
        }
    }
}

#[derive(Clone, Default)]
struct Guard(Option<Arc<Breaker>>);

impl Guard {
    fn check(&self) -> Result<(), StorageError> {
        self.0.as_ref().map_or(Ok(()), |b| b.check())
    }

    /// For a call that reached the store: its outcome counts either way.
    fn answered<T>(&self, result: opendal::Result<T>) -> Result<T, StorageError> {
        match (&self.0, &result) {
            (Some(breaker), Ok(_)) => breaker.answered(),
            (Some(breaker), Err(e)) if Breaker::counts(e) => breaker.failed(),
            (Some(breaker), Err(_)) => breaker.answered(),
            (None, _) => {}
        }
        Ok(result?)
    }

    /// For a call that may not reach the store (lazy, or buffered): only
    /// its failure counts.
    fn attempted<T>(&self, result: opendal::Result<T>) -> Result<T, StorageError> {
        if let (Some(breaker), Err(e)) = (&self.0, &result)
            && Breaker::counts(e)
        {
            breaker.failed();
        }
        Ok(result?)
    }
}

/// The blob store of the binary cache.
#[derive(Clone)]
pub struct BlobStore {
    op: Operator,
    description: String,
    guard: Guard,
}

impl BlobStore {
    pub fn open(config: &StorageConfig) -> Result<Self, StorageError> {
        Self::open_with(config, STORE_TIMEOUT, BREAKER_THRESHOLD, BREAKER_COOL_DOWN)
    }

    /// As `open`, with its own timeout and circuit breaker settings: for tests.
    #[doc(hidden)]
    pub fn open_with(
        config: &StorageConfig,
        timeout: Duration,
        threshold: u32,
        cool_down: Duration,
    ) -> Result<Self, StorageError> {
        // Tokio executor and reqwest transport for the HTTP services (S3);
        // idempotent.
        opendal::install_default();
        let op = match config {
            StorageConfig::Fs { root } => {
                std::fs::create_dir_all(root).map_err(|e| {
                    StorageError::Config(format!("cannot create {}: {e}", root.display()))
                })?;
                let root = root.to_str().ok_or_else(|| {
                    StorageError::Config(format!("not a UTF-8 path: {}", root.display()))
                })?;
                Operator::new(services::Fs::default().root(root))?
            }
            StorageConfig::S3 {
                bucket,
                region,
                endpoint,
                prefix,
                access_key_id,
                secret_access_key,
            } => {
                let mut builder = services::S3::default()
                    .bucket(bucket)
                    .root(&format!("/{}", prefix.trim_matches('/')));
                if let Some(region) = region {
                    builder = builder.region(region);
                }
                if let Some(endpoint) = endpoint {
                    builder = builder.endpoint(endpoint);
                }
                if let Some(key) = access_key_id {
                    builder = builder.access_key_id(key);
                }
                if let Some(secret) = secret_access_key {
                    builder = builder.secret_access_key(secret);
                }
                // Object stores fail transiently: retry with backoff.
                Operator::new(builder)?.layer(opendal::layers::RetryLayer::new())
            }
            StorageConfig::Memory => Operator::new(services::Memory::default())?,
        };
        // After the retries: bounds a call as a whole, and never replays a
        // write cut short.
        let op = op.layer(
            opendal::layers::TimeoutLayer::new()
                .with_timeout(timeout)
                .with_io_timeout(timeout),
        );
        // A local disk that fails (when full, say) still reads: only a
        // remote store is cut off.
        let guard = match config {
            StorageConfig::S3 { .. } => Guard(Some(Arc::new(Breaker::new(threshold, cool_down)))),
            _ => Guard::default(),
        };
        Ok(Self {
            op,
            description: config.describe(),
            guard,
        })
    }

    pub fn describe(&self) -> &str {
        &self.description
    }

    /// Time left while the store is cut off by its circuit breaker.
    pub fn cut_off(&self) -> Option<Duration> {
        self.guard.0.as_ref().and_then(|b| b.cut_off())
    }

    /// Size of a stored blob, None when absent.
    pub async fn size(&self, key: &str) -> Result<Option<u64>, StorageError> {
        self.guard.check()?;
        match self.guard.answered(self.op.stat(key).await) {
            Ok(meta) => Ok(Some(meta.content_length())),
            Err(StorageError::Backend(e)) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// A writer for `key`: bytes go out as they are written, the blob
    /// exists once `finish` returns.
    pub async fn writer(&self, key: &str) -> Result<BlobWriter, StorageError> {
        self.guard.check()?;
        Ok(BlobWriter {
            inner: self.guard.attempted(self.op.writer(key).await)?,
            written: 0,
            guard: self.guard.clone(),
        })
    }

    /// The bytes of `range` of a blob, as a stream.
    pub async fn read(
        &self,
        key: &str,
        range: Range<u64>,
    ) -> Result<impl Stream<Item = Result<Bytes, StorageError>> + Send + use<>, StorageError> {
        self.guard.check()?;
        let reader = self.guard.attempted(self.op.reader(key).await)?;
        let stream = self
            .guard
            .attempted(reader.into_bytes_stream(range).await)?;
        let guard = self.guard.clone();
        let mut first = true;
        Ok(stream.map(move |chunk| match chunk {
            Ok(bytes) => {
                if std::mem::take(&mut first) {
                    let _ = guard.answered(Ok(()));
                }
                Ok(bytes)
            }
            Err(e) => guard.answered::<Bytes>(Err(from_io(e))),
        }))
    }

    /// The whole blob in memory (tests, small files).
    pub async fn read_all(&self, key: &str) -> Result<Vec<u8>, StorageError> {
        let size = self.size(key).await?.unwrap_or(0);
        let mut out = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
        let mut stream = std::pin::pin!(self.read(key, 0..size).await?);
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk?);
        }
        Ok(out)
    }

    /// Removes a blob; absent is fine.
    pub async fn delete(&self, key: &str) -> Result<(), StorageError> {
        self.guard.check()?;
        self.guard.answered(self.op.delete(key).await)
    }

    /// The blobs whose keys start with `prefix`, with when they were last
    /// written when the store tells.
    pub async fn list(
        &self,
        prefix: &str,
    ) -> Result<Vec<(String, Option<std::time::SystemTime>)>, StorageError> {
        self.guard.check()?;
        Ok(self
            .guard
            .answered(self.op.list_with(prefix).recursive(true).await)?
            .into_iter()
            .filter(|entry| entry.metadata().mode() == opendal::EntryMode::FILE)
            .map(|entry| {
                let modified = entry.metadata().last_modified().map(Into::into);
                (entry.path().to_owned(), modified)
            })
            .collect())
    }
}

/// The store's error behind a stream's, its kind kept.
fn from_io(e: std::io::Error) -> opendal::Error {
    match e
        .into_inner()
        .map(|inner| inner.downcast::<opendal::Error>())
    {
        Some(Ok(e)) => *e,
        Some(Err(other)) => opendal::Error::new(ErrorKind::Unexpected, other.to_string()),
        None => opendal::Error::new(ErrorKind::Unexpected, "read failed"),
    }
}

/// Where a package file lives in the store.
pub fn package_key(sha256: &str) -> String {
    format!("packages/{}/{sha256}", &sha256[..2.min(sha256.len())])
}

/// Where a package Forgeshelf built lives in the store: apart from the
/// cache, which evicts, since a built package cannot be downloaded again.
pub fn built_key(sha256: &str) -> String {
    format!("built/{}/{sha256}", &sha256[..2.min(sha256.len())])
}

pub struct BlobWriter {
    inner: opendal::Writer,
    written: u64,
    guard: Guard,
}

impl BlobWriter {
    pub async fn write(&mut self, chunk: Bytes) -> Result<(), StorageError> {
        self.written += chunk.len() as u64;
        self.guard.attempted(self.inner.write(chunk).await)
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    /// Completes the blob.
    pub async fn finish(mut self) -> Result<u64, StorageError> {
        self.guard.answered(self.inner.close().await)?;
        Ok(self.written)
    }

    /// Gives up: nothing (or a partial object the caller deletes) is left.
    /// Not counted by the breaker: it follows a failure already counted.
    pub async fn abort(mut self) -> Result<(), StorageError> {
        Ok(self.inner.abort().await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An S3 endpoint that accepts connections and never answers.
    async fn stalled_s3() -> StorageConfig {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((conn, _)) = listener.accept().await {
                held.push(conn);
            }
        });
        StorageConfig::S3 {
            bucket: "stalled".into(),
            region: Some("us-east-1".into()),
            endpoint: Some(format!("http://{addr}")),
            prefix: String::new(),
            access_key_id: Some("key".into()),
            secret_access_key: Some("secret".into()),
        }
    }

    #[tokio::test]
    async fn a_stalled_store_times_out() {
        let store = BlobStore::open_with(
            &stalled_s3().await,
            Duration::from_millis(300),
            BREAKER_THRESHOLD,
            BREAKER_COOL_DOWN,
        )
        .unwrap();
        let started = Instant::now();
        assert!(store.size("some/key").await.is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn a_failing_store_is_cut_off_for_a_while() {
        let store = BlobStore::open_with(
            &stalled_s3().await,
            Duration::from_millis(200),
            2,
            Duration::from_secs(3600),
        )
        .unwrap();
        for _ in 0..2 {
            assert!(matches!(
                store.size("k").await,
                Err(StorageError::Backend(_))
            ));
        }
        let started = Instant::now();
        assert!(matches!(
            store.delete("k").await,
            Err(StorageError::Unavailable(_))
        ));
        assert!(matches!(
            store.writer("k").await,
            Err(StorageError::Unavailable(_))
        ));
        assert!(started.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn the_breaker_lets_one_trial_through_after_its_cool_down() {
        let guard = Guard(Some(Arc::new(Breaker::new(2, Duration::from_millis(50)))));
        let down =
            || -> opendal::Result<()> { Err(opendal::Error::new(ErrorKind::Unexpected, "down")) };
        let absent =
            || -> opendal::Result<()> { Err(opendal::Error::new(ErrorKind::NotFound, "absent")) };
        let _ = guard.answered(down());
        let _ = guard.answered(absent());
        let _ = guard.answered(down());
        assert!(guard.check().is_ok(), "an answer resets the count");
        let _ = guard.answered(down());
        let _ = guard.attempted(Ok(()));
        assert!(
            matches!(guard.check(), Err(StorageError::Unavailable(_))),
            "a call that may not reach the store does not close it"
        );
        assert!(guard.0.as_ref().unwrap().cut_off().is_some());
        std::thread::sleep(Duration::from_millis(60));
        assert!(guard.0.as_ref().unwrap().cut_off().is_none());
        assert!(
            guard.check().is_ok(),
            "one trial after the cool-down, peeking left it"
        );
        assert!(guard.check().is_err(), "and only one");
        let _ = guard.answered(down());
        assert!(guard.check().is_err(), "a failed trial opens it again");
        std::thread::sleep(Duration::from_millis(60));
        assert!(guard.check().is_ok());
        let _ = guard.answered(Ok(()));
        assert!(guard.check().is_ok());
        assert!(guard.check().is_ok());
        assert!(guard.0.as_ref().unwrap().open_until().is_none());
    }

    #[tokio::test]
    async fn a_trial_that_only_buffers_keeps_the_store_cut_off() {
        let store = BlobStore::open_with(
            &stalled_s3().await,
            Duration::from_millis(200),
            2,
            Duration::from_millis(300),
        )
        .unwrap();
        for _ in 0..2 {
            assert!(store.size("k").await.is_err());
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
        let mut writer = store.writer("k").await.unwrap();
        writer.write(Bytes::from_static(b"buffered")).await.unwrap();
        assert!(matches!(
            store.size("k").await,
            Err(StorageError::Unavailable(_))
        ));
    }

    #[test]
    fn a_missing_file_read_does_not_count() {
        let breaker = Breaker::new(1, Duration::from_secs(60));
        let guard = Guard(Some(Arc::new(breaker)));
        let io = std::io::Error::from(opendal::Error::new(ErrorKind::NotFound, "gone"));
        let _ = guard.answered::<()>(Err(from_io(io)));
        assert!(guard.check().is_ok());
    }
}
