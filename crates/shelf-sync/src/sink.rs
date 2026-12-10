use std::sync::Arc;

use async_trait::async_trait;
use shelf_core::event::{EventPayload, NewEvent, ReleasePublished};
use shelf_core::model::PackageFormat;
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{EventRepository, ReleaseRepository};
use shelf_core::source::Source;
use shelf_forge::{ForgeAsset, ForgeRelease};

use crate::events::EventBus;
use crate::poller::ReleaseSink;

/// Stores release lists in the database.
///
/// Only package assets are kept: a recognized format (`.deb`, `.rpm`,
/// `.apk`) and a SHA-256 published by the forge, without which clients
/// could not verify the download. The source's own rules (formats,
/// patterns, prereleases) apply when repositories are published, so
/// changing them never needs a new fetch.
///
/// New releases of an already synchronized source become
/// `release_published` events, stored then broadcast. The first import of
/// a source emits nothing: its releases are history, not news.
pub struct DbReleaseSink {
    releases: Arc<dyn ReleaseRepository>,
    events: Arc<dyn EventRepository>,
    bus: EventBus,
}

impl DbReleaseSink {
    pub fn new(
        releases: Arc<dyn ReleaseRepository>,
        events: Arc<dyn EventRepository>,
        bus: EventBus,
    ) -> Self {
        Self {
            releases,
            events,
            bus,
        }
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
        // Release pages, for the announcements.
        let pages: std::collections::HashMap<String, String> = releases
            .iter()
            .filter_map(|r| r.url.clone().map(|u| (r.tag.clone(), u)))
            .collect();
        let data: Vec<ReleaseData> = releases.into_iter().map(release_data).collect();
        let packages: usize = data.iter().map(|r| r.assets.len()).sum();
        let report = self
            .releases
            .sync_releases(source.id, data.clone())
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
        if report.initial || report.added.is_empty() {
            return Ok(());
        }

        let news: Vec<NewEvent> = data
            .iter()
            .filter(|r| report.added.contains(&r.tag))
            .map(|r| NewEvent {
                source_id: Some(source.id),
                payload: EventPayload::ReleasePublished(ReleasePublished {
                    owner: source.owner.clone(),
                    repo: source.repo.clone(),
                    tag: r.tag.clone(),
                    name: r.name.clone(),
                    prerelease: r.prerelease,
                    published_at: r.published_at,
                    packages: r.assets.len(),
                    url: pages.get(&r.tag).cloned(),
                }),
            })
            .collect();
        // The releases are stored: a failure here only loses the news, so it
        // must not fail the poll (which would refetch and store them again).
        match self.events.record_events(news).await {
            Ok(stored) => stored.into_iter().for_each(|e| self.bus.publish(e)),
            Err(e) => log::error!(
                "{}/{}: recording release events failed: {e}",
                source.owner,
                source.repo
            ),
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
            url: None,
        });
        let names: Vec<_> = data.assets.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["tool_amd64.deb", "app.apk"]);
        assert_eq!(data.assets[1].format, PackageFormat::Apk);
    }
}
