use std::sync::Arc;

use async_trait::async_trait;
use shelf_core::event::{EventPayload, NewEvent, ReleasePublished};
use shelf_core::model::PackageFormat;
use shelf_core::recipe::{AssetMatcher, BUILT_PREFIX, Recipe};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{EventRepository, RecipeRepository, ReleaseRepository};
use shelf_core::source::Source;
use shelf_forge::{ForgeAsset, ForgeRelease};

use crate::events::EventBus;
use crate::poller::ReleaseSink;

/// Stores release lists in the database.
///
/// Only package assets are kept: a recognized format (`.deb`, `.rpm`,
/// `.apk`) and a SHA-256 published by the forge, without which clients
/// could not verify the download. With a recipe, the other assets its
/// patterns match are kept too, as raw assets to build packages from. The source's own rules (formats,
/// patterns, prereleases) apply when repositories are published, so
/// changing them never needs a new fetch.
///
/// New releases of an already synchronized source become
/// `release_published` events, stored then broadcast. The first import of
/// a source emits nothing: its releases are history, not news.
pub struct DbReleaseSink {
    releases: Arc<dyn ReleaseRepository>,
    recipes: Arc<dyn RecipeRepository>,
    events: Arc<dyn EventRepository>,
    bus: EventBus,
}

impl DbReleaseSink {
    pub fn new(
        releases: Arc<dyn ReleaseRepository>,
        recipes: Arc<dyn RecipeRepository>,
        events: Arc<dyn EventRepository>,
        bus: EventBus,
    ) -> Self {
        Self {
            releases,
            recipes,
            events,
            bus,
        }
    }
}

fn package_asset(asset: ForgeAsset, recipe: Option<&AssetMatcher>) -> Option<AssetData> {
    if !shelf_core::release::safe_asset_name(&asset.name) {
        log::warn!("skipping asset {:?}: unsafe file name", asset.name);
        return None;
    }
    // Only the builder makes built packages: a forge naming one is lying.
    if asset.id.starts_with(BUILT_PREFIX) || asset.download_url.starts_with(BUILT_PREFIX) {
        log::warn!(
            "ignoring {}: a forge asset with a built address",
            asset.name
        );
        return None;
    }
    let check = recipe.is_some_and(|m| m.wants_for_checks(&asset.name));
    let format = PackageFormat::from_file_name(&asset.name).or_else(|| {
        (check || recipe.is_some_and(|m| m.wants(&asset.name))).then_some(PackageFormat::Raw)
    })?;
    // A checksum or signature file is vouched for by the signature: kept
    // without a digest (empty) when the forge publishes none.
    let sha256 = match asset.sha256 {
        Some(sha) => sha,
        None if check && format == PackageFormat::Raw => String::new(),
        None => return None,
    };
    Some(AssetData {
        sha256,
        sha256_claimed: asset.sha256_claimed,
        forge_asset_id: asset.id,
        name: asset.name,
        size: asset.size,
        download_url: asset.download_url,
        content_type: asset.content_type,
        format,
    })
}

/// Map a forge release to what is stored, keeping the raw assets `recipe`
/// wants.
pub fn release_data(release: ForgeRelease, recipe: Option<&Recipe>) -> ReleaseData {
    release_data_with(release, recipe.map(Recipe::matcher).as_ref())
}

fn release_data_with(release: ForgeRelease, recipe: Option<&AssetMatcher>) -> ReleaseData {
    ReleaseData {
        forge_release_id: release.id,
        tag: release.tag,
        name: release.name,
        prerelease: release.prerelease,
        published_at: release.published_at,
        assets: release
            .assets
            .into_iter()
            .filter_map(|a| package_asset(a, recipe))
            .collect(),
    }
}

/// Packages of a release, raw assets aside.
fn package_count(release: &ReleaseData) -> usize {
    release
        .assets
        .iter()
        .filter(|a| a.format != PackageFormat::Raw)
        .count()
}

#[async_trait]
impl ReleaseSink for DbReleaseSink {
    async fn store(&self, source: &Source, releases: Vec<ForgeRelease>) -> Result<(), String> {
        // Release pages, for the announcements.
        let pages: std::collections::HashMap<String, String> = releases
            .iter()
            .filter_map(|r| r.url.clone().map(|u| (r.tag.clone(), u)))
            .collect();
        // Without its recipe, raw assets would be dropped: fail the poll
        // instead, it is retried.
        let recipe = self
            .recipes
            .find_recipe(source.id)
            .await
            .map_err(|e| e.to_string())?
            .map(|r| r.recipe.matcher());
        let data: Vec<ReleaseData> = releases
            .into_iter()
            .map(|r| release_data_with(r, recipe.as_ref()))
            .collect();
        let packages: usize = data.iter().map(package_count).sum();
        let Some(report) = self
            .releases
            .sync_polled_releases(source, data.clone())
            .await
            .map_err(|e| e.to_string())?
        else {
            return Err("the source was pointed at another repository meanwhile".into());
        };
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
                    packages: package_count(r),
                    url: pages.get(&r.tag).cloned(),
                }),
            })
            .collect();
        // The releases are stored: a failure here only loses the news, so it
        // must not fail the poll (which would refetch and store them again).
        match self.events.record_polled_events(source, news).await {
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
            sha256_claimed: false,
            download_url: format!("https://x/{name}"),
            content_type: None,
        }
    }

    #[test]
    fn keeps_only_verifiable_package_assets() {
        let sha = "a".repeat(64);
        let data = release_data(
            ForgeRelease {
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
                    asset("tool_linux_amd64.tar.gz", Some(&sha)),
                    asset("x\n\nPackage: evil\nFilename: x.deb", Some(&sha)),
                    asset("../escape.apk", Some(&sha)),
                ],
                url: None,
            },
            None,
        );
        let names: Vec<_> = data.assets.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(
            names,
            ["tool_amd64.deb", "app.apk"],
            "unsafe names are skipped"
        );
        assert_eq!(data.assets[1].format, PackageFormat::Apk);
    }

    #[test]
    fn forge_assets_with_built_addresses_are_dropped() {
        let sha = "a".repeat(64);
        let mut by_url = asset("tool_amd64.deb", Some(&sha));
        by_url.download_url = format!("{BUILT_PREFIX}built/aa/{sha}");
        let mut by_id = asset("tool_arm64.deb", Some(&sha));
        by_id.id = format!("{BUILT_PREFIX}1:arm64:1");
        let data = release_data(
            ForgeRelease {
                id: "1".into(),
                tag: "v1".into(),
                name: None,
                prerelease: false,
                published_at: Utc::now(),
                assets: vec![by_url, by_id, asset("tool_i386.deb", Some(&sha))],
                url: None,
            },
            None,
        );
        let names: Vec<_> = data.assets.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["tool_i386.deb"]);
    }

    #[test]
    fn a_recipe_keeps_the_raw_assets_it_matches() {
        let sha = "a".repeat(64);
        let recipe = Recipe {
            package_name: "tool".into(),
            description: None,
            license: None,
            homepage: None,
            maintainer: None,
            binary_name: None,
            binary_path: None,
            assets: vec![shelf_core::recipe::RecipeAsset {
                pattern: "linux_amd64".into(),
                architecture: "amd64".into(),
                formats: vec![],
            }],
            depends: vec![],
            conflicts: vec![],
            rpm_requires: vec![],
            rpm_conflicts: vec![],
            arch_depends: vec![],
            arch_conflicts: vec![],
            alpine_depends: vec![],
            alpine_conflicts: vec![],
            verify: None,
            user: None,
            service: None,
            directories: vec![],
            files: vec![],
        };
        let data = release_data(
            ForgeRelease {
                id: "1".into(),
                tag: "v1".into(),
                name: None,
                prerelease: false,
                published_at: Utc::now(),
                assets: vec![
                    asset("tool_linux_amd64.tar.gz", Some(&sha)),
                    asset("tool_linux_amd64.zip", None),
                    asset("tool_darwin_arm64.tar.gz", Some(&sha)),
                    asset("tool_linux_amd64.deb", Some(&sha)),
                ],
                url: None,
            },
            Some(&recipe),
        );
        let kept: Vec<_> = data
            .assets
            .iter()
            .map(|a| (a.name.as_str(), a.format))
            .collect();
        assert_eq!(
            kept,
            [
                ("tool_linux_amd64.tar.gz", PackageFormat::Raw),
                ("tool_linux_amd64.deb", PackageFormat::Deb),
            ]
        );
        assert_eq!(package_count(&data), 1);

        // The files the checks read are kept, without a forge digest too;
        // an input still needs one.
        let mut recipe = recipe;
        recipe.verify = Some(shelf_core::recipe::Verify {
            checksums: Some("^SHA256SUMS$".into()),
            minisign_key: Some("RW".into()),
            cosign_key: None,
            ..Default::default()
        });
        let data = release_data(
            ForgeRelease {
                id: "1".into(),
                tag: "v1".into(),
                name: None,
                prerelease: false,
                published_at: Utc::now(),
                assets: vec![
                    asset("tool_linux_amd64.tar.gz", None),
                    asset("SHA256SUMS", None),
                    asset("SHA256SUMS.minisig", None),
                    asset("NOTES.minisig", None),
                ],
                url: None,
            },
            Some(&recipe),
        );
        let kept: Vec<_> = data
            .assets
            .iter()
            .map(|a| (a.name.as_str(), a.sha256.as_str()))
            .collect();
        assert_eq!(kept, [("SHA256SUMS", ""), ("SHA256SUMS.minisig", "")]);
        assert_eq!(package_count(&data), 0);

        // A keyless cosign bundle of the input is kept for the checks.
        recipe.verify = Some(shelf_core::recipe::Verify {
            sigstore: Some(shelf_core::recipe::SigstoreCheck {
                bundle: "{asset}.sigstore.json".into(),
                identity: "https://github.com/o/r/.github/workflows/release.yml@refs/heads/main"
                    .into(),
                issuer: None,
            }),
            ..Default::default()
        });
        let data = release_data(
            ForgeRelease {
                id: "1".into(),
                tag: "v1".into(),
                name: None,
                prerelease: false,
                published_at: Utc::now(),
                assets: vec![
                    asset("tool_linux_amd64.tar.gz", Some(&sha)),
                    asset("tool_linux_amd64.tar.gz.sigstore.json", None),
                    asset("tool_darwin_arm64.tar.gz.sigstore.json", None),
                ],
                url: None,
            },
            Some(&recipe),
        );
        let kept: Vec<_> = data.assets.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(
            kept,
            [
                "tool_linux_amd64.tar.gz",
                "tool_linux_amd64.tar.gz.sigstore.json"
            ]
        );
    }
}
