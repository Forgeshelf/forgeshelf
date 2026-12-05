use std::sync::Arc;

use async_trait::async_trait;
use shelf_core::model::PackageFormat;
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::ReleaseRepository;
use shelf_core::source::Source;
use shelf_forge::{ForgeAsset, ForgeRelease};

use crate::poller::ReleaseSink;

/// Stores release lists in the database.
///
/// Only package assets are kept: a recognized format (`.deb`, `.rpm`,
/// `.apk`) and a SHA-256 published by the forge, without which clients
/// could not verify the download. The source's own rules (formats,
/// patterns, prereleases) apply when repositories are published, so
/// changing them never needs a new fetch.
pub struct DbReleaseSink {
    repo: Arc<dyn ReleaseRepository>,
}

impl DbReleaseSink {
    pub fn new(repo: Arc<dyn ReleaseRepository>) -> Self {
        Self { repo }
    }
}

fn package_asset(asset: ForgeAsset) -> Option<AssetData> {
    let format = PackageFormat::from_file_name(&asset.name)?;
    Some(AssetData {
        sha256: asset.sha256?,
        forge_asset_id: asset.id,
        name: asset.name,
        size: asset.size,
        download_url: asset.download_url,
        content_type: asset.content_type,
        format,
    })
}

/// Map a forge release to what is stored.
pub fn release_data(release: ForgeRelease) -> ReleaseData {
    ReleaseData {
        forge_release_id: release.id,
        tag: release.tag,
        name: release.name,
        prerelease: release.prerelease,
        published_at: release.published_at,
        assets: release
            .assets
            .into_iter()
            .filter_map(package_asset)
            .collect(),
    }
}

#[async_trait]
impl ReleaseSink for DbReleaseSink {
    async fn store(&self, source: &Source, releases: Vec<ForgeRelease>) -> Result<(), String> {
        let data: Vec<ReleaseData> = releases.into_iter().map(release_data).collect();
        let packages: usize = data.iter().map(|r| r.assets.len()).sum();
        let report = self
            .repo
            .sync_releases(source.id, data)
            .await
            .map_err(|e| e.to_string())?;
        if report != Default::default() {
            log::info!(
                "{}/{}: {} new release(s) {:?}, {} updated, {} removed ({packages} packages)",
                source.owner,
                source.repo,
                report.added.len(),
                report.added,
                report.updated,
                report.removed,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;

    fn asset(name: &str, sha256: Option<&str>) -> ForgeAsset {
        ForgeAsset {
            id: name.into(),
            name: name.into(),
            size: 1,
            sha256: sha256.map(str::to_owned),
            download_url: format!("https://x/{name}"),
            content_type: None,
        }
    }

    #[test]
    fn keeps_only_verifiable_package_assets() {
        let sha = "a".repeat(64);
        let data = release_data(ForgeRelease {
            id: "1".into(),
            tag: "v1".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![
                asset("tool_amd64.deb", Some(&sha)),
                asset("tool.x86_64.rpm", None),
                asset("tool.src.rpm", Some(&sha)),
                asset("checksums.txt", Some(&sha)),
                asset("app.apk", Some(&sha)),
            ],
        });
        let names: Vec<_> = data.assets.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["tool_amd64.deb", "app.apk"]);
        assert_eq!(data.assets[1].format, PackageFormat::Apk);
    }
}
