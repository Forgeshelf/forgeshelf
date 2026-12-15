//! Builds native packages from the bare binaries of releases, following
//! each source's recipe, and deletes them once nothing serves them.
//!
//! A built package cannot be downloaded again: it is stored apart from the
//! cache, never evicted, and indexed as soon as it is built. It is deleted
//! once it is outside the releases its source keeps (or its recipe changed
//! or went) **and** no kept snapshot lists it, so rollbacks keep working.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Duration, Utc};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use shelf_core::model::PackageFormat;
use shelf_core::package::MetaKey;
use shelf_core::range::{RangeError, RangeReader};
use shelf_core::recipe::{AssetMatcher, BUILT_PREFIX, SourceRecipe, built_asset_id, deb_version};
use shelf_core::release::{Asset, AssetData, Release};
use shelf_core::repository::{
    PackageMetaRepository, RecipeRepository, ReleaseRepository, SourceRepository,
};
use shelf_core::shelf::{arch_matches, kept_releases};
use shelf_core::source::Source;
use shelf_forge::Forge;
use shelf_formats::deb_writer::{RecipeBuild, build_recipe_deb};
use shelf_formats::extract::{MAX_BINARY_SIZE, extract_binary_cancellable};
use shelf_storage::{BlobStore, built_key};

/// A failed build is tried again after this long (or after a restart).
pub const BUILD_RETRY: Duration = Duration::hours(1);

/// Most packages built in one round.
pub const MAX_BUILDS_PER_ROUND: usize = 4;
/// After this long, a round starts no new build: indexing and publication
/// of every source come next.
pub const ROUND_TIME: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// Longest a build may take, download included.
pub const BUILD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15 * 60);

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
    /// Builds left for the next rounds.
    pub deferred: usize,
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

/// Parses a package without copying it.
struct Borrowed<'a>(&'a [u8]);

#[async_trait]
impl RangeReader for Borrowed<'_> {
    async fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>, RangeError> {
        self.0.read_at(offset, len).await
    }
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

    fn backed_off(&self, key: &str, now: DateTime<Utc>) -> bool {
        self.failures
            .lock()
            .expect("not poisoned")
            .get(key)
            .is_some_and(|retry_at| *retry_at > now)
    }

    fn back_off(&self, key: String, now: DateTime<Utc>) {
        self.failures
            .lock()
            .expect("not poisoned")
            .insert(key, now + BUILD_RETRY);
    }

    /// Build the packages recipes ask for and no one built yet, at most
    /// `MAX_BUILDS_PER_ROUND`: the rest waits for the next round, so
    /// indexing and publication of every source keep their pace.
    pub async fn build_pending(&self, now: DateTime<Utc>) -> Result<BuildSummary, String> {
        let mut summary = BuildSummary::default();
        let mut budget = MAX_BUILDS_PER_ROUND;
        let started = std::time::Instant::now();
        // Forget the failures whose delay is over.
        self.failures
            .lock()
            .expect("not poisoned")
            .retain(|_, retry_at| *retry_at > now);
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
            let matcher = recipe.recipe.matcher();
            // Two tags giving one version would publish two packages under
            // one name and version: the newest release wins.
            let mut versions: HashMap<String, &str> = HashMap::new();
            for release in kept_releases(&source, &releases, source.rules.include_prereleases) {
                let version = deb_version(&release.tag, recipe.revision);
                if let Some(newer) = versions.get(&version) {
                    let key = format!("version:{}:{}", recipe.revision, release.id);
                    if !self.backed_off(&key, now) {
                        self.back_off(key, now);
                        summary.failed.push(format!(
                            "{}/{} {}: version {version} again (as {newer}), not built",
                            source.owner, source.repo, release.tag
                        ));
                    }
                    continue;
                }
                versions.insert(version, &release.tag);
                for job in self.jobs(&source, recipe, &matcher, release, now, &mut summary) {
                    let id = built_asset_id(recipe.revision, &job.architecture, &job.input.sha256);
                    if release.assets.iter().any(|a| a.forge_asset_id == id) {
                        continue;
                    }
                    // The id holds the input's SHA-256: new bytes try again.
                    if self.backed_off(&id, now) {
                        continue;
                    }
                    if budget == 0 || started.elapsed() > ROUND_TIME {
                        summary.deferred += 1;
                        continue;
                    }
                    budget -= 1;
                    let outcome = self.build(&job, id.clone()).await;
                    match outcome {
                        Ok(asset) => {
                            self.failures.lock().expect("not poisoned").remove(&id);
                            summary.built.push(asset.name);
                        }
                        Err(e) => {
                            self.back_off(id, now);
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
    /// architecture are reported (once per `BUILD_RETRY`) rather than
    /// guessed between.
    fn jobs<'a>(
        &self,
        source: &'a Source,
        recipe: &'a SourceRecipe,
        matcher: &AssetMatcher,
        release: &'a Release,
        now: DateTime<Utc>,
        summary: &mut BuildSummary,
    ) -> Vec<Job<'a>> {
        let mut by_arch: Vec<(String, Vec<&'a Asset>)> = Vec::new();
        for asset in release
            .assets
            .iter()
            .filter(|a| a.format == PackageFormat::Raw)
        {
            let Some(arch) = matcher.architecture_of(&asset.name) else {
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
        let mut jobs = Vec::new();
        for (architecture, assets) in by_arch {
            if let [input] = assets.as_slice() {
                jobs.push(Job {
                    source,
                    recipe,
                    release,
                    input,
                    architecture,
                });
                continue;
            }
            let key = format!("several:{}:{}:{architecture}", recipe.revision, release.id);
            if self.backed_off(&key, now) {
                continue;
            }
            self.back_off(key, now);
            let names: Vec<&str> = assets.iter().map(|a| a.name.as_str()).collect();
            summary.failed.push(format!(
                "{}/{} {} ({architecture}): several assets match: {}; make the pattern stricter",
                source.owner,
                source.repo,
                release.tag,
                names.join(", ")
            ));
        }
        jobs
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

    /// Download, extract and package within `BUILD_TIMEOUT`, then store
    /// and record the package (not cut short: a half stored package would
    /// leave a file behind).
    async fn build(&self, job: &Job<'_>, id: String) -> Result<Asset, String> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let prepared = tokio::time::timeout(BUILD_TIMEOUT, self.prepare(job, cancelled.clone()))
            .await
            .unwrap_or_else(|_| {
                // The packaging thread checks this between its steps.
                cancelled.store(true, Ordering::Relaxed);
                Err(format!("took more than {} s", BUILD_TIMEOUT.as_secs()))
            });
        let (deb, version) = prepared?;
        self.store_deb(job, id, deb, version).await
    }

    /// The package, built from the downloaded input.
    async fn prepare(
        &self,
        job: &Job<'_>,
        cancelled: Arc<AtomicBool>,
    ) -> Result<(Vec<u8>, String), String> {
        let data = self.download(job.input).await?;
        let recipe = job.recipe.recipe.clone();
        let version = deb_version(&job.release.tag, job.recipe.revision);
        let architecture = job.architecture.clone();
        let repository = format!("{}/{}", job.source.owner, job.source.repo);
        let input_name = job.input.name.clone();
        let mtime = u64::try_from(job.release.published_at.timestamp()).unwrap_or(0);
        tokio::task::spawn_blocking(move || {
            let binary = extract_binary_cancellable(
                &input_name,
                &data,
                recipe.binary_path.as_deref(),
                recipe.binary_name(),
                cancelled.clone(),
            )
            .map_err(|e| e.to_string())?;
            // The asset is no longer needed: free it before packaging.
            drop(data);
            if cancelled.load(Ordering::Relaxed) {
                return Err("cancelled".to_owned());
            }
            let deb = build_recipe_deb(RecipeBuild {
                recipe: &recipe,
                version: &version,
                architecture: &architecture,
                repository: &repository,
                binary,
                mtime,
            })
            .map_err(|e| e.to_string())?;
            Ok::<_, String>((deb, version))
        })
        .await
        .map_err(|e| format!("build interrupted: {e}"))?
    }

    /// Store, index and record a built package.
    async fn store_deb(
        &self,
        job: &Job<'_>,
        id: String,
        deb: Vec<u8>,
        version: String,
    ) -> Result<Asset, String> {
        let sha256 = sha256_hex(&deb);
        let size = deb.len() as u64;
        let (meta, _) =
            shelf_formats::parse_package(PackageFormat::Deb, Box::new(Borrowed(&deb)), size).await;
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
        let recorded = self
            .repo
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
            .await;
        if recorded.is_err() {
            // Nothing refers to the file, unless another package has the
            // same bytes: do not leave it behind.
            // When the list cannot be read, keep the file.
            let shared = self.repo.list_built_assets().await.map_or(true, |built| {
                built
                    .iter()
                    .any(|b| b.asset.built_storage_key() == Some(key.as_str()))
            });
            if !shared {
                let _ = self.store.delete(&key).await;
            }
        }
        recorded.map_err(|e| e.to_string())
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
                // A disabled source publishes nothing, but keeps what it
                // built: enabling it again needs no download.
                published.extend(
                    built
                        .iter()
                        .filter(|b| b.source_id == source_id)
                        .map(|b| b.asset.id),
                );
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
