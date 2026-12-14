//! Packages Forgeshelf built from a recipe live in the store, under a
//! `built:` address: this forge reads them there, and hands every other
//! address to the real forges. The indexer goes through it, so a new parser
//! version reads built packages again like any other.

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::{StreamExt, TryStreamExt};
use shelf_core::model::ForgeKind;
use shelf_core::range::{RangeError, RangeReader};
use shelf_core::recipe::BUILT_PREFIX;
use shelf_forge::{Download, Forge, ForgeError, ReleaseList, RepoRef, RepoSummary};
use shelf_storage::BlobStore;

pub struct BuiltAwareForge {
    inner: Arc<dyn Forge>,
    store: BlobStore,
}

impl BuiltAwareForge {
    pub fn new(inner: Arc<dyn Forge>, store: BlobStore) -> Self {
        Self { inner, store }
    }
}

struct StoredFile {
    store: BlobStore,
    key: String,
}

#[async_trait]
impl RangeReader for StoredFile {
    async fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>, RangeError> {
        let network = |e: shelf_storage::StorageError| RangeError::Network(e.to_string());
        let size = self
            .store
            .size(&self.key)
            .await
            .map_err(network)?
            .ok_or(RangeError::NotFound)?;
        let end = offset.saturating_add(len).min(size);
        if offset >= end {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut stream = std::pin::pin!(
            self.store
                .read(&self.key, offset..end)
                .await
                .map_err(network)?
        );
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk.map_err(network)?);
        }
        Ok(out)
    }
}

#[async_trait]
impl Forge for BuiltAwareForge {
    fn kind(&self) -> ForgeKind {
        self.inner.kind()
    }

    fn serves(&self, url: &str) -> bool {
        self.inner.serves(url)
    }

    async fn list_releases(
        &self,
        repo: &RepoRef,
        etag: Option<&str>,
        max_releases: usize,
    ) -> Result<ReleaseList, ForgeError> {
        self.inner.list_releases(repo, etag, max_releases).await
    }

    fn range_reader(&self, download_url: &str) -> Box<dyn RangeReader> {
        match download_url.strip_prefix(BUILT_PREFIX) {
            Some(key) => Box::new(StoredFile {
                store: self.store.clone(),
                key: key.to_owned(),
            }),
            None => self.inner.range_reader(download_url),
        }
    }

    async fn download(&self, download_url: &str) -> Result<Download, ForgeError> {
        let Some(key) = download_url.strip_prefix(BUILT_PREFIX) else {
            return self.inner.download(download_url).await;
        };
        let storage = |e: shelf_storage::StorageError| ForgeError::Network(e.to_string());
        let size = self
            .store
            .size(key)
            .await
            .map_err(storage)?
            .ok_or(ForgeError::NotFound)?;
        let body = self.store.read(key, 0..size).await.map_err(storage)?;
        Ok(Download {
            content_length: Some(size),
            body: body.map_err(storage).boxed(),
        })
    }

    async fn search_repositories(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<RepoSummary>, ForgeError> {
        self.inner.search_repositories(query, limit).await
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use shelf_storage::StorageConfig;

    use super::*;

    #[tokio::test]
    async fn built_addresses_are_read_from_the_store() {
        let store = BlobStore::open(&StorageConfig::Memory).unwrap();
        let mut writer = store.writer("built/ab/abc").await.unwrap();
        writer
            .write(Bytes::from_static(b"0123456789"))
            .await
            .unwrap();
        writer.finish().await.unwrap();
        let forge = BuiltAwareForge::new(Arc::new(shelf_forge::Anonymous::new().unwrap()), store);

        let reader = forge.range_reader("built:built/ab/abc");
        assert_eq!(reader.read_at(2, 3).await.unwrap(), b"234");
        assert_eq!(reader.read_at(8, 10).await.unwrap(), b"89");
        assert!(reader.read_at(10, 1).await.unwrap().is_empty());
        assert!(matches!(
            forge
                .range_reader("built:built/zz/none")
                .read_at(0, 1)
                .await,
            Err(RangeError::NotFound)
        ));

        let download = forge.download("built:built/ab/abc").await.unwrap();
        assert_eq!(download.content_length, Some(10));
        let body: Vec<Bytes> = download.body.try_collect().await.unwrap();
        assert_eq!(body.concat(), b"0123456789");
    }
}
