//! Builds native packages from the bare binaries of releases, following
//! each source's recipe, and deletes them once nothing serves them.
//!
//! A built package cannot be downloaded again: it is stored apart from the
//! cache, never evicted, and indexed as soon as it is built. It is deleted
//! once it is outside the releases its source keeps (or its recipe changed
//! or went) **and** no kept snapshot lists it, so rollbacks keep working.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Duration, Utc};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use shelf_core::model::PackageFormat;
use shelf_core::package::MetaKey;
use shelf_core::recipe::{BUILT_PREFIX, SourceRecipe, built_asset_id, deb_version};
use shelf_core::release::{Asset, AssetData, Release};
use shelf_core::repository::{
    PackageMetaRepository, RecipeRepository, ReleaseRepository, SourceRepository,
};
use shelf_core::shelf::{arch_matches, kept_releases};
use shelf_core::source::Source;
use shelf_forge::Forge;
use shelf_formats::deb_writer::{RecipeBuild, build_recipe_deb};
use shelf_formats::extract::{MAX_BINARY_SIZE, extract_binary};
use shelf_storage::{BlobStore, built_key};

/// A failed build is tried again after this long (or after a restart).
pub const BUILD_RETRY: Duration = Duration::hours(1);

/// Largest asset downloaded to build a package.
pub const MAX_INPUT_SIZE: u64 = MAX_BINARY_SIZE;

pub trait BuildRepository:
    SourceRepository + ReleaseRepository + RecipeRepository + PackageMetaRepository
{
}

impl<T> BuildRepository for T where
    T: SourceRepository + ReleaseRepository + RecipeRepository + PackageMetaRepository
{
}

/// What a build round did, for its task log.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BuildSummary {
    /// File names of the packages built.
    pub built: Vec<String>,
    /// One message per failed build.
    pub failed: Vec<String>,
}

/// What a pruning round deleted.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PruneBuilt {
    pub deleted: Vec<String>,
}

/// One package to build.
struct Job<'a> {
    source: &'a Source,
    recipe: &'a SourceRecipe,
    release: &'a Release,
    input: &'a Asset,
    architecture: String,
}

/// Where a built package goes; the store in production.
#[async_trait]
pub trait BuiltStore: Send + Sync {
    async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<(), String>;
    async fn delete(&self, key: &str) -> Result<(), String>;
}

#[async_trait]
impl BuiltStore for BlobStore {
    async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<(), String> {
        let mut writer = self.writer(key).await.map_err(|e| e.to_string())?;
        if let Err(e) = writer.write(Bytes::from(bytes)).await {
            let _ = writer.abort().await;
            return Err(e.to_string());
        }
        writer.finish().await.map(|_| ()).map_err(|e| e.to_string())
    }

    async fn delete(&self, key: &str) -> Result<(), String> {
        BlobStore::delete(self, key)
            .await
            .map_err(|e| e.to_string())
    }
}

pub struct Builder {
    repo: Arc<dyn BuildRepository>,
    forge: Arc<dyn Forge>,
    store: Arc<dyn BuiltStore>,
    /// Failed builds (`<built id>@<input sha>`) and when to try again.
    failures: Mutex<HashMap<String, DateTime<Utc>>>,
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Builder {
    pub fn new(
        repo: Arc<dyn BuildRepository>,
        forge: Arc<dyn Forge>,
        store: Arc<dyn BuiltStore>,
    ) -> Self {
        Self {
            repo,
            forge,
            store,
            failures: Mutex::new(HashMap::new()),
        }
    }

    /// Build every package a recipe asks for and no one built yet.
    pub async fn build_pending(&self, now: DateTime<Utc>) -> Result<BuildSummary, String> {
        let mut summary = BuildSummary::default();
        let recipes = self.repo.list_recipes().await.map_err(|e| e.to_string())?;
        for recipe in &recipes {
            let Some(source) = self
                .repo
                .find_source(recipe.source_id)
                .await
                .map_err(|e| e.to_string())?
            else {
                continue;
            };
            if !source.enabled || !source.rules.formats.contains(&PackageFormat::Deb) {
                continue;
            }
            let releases = self
                .repo
                .list_releases(source.id)
                .await
                .map_err(|e| e.to_string())?;
            for release in kept_releases(&source, &releases, source.rules.include_prereleases) {
                for job in self.jobs(&source, recipe, release, &mut summary) {
                    let id = built_asset_id(recipe.revision, &job.input.forge_asset_id);
                    if release.assets.iter().any(|a| a.forge_asset_id == id) {
                        continue;
                    }
                    let attempt = format!("{id}@{}", job.input.sha256);
                    if self
                        .failures
                        .lock()
                        .expect("not poisoned")
                        .get(&attempt)
                        .is_some_and(|retry_at| *retry_at > now)
                    {
                        continue;
                    }
                    match self.build(&job, id).await {
                        Ok(asset) => {
                            self.failures.lock().expect("not poisoned").remove(&attempt);
                            summary.built.push(asset.name);
                        }
                        Err(e) => {
                            self.failures
                                .lock()
                                .expect("not poisoned")
                                .insert(attempt, now + BUILD_RETRY);
                            summary.failed.push(format!(
                                "{}/{} {} ({}): {e}",
                                source.owner, source.repo, release.tag, job.architecture
                            ));
                        }
                    }
                }
            }
        }
        Ok(summary)
    }

    /// The raw assets to build for one release: one per architecture of the
    /// recipe that the source keeps. Several assets matching the same
    /// architecture are reported rather than guessed between.
    fn jobs<'a>(
        &self,
        source: &'a Source,
        recipe: &'a SourceRecipe,
        release: &'a Release,
        summary: &mut BuildSummary,
    ) -> Vec<Job<'a>> {
        let mut by_arch: Vec<(String, Vec<&'a Asset>)> = Vec::new();
        for asset in release
            .assets
            .iter()
            .filter(|a| a.format == PackageFormat::Raw)
        {
            let Some(arch) = recipe.recipe.architecture_of(&asset.name) else {
                continue;
            };
            if !arch_matches(&source.rules.architectures, arch) {
                continue;
            }
            match by_arch.iter_mut().find(|(a, _)| a == arch) {
                Some((_, assets)) => assets.push(asset),
                None => by_arch.push((arch.to_owned(), vec![asset])),
            }
        }
        by_arch
            .into_iter()
            .filter_map(|(architecture, assets)| match assets.as_slice() {
                [input] => Some(Job {
                    source,
                    recipe,
                    release,
                    input,
                    architecture,
                }),
                _ => {
                    let names: Vec<&str> = assets.iter().map(|a| a.name.as_str()).collect();
                    summary.failed.push(format!(
                        "{}/{} {} ({architecture}): several assets match: {}; make the pattern stricter",
                        source.owner,
                        source.repo,
                        release.tag,
                        names.join(", ")
                    ));
                    None
                }
            })
            .collect()
    }

    async fn download(&self, input: &Asset) -> Result<Vec<u8>, String> {
        if input.size > MAX_INPUT_SIZE {
            return Err(format!(
                "{} is larger than {MAX_INPUT_SIZE} bytes",
                input.name
            ));
        }
        let download = self
            .forge
            .download(&input.download_url)
            .await
            .map_err(|e| format!("downloading {}: {e}", input.name))?;
        let mut body = download.body;
        let mut data = Vec::with_capacity(usize::try_from(input.size).unwrap_or(0));
        let mut hasher = Sha256::new();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| format!("downloading {}: {e}", input.name))?;
            if (data.len() + chunk.len()) as u64 > MAX_INPUT_SIZE {
                return Err(format!(
                    "{} is larger than {MAX_INPUT_SIZE} bytes",
                    input.name
                ));
            }
            hasher.update(&chunk);
            data.extend_from_slice(&chunk);
        }
        let sha: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if sha != input.sha256 {
            return Err(format!(
                "{} does not match the digest the forge publishes",
                input.name
            ));
        }
        Ok(data)
    }

    async fn build(&self, job: &Job<'_>, id: String) -> Result<Asset, String> {
        let data = self.download(job.input).await?;
        let recipe = job.recipe.recipe.clone();
        let version = deb_version(&job.release.tag, job.recipe.revision);
        let architecture = job.architecture.clone();
        let repository = format!("{}/{}", job.source.owner, job.source.repo);
        let input_name = job.input.name.clone();
        let mtime = u64::try_from(job.release.published_at.timestamp()).unwrap_or(0);
        let (deb, version) = tokio::task::spawn_blocking(move || {
            let binary = extract_binary(
                &input_name,
                &data,
                recipe.binary_path.as_deref(),
                recipe.binary_name(),
            )
            .map_err(|e| e.to_string())?;
            let deb = build_recipe_deb(RecipeBuild {
                recipe: &recipe,
                version: &version,
                architecture: &architecture,
                repository: &repository,
                binary,
                mtime,
            });
            Ok::<_, String>((deb, version))
        })
        .await
        .map_err(|e| format!("build interrupted: {e}"))??;

        let sha256 = sha256_hex(&deb);
        let size = deb.len() as u64;
        let (meta, _) =
            shelf_formats::parse_package(PackageFormat::Deb, Box::new(deb.clone()), size).await;
        let meta = meta.map_err(|e| format!("the built package does not parse: {e}"))?;
        let key = built_key(&sha256);
        self.store.put(&key, deb).await?;
        self.repo
            .store_package_meta(
                &MetaKey {
                    format: PackageFormat::Deb,
                    parser_version: shelf_formats::DEB_PARSER_VERSION,
                    sha256: sha256.clone(),
                },
                meta,
            )
            .await
            .map_err(|e| e.to_string())?;
        self.repo
            .record_built_asset(
                job.release.id,
                AssetData {
                    forge_asset_id: id,
                    name: format!(
                        "{}_{version}_{}.deb",
                        job.recipe.recipe.package_name, job.architecture
                    ),
                    size,
                    sha256,
                    download_url: format!("{BUILT_PREFIX}{key}"),
                    content_type: Some("application/vnd.debian.binary-package".into()),
                    format: PackageFormat::Deb,
                },
            )
            .await
            .map_err(|e| e.to_string())
    }

    /// Delete the built packages no source publishes any more and no kept
    /// snapshot lists (`listed`: the SHA-256 of every package they list).
    pub async fn prune(&self, listed: &HashSet<String>) -> Result<PruneBuilt, String> {
        let built = self
            .repo
            .list_built_assets()
            .await
            .map_err(|e| e.to_string())?;
        // What each source publishes now: its current revision's packages,
        // in the releases it keeps.
        let mut published: HashSet<uuid::Uuid> = HashSet::new();
        let sources: HashSet<uuid::Uuid> = built.iter().map(|b| b.source_id).collect();
        for source_id in sources {
            let Some(source) = self
                .repo
                .find_source(source_id)
                .await
                .map_err(|e| e.to_string())?
            else {
                continue;
            };
            if !source.enabled {
                continue;
            }
            let releases = self
                .repo
                .list_releases(source_id)
                .await
                .map_err(|e| e.to_string())?;
            published.extend(
                kept_releases(&source, &releases, source.rules.include_prereleases)
                    .flat_map(|r| r.assets.iter())
                    .filter(|a| a.is_built())
                    .map(|a| a.id),
            );
        }

        let (keep, gone): (Vec<_>, Vec<_>) = built
            .into_iter()
            .partition(|b| published.contains(&b.asset.id) || listed.contains(&b.asset.sha256));
        let kept_hashes: HashSet<&str> = keep.iter().map(|b| b.asset.sha256.as_str()).collect();
        let mut summary = PruneBuilt::default();
        for b in gone {
            self.repo
                .delete_built_asset(b.asset.id)
                .await
                .map_err(|e| e.to_string())?;
            // Two recipes may build the same bytes: the file goes with the last.
            if !kept_hashes.contains(b.asset.sha256.as_str())
                && let Some(key) = b.asset.built_storage_key()
            {
                self.store.delete(key).await?;
            }
            summary.deleted.push(b.asset.name);
        }
        Ok(summary)
    }
}
