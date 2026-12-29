//! Blob storage for the lazy binary cache: local disk or S3-compatible
//! object storage, behind one interface (OpenDAL).
//!
//! The store only holds bytes. Whether a stored file is a complete,
//! verified package is the cache index's business (`cache_entries`): a
//! file is served only once its entry exists, so a half-written or corrupt
//! upload is never visible.

use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{Stream, StreamExt, TryStreamExt};
use opendal::{ErrorKind, Operator, services};

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("storage configuration: {0}")]
    Config(String),
    #[error("storage error: {0}")]
    Backend(#[from] opendal::Error),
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

/// The blob store of the binary cache.
#[derive(Clone)]
pub struct BlobStore {
    op: Operator,
    description: String,
}

impl BlobStore {
    pub fn open(config: &StorageConfig) -> Result<Self, StorageError> {
        Self::open_with_timeout(config, STORE_TIMEOUT)
    }

    fn open_with_timeout(config: &StorageConfig, timeout: Duration) -> Result<Self, StorageError> {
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
        Ok(Self {
            op,
            description: config.describe(),
        })
    }

    pub fn describe(&self) -> &str {
        &self.description
    }

    /// Size of a stored blob, None when absent.
    pub async fn size(&self, key: &str) -> Result<Option<u64>, StorageError> {
        match self.op.stat(key).await {
            Ok(meta) => Ok(Some(meta.content_length())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// A writer for `key`: bytes go out as they are written, the blob
    /// exists once `finish` returns.
    pub async fn writer(&self, key: &str) -> Result<BlobWriter, StorageError> {
        Ok(BlobWriter {
            inner: self.op.writer(key).await?,
            written: 0,
        })
    }

    /// The bytes of `range` of a blob, as a stream.
    pub async fn read(
        &self,
        key: &str,
        range: Range<u64>,
    ) -> Result<impl Stream<Item = Result<Bytes, StorageError>> + Send + use<>, StorageError> {
        let stream = self.op.reader(key).await?.into_bytes_stream(range).await?;
        Ok(stream.map_err(|e| {
            StorageError::Backend(opendal::Error::new(ErrorKind::Unexpected, e.to_string()))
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
        Ok(self.op.delete(key).await?)
    }

    /// The blobs whose keys start with `prefix`, with when they were last
    /// written when the store tells.
    pub async fn list(
        &self,
        prefix: &str,
    ) -> Result<Vec<(String, Option<std::time::SystemTime>)>, StorageError> {
        Ok(self
            .op
            .list_with(prefix)
            .recursive(true)
            .await?
            .into_iter()
            .filter(|entry| entry.metadata().mode() == opendal::EntryMode::FILE)
            .map(|entry| {
                let modified = entry.metadata().last_modified().map(Into::into);
                (entry.path().to_owned(), modified)
            })
            .collect())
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
}

impl BlobWriter {
    pub async fn write(&mut self, chunk: Bytes) -> Result<(), StorageError> {
        self.written += chunk.len() as u64;
        Ok(self.inner.write(chunk).await?)
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    /// Completes the blob.
    pub async fn finish(mut self) -> Result<u64, StorageError> {
        self.inner.close().await?;
        Ok(self.written)
    }

    /// Gives up: nothing (or a partial object the caller deletes) is left.
    pub async fn abort(mut self) -> Result<(), StorageError> {
        Ok(self.inner.abort().await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_stalled_store_times_out() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((conn, _)) = listener.accept().await {
                held.push(conn);
            }
        });
        let config = StorageConfig::S3 {
            bucket: "stalled".into(),
            region: Some("us-east-1".into()),
            endpoint: Some(format!("http://{addr}")),
            prefix: String::new(),
            access_key_id: Some("key".into()),
            secret_access_key: Some("secret".into()),
        };
        let store = BlobStore::open_with_timeout(&config, Duration::from_millis(300)).unwrap();
        let started = std::time::Instant::now();
        assert!(store.size("some/key").await.is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
