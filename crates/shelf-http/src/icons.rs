//! Launcher icons of Android packages, extracted on their first request
//! (a few ranged reads of the APK) and kept in the blob store.

use std::sync::Arc;

use shelf_core::model::PackageFormat;
use shelf_core::release::Asset;
use shelf_core::repository::PackageMetaRepository;
use shelf_core::source::Source;
use shelf_forge::{Forge, SourceOrigin};
use shelf_storage::BlobStore;

/// An icon to send.
pub struct IconFile {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum IconError {
    #[error("package not indexed yet")]
    NotIndexed,
    #[error(transparent)]
    Format(#[from] shelf_formats::FormatError),
    #[error(transparent)]
    Storage(#[from] shelf_storage::StorageError),
    #[error(transparent)]
    Index(#[from] shelf_core::repository::PersistenceError),
}

pub struct IconCache {
    store: BlobStore,
    forge: Arc<dyn Forge>,
    meta: Arc<dyn PackageMetaRepository>,
}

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
        Self { store, forge, meta }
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
        let meta_key = shelf_formats::parser_versions()
            .asset_key(asset, source.id)
            .expect("APKs have a parser");
        let data = self
            .meta
            .package_meta(&meta_key)
            .await?
            .ok_or(IconError::NotIndexed)?;
        let icon_resource = serde_json::from_str::<serde_json::Value>(&data)
            .ok()
            .and_then(|v| v["iconResource"].as_u64())
            .and_then(|v| u32::try_from(v).ok());
        let icon = match icon_resource {
            Some(id) => {
                let reader = self
                    .forge
                    .range_reader(&SourceOrigin::from(source), &asset.download_url);
                shelf_formats::apk::read_icon(&*reader, asset.size, id).await?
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
        let mut writer = self.store.writer(&key).await?;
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
