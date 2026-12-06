//! The lazy binary cache: package files are downloaded from the forge on
//! their first request only, streamed to that client while they are written
//! to the store, and served from the store afterwards.
//!
//! A stored file becomes servable when its cache entry is committed, which
//! happens only after its size and SHA-256 matched the forge's: a partial or
//! corrupt download is deleted, never served.

use std::sync::Arc;

use bytes::Bytes;
use chrono::Utc;
use futures_util::stream::{self, BoxStream};
use futures_util::{StreamExt, TryStreamExt};
use sha2::{Digest, Sha256};
use shelf_core::release::Asset;
use shelf_core::repository::CacheRepository;
use shelf_forge::{Forge, ForgeError};
use shelf_storage::{BlobStore, package_key};
use tokio::sync::mpsc;

/// Chunks buffered for a slow client while the download goes on.
const CLIENT_BUFFER: usize = 16;

pub type Body = BoxStream<'static, Result<Bytes, std::io::Error>>;

/// A package file to send.
pub struct Served {
    pub size: u64,
    pub body: Body,
    /// Served from the cache (as opposed to downloaded for this request).
    pub hit: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("forge: {0}")]
    Forge(#[from] ForgeError),
    #[error("cache storage: {0}")]
    Storage(#[from] shelf_storage::StorageError),
    #[error("cache index: {0}")]
    Index(#[from] shelf_core::repository::PersistenceError),
}

pub struct PackageCache {
    store: BlobStore,
    forge: Arc<dyn Forge>,
    index: Arc<dyn CacheRepository>,
}

impl PackageCache {
    pub fn new(store: BlobStore, forge: Arc<dyn Forge>, index: Arc<dyn CacheRepository>) -> Self {
        Self {
            store,
            forge,
            index,
        }
    }

    /// The file of `asset`: from the cache, or downloaded and cached.
    pub async fn serve(&self, asset: &Asset) -> Result<Served, CacheError> {
        if let Some(served) = self.cached(asset).await? {
            return Ok(served);
        }
        self.download(asset).await
    }

    async fn cached(&self, asset: &Asset) -> Result<Option<Served>, CacheError> {
        let Some(entry) = self.index.find_cache_entry(&asset.sha256).await? else {
            return Ok(None);
        };
        // The blob may have been removed behind our back: forget the entry.
        if self.store.size(&entry.storage_key).await? != Some(entry.size) {
            log::warn!(
                "cached {} is missing or truncated: downloading again",
                entry.sha256
            );
            self.index.delete_cache_entry(&entry.sha256).await?;
            return Ok(None);
        }
        self.index
            .record_cache_hit(&entry.sha256, Utc::now())
            .await?;
        let body = self
            .store
            .read(&entry.storage_key, 0..entry.size)
            .await?
            .map_err(std::io::Error::other)
            .boxed();
        Ok(Some(Served {
            size: entry.size,
            body,
            hit: true,
        }))
    }

    /// Downloads `asset`, streaming it to the caller while it is written to
    /// the store; the entry is committed once the bytes are verified.
    async fn download(&self, asset: &Asset) -> Result<Served, CacheError> {
        let download = self.forge.download(&asset.download_url).await?;
        let key = package_key(&asset.sha256);
        let writer = self.store.writer(&key).await?;
        let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(CLIENT_BUFFER);

        let fill = Fill {
            store: self.store.clone(),
            index: self.index.clone(),
            key,
            sha256: asset.sha256.clone(),
            size: asset.size,
        };
        tokio::spawn(fill.run(download.body, writer, tx));

        let body = stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        });
        Ok(Served {
            size: asset.size,
            body: body.boxed(),
            hit: false,
        })
    }
}

/// One download filling the cache.
struct Fill {
    store: BlobStore,
    index: Arc<dyn CacheRepository>,
    key: String,
    sha256: String,
    size: u64,
}

impl Fill {
    async fn run(
        self,
        mut upstream: BoxStream<'static, Result<Bytes, ForgeError>>,
        writer: shelf_storage::BlobWriter,
        tx: mpsc::Sender<Result<Bytes, std::io::Error>>,
    ) {
        let mut hasher = Sha256::new();
        let mut received: u64 = 0;
        // A storage failure only stops the caching: the client still gets
        // the file.
        let mut writer = Some(writer);
        let mut client = Some(tx);
        let outcome: Result<(), String> = async {
            while let Some(chunk) = upstream.next().await {
                let chunk = chunk.map_err(|e| format!("download: {e}"))?;
                received += chunk.len() as u64;
                if received > self.size {
                    return Err(format!("larger than the announced {} bytes", self.size));
                }
                hasher.update(&chunk);
                if let Some(w) = writer.as_mut()
                    && let Err(e) = w.write(chunk.clone()).await
                {
                    log::error!("caching {} failed, serving without cache: {e}", self.sha256);
                    self.discard(writer.take()).await;
                }
                // A client that went away does not stop the cache from filling.
                if let Some(tx) = &client
                    && tx.send(Ok(chunk)).await.is_err()
                {
                    client = None;
                    if writer.is_none() {
                        return Ok(()); // nobody to serve, nothing to cache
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

        match (outcome, writer) {
            (Ok(()), Some(writer)) => match writer.finish().await {
                Ok(_) => match self
                    .index
                    .commit_cache_entry(&self.sha256, self.size, &self.key, Utc::now())
                    .await
                {
                    Ok(_) => log::info!("cached {} ({} bytes)", self.sha256, self.size),
                    Err(e) => log::error!("indexing cached {} failed: {e}", self.sha256),
                },
                Err(e) => log::error!("storing {} failed: {e}", self.sha256),
            },
            (Ok(()), None) => {}
            (Err(reason), writer) => {
                log::warn!("not caching {}: {reason}", self.sha256);
                self.discard(writer).await;
                // End the response on an error: the client must not take the
                // bytes it got for a complete, valid file.
                self.fail_client(client, &reason).await;
            }
        }
    }

    /// Drops a partial blob.
    async fn discard(&self, writer: Option<shelf_storage::BlobWriter>) {
        if let Some(w) = writer {
            let _ = w.abort().await;
        }
        if let Err(e) = self.store.delete(&self.key).await {
            log::warn!("removing the partial {} failed: {e}", self.key);
        }
    }

    async fn fail_client(
        &self,
        client: Option<mpsc::Sender<Result<Bytes, std::io::Error>>>,
        reason: &str,
    ) {
        if let Some(tx) = client {
            let _ = tx.send(Err(std::io::Error::other(reason.to_owned()))).await;
        }
    }
}
