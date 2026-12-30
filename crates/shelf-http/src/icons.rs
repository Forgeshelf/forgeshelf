//! Launcher icons of Android packages, extracted on their first request
//! (a few ranged reads of the APK) and kept in the blob store.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use shelf_core::model::PackageFormat;
use shelf_core::range::RangeError;
use shelf_core::release::Asset;
use shelf_core::repository::PackageMetaRepository;
use shelf_core::source::Source;
use shelf_forge::{Forge, SourceOrigin};
use shelf_storage::BlobStore;

use crate::cache::lock;

/// An icon to send.
pub struct IconFile {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum IconError {
    #[error("package not indexed yet")]
    NotIndexed,
    /// Other extractions hold the way, or the forge is too slow or
    /// failed lately: worth asking again after that many seconds.
    #[error("icon extraction busy or too slow")]
    Busy(u64),
    #[error(transparent)]
    Format(#[from] shelf_formats::FormatError),
    #[error(transparent)]
    Storage(shelf_storage::StorageError),
    #[error(transparent)]
    Index(#[from] shelf_core::repository::PersistenceError),
}

impl From<shelf_storage::StorageError> for IconError {
    fn from(e: shelf_storage::StorageError) -> Self {
        match e.retry_after() {
            Some(secs) => Self::Busy(secs),
            None => Self::Storage(e),
        }
    }
}

pub struct IconCache {
    store: BlobStore,
    forge: Arc<dyn Forge>,
    meta: Arc<dyn PackageMetaRepository>,
    /// One extraction per APK at a time: the others wait for its result.
    running: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    extractions: tokio::sync::Semaphore,
    /// How long a request waits for its turn, and how long one extraction
    /// may read the APK.
    wait: Duration,
    read: Duration,
    /// APKs the forge failed to give lately, by when they may be read again.
    failed: std::sync::Mutex<HashMap<String, tokio::time::Instant>>,
    retry_after: Duration,
}

/// When to ask again after waiting in vain for an extraction.
const BUSY_RETRY_SECS: u64 = 30;

/// Icons extracted at once: each reads up to 24 MiB of the APK.
const MAX_EXTRACTIONS: usize = 2;

/// Stored as the first byte: `0` no icon (remembered, not retried),
/// `1` PNG, `2` WebP.
const NO_ICON: u8 = 0;
const PNG: u8 = 1;
const WEBP: u8 = 2;

/// Each source's own: its file was read, not the digest's.
fn key(sha256: &str, source: uuid::Uuid) -> String {
    format!("icons/{}/{sha256}-{source}", &sha256[..2])
}

impl IconCache {
    pub fn new(
        store: BlobStore,
        forge: Arc<dyn Forge>,
        meta: Arc<dyn PackageMetaRepository>,
    ) -> Self {
        Self {
            store,
            forge,
            meta,
            running: std::sync::Mutex::default(),
            extractions: tokio::sync::Semaphore::new(MAX_EXTRACTIONS),
            wait: Duration::from_secs(10),
            read: Duration::from_secs(60),
            failed: std::sync::Mutex::default(),
            retry_after: Duration::from_secs(300),
        }
    }

    /// How long an APK the forge failed to give is not asked for again.
    #[must_use]
    pub fn with_retry_after(mut self, retry_after: Duration) -> Self {
        self.retry_after = retry_after;
        self
    }

    /// Seconds until an APK the forge failed to give lately may be read
    /// again; None when it may now.
    fn failed_lately(&self, key: &str) -> Option<u64> {
        let now = tokio::time::Instant::now();
        let mut failed = lock(&self.failed);
        failed.retain(|_, until| *until > now);
        failed.get(key).map(|until| {
            let left = (*until - now).as_millis().div_ceil(1000);
            u64::try_from(left).unwrap_or(u64::MAX).max(1)
        })
    }

    fn failed_now(&self, key: &str) {
        let until = tokio::time::Instant::now() + self.retry_after;
        lock(&self.failed).insert(key.to_owned(), until);
    }

    #[must_use]
    pub fn with_timeouts(mut self, wait: Duration, read: Duration) -> Self {
        self.wait = wait;
        self.read = read;
        self
    }

    /// The icon of an APK asset of `source`; None when it has none (or no
    /// bitmap one).
    pub async fn icon(
        &self,
        source: &Source,
        asset: &Asset,
    ) -> Result<Option<IconFile>, IconError> {
        if asset.format != PackageFormat::Apk {
            return Ok(None);
        }
        let key = key(&asset.sha256, source.id);
        if self.store.size(&key).await?.is_some() {
            return Ok(decode(self.store.read_all(&key).await?));
        }
        // Not on every request: each one would read the APK again.
        if let Some(secs) = self.failed_lately(&key) {
            return Err(IconError::Busy(secs));
        }
        let turn = lock(&self.running).entry(key.clone()).or_default().clone();
        // One wait for the turn: behind the same APK, then for a permit.
        let deadline = tokio::time::Instant::now() + self.wait;
        let result = match tokio::time::timeout_at(deadline, turn.lock()).await {
            Ok(_turn) => self.extract(source, asset, &key, deadline).await,
            Err(_) => Err(IconError::Busy(BUSY_RETRY_SECS)),
        };
        let mut running = lock(&self.running);
        if Arc::strong_count(&turn) == 2 {
            running.remove(&key);
        }
        result
    }

    async fn extract(
        &self,
        source: &Source,
        asset: &Asset,
        key: &str,
        deadline: tokio::time::Instant,
    ) -> Result<Option<IconFile>, IconError> {
        if self.store.size(key).await?.is_some() {
            return Ok(decode(self.store.read_all(key).await?));
        }
        // The request before in line may just have failed.
        if let Some(secs) = self.failed_lately(key) {
            return Err(IconError::Busy(secs));
        }
        let meta_key = shelf_formats::parser_versions()
            .asset_key(asset, source.id)
            .expect("APKs have a parser");
        let data = self
            .meta
            .package_meta(&meta_key)
            .await?
            .ok_or(IconError::NotIndexed)?;
        let meta = serde_json::from_str::<serde_json::Value>(&data).unwrap_or_default();
        // Indexing hashes the icon it finds: without a hash the index lists
        // none, and reading the APK again would find none either.
        if meta["iconResource"].is_u64() && !meta["iconSha256"].is_string() {
            return Ok(None);
        }
        let icon_resource = meta["iconResource"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok());
        let icon = match icon_resource {
            Some(id) => {
                let _permit = tokio::time::timeout_at(deadline, self.extractions.acquire())
                    .await
                    .map_err(|_| IconError::Busy(BUSY_RETRY_SECS))?
                    .expect("never closed");
                let reader = self
                    .forge
                    .range_reader(&SourceOrigin::from(source), &asset.download_url);
                let read = shelf_formats::apk::read_icon(&*reader, asset.size, id);
                let Ok(read) = tokio::time::timeout(self.read, read).await else {
                    self.failed_now(key);
                    return Err(IconError::Busy(self.retry_after.as_secs().max(1)));
                };
                match read {
                    Ok(icon) => icon,
                    // The forge refused or failed (a token outage): retried,
                    // a few minutes later.
                    Err(
                        e @ shelf_formats::FormatError::Range(
                            RangeError::Network(_) | RangeError::NotFound | RangeError::Protocol(_),
                        ),
                    ) => {
                        self.failed_now(key);
                        return Err(e.into());
                    }
                    // An APK that does not parse, or too large or short to,
                    // never will: remembered.
                    Err(e) => {
                        log::warn!("no icon for {}: {e}", asset.sha256);
                        None
                    }
                }
            }
            None => None,
        };
        let stored = match &icon {
            Some(i) => {
                let mut b = vec![if i.content_type() == "image/webp" {
                    WEBP
                } else {
                    PNG
                }];
                b.extend(&i.bytes);
                b
            }
            None => vec![NO_ICON],
        };
        let mut writer = self.store.writer(key).await?;
        writer.write(stored.clone().into()).await?;
        writer.finish().await?;
        Ok(decode(stored))
    }
}

fn decode(stored: Vec<u8>) -> Option<IconFile> {
    let (&kind, bytes) = stored.split_first()?;
    let content_type = match kind {
        PNG => "image/png",
        WEBP => "image/webp",
        _ => return None,
    };
    Some(IconFile {
        content_type,
        bytes: bytes.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::key;

    #[test]
    fn sources_never_share_an_icon() {
        let sha = "ab".repeat(32);
        let (a, b) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
        assert_ne!(key(&sha, a), key(&sha, b));
        assert!(key(&sha, a).starts_with("icons/ab/"));
    }
}
