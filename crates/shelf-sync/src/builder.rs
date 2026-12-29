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

use uuid::Uuid;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Duration, Utc};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use shelf_core::model::PackageFormat;
use shelf_core::package::MetaKey;
use shelf_core::range::{RangeError, RangeReader};
use shelf_core::recipe::{
    AssetMatcher, BUILT_PREFIX, SourceRecipe, built_asset_id, rpm_arch, upstream_version,
};
use shelf_core::release::{Asset, AssetData, Release};
use shelf_core::repository::{
    PackageMetaRepository, RecipeRepository, ReleaseRepository, SourceRepository, VersionClaim,
};
use shelf_core::shelf::{arch_matches, kept_releases};
use shelf_core::source::Source;
use shelf_forge::Forge;
use shelf_formats::deb_writer::build_recipe_deb;
use shelf_formats::extract::{MAX_BINARY_SIZE, extract_files_cancellable};
use shelf_formats::recipe_layout::RecipeBuild;
use shelf_formats::rpm_writer::{build_recipe_rpm, target_arch};
use shelf_signing::sigstore::{AttestationPolicy, TrustRoot};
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
/// The formats recipes build, when the source publishes them.
pub const BUILT_FORMATS: &[PackageFormat] = &shelf_core::recipe::RECIPE_FORMATS;

/// Largest checksum or signature file downloaded for the checks.
const MAX_CHECK_FILE: u64 = 1 << 20;

impl SkipReason {
    /// The reason in a sentence, for the task log.
    pub fn describe(&self) -> String {
        match self {
            Self::SourceDisabled => "the source is disabled".into(),
            Self::NoFormat => "the source publishes no format a recipe builds".into(),
            Self::VersionAgain { version, newer } => {
                format!("version {version} again (as {newer})")
            }
            Self::VersionPublished { version, by } => {
                format!("version {version} already published by {by}")
            }
            Self::VersionKept { version, from } => {
                format!("version {version} kept with the package {from} built")
            }
            Self::ArchitectureNotKept => "the source does not keep this architecture".into(),
            Self::NoAsset => "no asset of the release matches".into(),
            Self::SeveralAssets { assets } => {
                format!("several assets match: {}", assets.join(", "))
            }
            Self::NoRpmArchitecture => "RPM has no such architecture".into(),
            Self::NoArchArchitecture => "Arch Linux has no such architecture".into(),
            Self::NoAlpineArchitecture => "Alpine has no such architecture".into(),
            Self::InvalidRecipe { error } => format!("the recipe no longer validates: {error}"),
        }
    }
}

/// Why a format is not built for an architecture, if it is not.
fn format_skip(format: PackageFormat, arch: &str) -> Option<SkipReason> {
    use shelf_core::recipe::{alpine_arch, arch_arch};
    match format {
        PackageFormat::Rpm if rpm_arch(arch).is_none() => Some(SkipReason::NoRpmArchitecture),
        PackageFormat::Arch if arch_arch(arch).is_none() => Some(SkipReason::NoArchArchitecture),
        PackageFormat::Alpine if alpine_arch(arch).is_none() => {
            Some(SkipReason::NoAlpineArchitecture)
        }
        _ => None,
    }
}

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
    /// What was skipped on purpose, for the log.
    pub notes: Vec<String>,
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
    /// The formats this input is built into, of those the source publishes.
    formats: Vec<PackageFormat>,
}

/// Size of the parts a built package is written to the store in.
const PUT_PART: usize = 8 << 20;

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
        let bytes = Bytes::from(bytes);
        // One part at a time: each write is bounded by the store's timeout
        // on its own, not the whole package at once.
        let mut start = 0;
        while start < bytes.len() {
            let end = (start + PUT_PART).min(bytes.len());
            if let Err(e) = writer.write(bytes.slice(start..end)).await {
                let _ = writer.abort().await;
                return Err(e.to_string());
            }
            start = end;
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
    /// The Sigstore trust root of the keyless checks.
    trust_root: Arc<TrustRoot>,
    /// Failed builds and reports, by key (a built id, or what was
    /// reported), with when to try again.
    failures: Mutex<HashMap<String, Failure>>,
    /// Held while a built file is stored and recorded, and while pruning
    /// decides which files go: a file a build is storing is never deleted.
    blobs: tokio::sync::Mutex<()>,
}

/// A failed build or a report, kept until `retry_at`.
#[derive(Debug, Clone)]
struct Failure {
    source_id: Uuid,
    error: String,
    retry_at: DateTime<Utc>,
}

/// Where the package of one release, architecture and format stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildStatus {
    /// Published: the package's file name.
    Built { name: String },
    /// Failed; tried again at `retry_at` (or on a manual retry).
    Failed {
        error: String,
        retry_at: DateTime<Utc>,
    },
    /// Not built yet: the next rounds will.
    Pending,
    /// Not built, on purpose.
    Skipped { reason: SkipReason },
}

/// Why a package is not built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    SourceDisabled,
    /// The source publishes neither `deb` nor `rpm`.
    NoFormat,
    /// An older release with the same version as a newer one, none built
    /// yet.
    VersionAgain {
        version: String,
        newer: String,
    },
    /// Another release built a package of this version first: it keeps it.
    VersionPublished {
        version: String,
        by: String,
    },
    /// The release that built this version is gone from the forge or past
    /// the kept releases: its package is published with this one instead.
    VersionKept {
        version: String,
        from: String,
    },
    /// The source's architectures leave this one out.
    ArchitectureNotKept,
    /// No asset of the release matches the recipe's pattern.
    NoAsset,
    SeveralAssets {
        assets: Vec<String>,
    },
    /// RPM has no name for this Debian architecture.
    NoRpmArchitecture,
    /// Arch Linux has no name for this Debian architecture.
    NoArchArchitecture,
    /// Alpine has no name for this Debian architecture.
    NoAlpineArchitecture,
    /// The recipe breaks a rule set since it was stored.
    InvalidRecipe {
        error: String,
    },
}

/// Why a kept release (newest first) does not build a format for an
/// architecture, keyed by (release, format, architecture); absent when it
/// does. A version of a format and architecture belongs to the release
/// that built it first, removed releases included (`claims`), so a
/// published version never gets other bytes; with none built yet, to the
/// newest release giving it.
fn version_skips<'a>(
    releases: impl Iterator<Item = &'a Release>,
    source: &Source,
    matcher: &AssetMatcher,
    formats: &[PackageFormat],
    revision: u32,
    claims: &[VersionClaim],
) -> HashMap<(Uuid, PackageFormat, String), SkipReason> {
    let claimed: HashMap<(PackageFormat, &str, &str), &VersionClaim> = claims
        .iter()
        .filter(|c| c.revision == revision)
        .map(|c| ((c.format, c.architecture.as_str(), c.version.as_str()), c))
        .collect();
    let mut taken: HashMap<(PackageFormat, String, String), &str> = HashMap::new();
    let mut skips = HashMap::new();
    for release in releases {
        let raw = raw_inputs(release, matcher);
        for arch in matcher.architectures() {
            if !arch_matches(&source.rules.architectures, arch) {
                continue;
            }
            for &format in formats {
                if !matcher.has_pattern(arch, format)
                    || inputs_for(&raw, matcher, arch, format).len() != 1
                {
                    continue;
                }
                let version = shelf_core::recipe::format_version(format, &release.tag);
                let claim = claimed.get(&(format, arch, version.as_str())).copied();
                let reason = match claim {
                    Some(c) if c.release_id == release.id => None,
                    Some(c) if release.assets.iter().any(|a| a.id == c.asset_id) => {
                        Some(SkipReason::VersionKept {
                            version,
                            from: c.tag.clone(),
                        })
                    }
                    Some(c) => Some(SkipReason::VersionPublished {
                        version,
                        by: c.tag.clone(),
                    }),
                    None => match taken.entry((format, arch.to_owned(), version.clone())) {
                        std::collections::hash_map::Entry::Occupied(newer) => {
                            Some(SkipReason::VersionAgain {
                                version,
                                newer: (*newer.get()).to_owned(),
                            })
                        }
                        std::collections::hash_map::Entry::Vacant(free) => {
                            free.insert(&release.tag);
                            None
                        }
                    },
                };
                if let Some(reason) = reason {
                    skips.insert((release.id, format, arch.to_owned()), reason);
                }
            }
        }
    }
    skips
}

/// The build state of one package of a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildState {
    pub release_id: Uuid,
    pub tag: String,
    /// Debian architecture; empty when the whole release is skipped.
    pub architecture: String,
    /// None when no format is concerned (the whole release or input).
    pub format: Option<PackageFormat>,
    /// The raw asset built from.
    pub input: Option<String>,
    pub status: BuildStatus,
}

/// The SHA-256 of `data`, lowercase hex.
fn hex_sha256(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A checksum file holding only a SHA-256, without a file name.
fn lone_sha256(text: &str) -> Option<String> {
    let text = text.trim();
    (text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| text.to_ascii_lowercase())
}

/// Whether a checksum file names the binary of the input: `name` (a
/// base name) matches the last segment of `binaryPath`, or else the
/// installed binary's name, which the extraction looks for. Only a hint
/// of intent: the extracted bytes are what the hash is checked against.
fn binary_named(recipe: &shelf_core::recipe::Recipe, name: &str) -> bool {
    match recipe
        .binary_path
        .as_deref()
        .and_then(|p| p.rsplit('/').next())
    {
        Some(last) => shelf_formats::extract::glob_matches(last, name),
        None => name == recipe.binary_name(),
    }
}

/// The raw assets of a release that may be inputs: not the files the
/// upstream checks read.
fn raw_inputs<'a>(release: &'a Release, matcher: &AssetMatcher) -> Vec<&'a Asset> {
    release
        .assets
        .iter()
        .filter(|a| a.format == PackageFormat::Raw && !matcher.wants_for_checks(&a.name))
        .collect()
}

/// The assets of `raw` that are the input of `format` for `architecture`.
fn inputs_for<'a>(
    raw: &[&'a Asset],
    matcher: &AssetMatcher,
    architecture: &str,
    format: PackageFormat,
) -> Vec<&'a Asset> {
    raw.iter()
        .copied()
        .filter(|a| matcher.architecture_for(&a.name, format) == Some(architecture))
        .collect()
}

/// The failure of a build is the source's own: two sources building the
/// same bytes keep apart.
fn failure_key(source_id: Uuid, built_id: &str) -> String {
    format!("{source_id}/{built_id}")
}

/// A package written in memory, with its file name.
type Written = (Vec<u8>, String);

/// Each format's package, written or not.
type Packaged = Vec<(PackageFormat, String, Result<Written, String>)>;

/// What building one input gave: per format, its id and the package or
/// the error.
type Built = Vec<(PackageFormat, String, Result<Asset, String>)>;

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
            trust_root: Arc::new(TrustRoot::embedded()),
            failures: Mutex::new(HashMap::new()),
            blobs: tokio::sync::Mutex::new(()),
        }
    }

    /// Check keyless signatures and attestations against this trust root
    /// (refreshed with TUF) rather than the embedded one.
    #[must_use]
    pub fn with_trust_root(mut self, trust_root: Arc<TrustRoot>) -> Self {
        self.trust_root = trust_root;
        self
    }

    fn backed_off(&self, key: &str, now: DateTime<Utc>) -> bool {
        self.failure(key, now).is_some()
    }

    /// The failure of `key`, while it holds.
    fn failure(&self, key: &str, now: DateTime<Utc>) -> Option<Failure> {
        self.failures
            .lock()
            .expect("not poisoned")
            .get(key)
            .filter(|f| f.retry_at > now)
            .cloned()
    }

    fn back_off(&self, key: String, now: DateTime<Utc>, source_id: Uuid, error: String) {
        self.failures.lock().expect("not poisoned").insert(
            key,
            Failure {
                source_id,
                error,
                retry_at: now + BUILD_RETRY,
            },
        );
    }

    /// Report `message` once per `BUILD_RETRY` for `key`.
    fn report_once(
        &self,
        key: String,
        now: DateTime<Utc>,
        source_id: Uuid,
        summary: &mut BuildSummary,
        message: String,
    ) {
        if !self.backed_off(&key, now) {
            self.back_off(key, now, source_id, message.clone());
            summary.failed.push(message);
        }
    }

    /// Forget the failures and reports of a source: the next round tries
    /// everything again. Returns how many failed builds were forgotten.
    pub fn retry(&self, source_id: Uuid, now: DateTime<Utc>) -> usize {
        let mut failures = self.failures.lock().expect("not poisoned");
        let mut builds = 0;
        failures.retain(|key, f| {
            let keep = f.source_id != source_id;
            // Only failed builds still waiting: an expired one is tried
            // again anyway.
            if !keep && key.contains(BUILT_PREFIX) && f.retry_at > now {
                builds += 1;
            }
            keep
        });
        builds
    }

    /// Build the packages recipes ask for and no one built yet, at most
    /// `MAX_BUILDS_PER_ROUND` inputs: the rest waits for the next round, so
    /// indexing and publication of every source keep their pace. Each
    /// format of an input is built and retried on its own: an RPM that
    /// fails never holds the Debian package back.
    pub async fn build_pending(&self, now: DateTime<Utc>) -> Result<BuildSummary, String> {
        let mut summary = BuildSummary::default();
        let mut budget = MAX_BUILDS_PER_ROUND;
        let started = std::time::Instant::now();
        // Forget the failures whose delay is over.
        self.failures
            .lock()
            .expect("not poisoned")
            .retain(|_, f| f.retry_at > now);
        let recipes = self.repo.list_recipes().await.map_err(|e| e.to_string())?;
        let mut ready = Vec::new();
        for recipe in &recipes {
            let Some(source) = self
                .repo
                .find_source(recipe.source_id)
                .await
                .map_err(|e| e.to_string())?
            else {
                continue;
            };
            let formats: Vec<PackageFormat> = BUILT_FORMATS
                .iter()
                .copied()
                .filter(|f| source.rules.formats.contains(f))
                .collect();
            if !source.enabled || formats.is_empty() {
                continue;
            }
            // Stored before a rule it breaks (a name since reserved): its
            // packages stay as built, none is built until it is fixed.
            if let Err(e) = recipe.recipe.clone().validated() {
                self.report_once(
                    format!("invalid:{}:{}", source.id, recipe.revision),
                    now,
                    source.id,
                    &mut summary,
                    format!(
                        "{}/{}: recipe not built, fix or remove it: {e}",
                        source.owner, source.repo
                    ),
                );
                continue;
            }
            let releases = self
                .repo
                .list_releases(source.id)
                .await
                .map_err(|e| e.to_string())?;
            let claims = self
                .repo
                .version_claims(source.id)
                .await
                .map_err(|e| e.to_string())?;
            let matcher = recipe.recipe.matcher();
            ready.push((recipe, source, formats, releases, matcher, claims));
        }
        // The newest release of every recipe first, then the older ones:
        // when every revision is raised, each recipe soon has its current
        // version back. A pass builds no release of the other.
        for newest in [true, false] {
            for (recipe, source, formats, releases, matcher, claims) in &ready {
                let recipe = *recipe;
                // Two tags giving one version would publish two packages under
                // one name and version: one release builds it.
                let skips = version_skips(
                    kept_releases(source, releases, source.rules.include_prereleases),
                    source,
                    matcher,
                    formats,
                    recipe.revision,
                    claims,
                );
                for (i, release) in
                    kept_releases(source, releases, source.rules.include_prereleases).enumerate()
                {
                    if (i == 0) != newest {
                        continue;
                    }
                    for job in
                        self.jobs(source, recipe, matcher, formats, release, now, &mut summary)
                    {
                        let mut wanted = Vec::new();
                        for format in &job.formats {
                            if let Some(reason) =
                                skips.get(&(release.id, *format, job.architecture.clone()))
                            {
                                self.report_once(
                                    format!(
                                        "version:{}:{}:{}:{}",
                                        recipe.revision,
                                        release.id,
                                        format.as_str(),
                                        job.architecture
                                    ),
                                    now,
                                    source.id,
                                    &mut summary,
                                    format!(
                                        "{}/{} {} ({}, {}): {}, not built",
                                        source.owner,
                                        source.repo,
                                        release.tag,
                                        job.architecture,
                                        format.as_str(),
                                        reason.describe()
                                    ),
                                );
                                continue;
                            }
                            let id = built_asset_id(
                                recipe.revision,
                                *format,
                                &job.architecture,
                                &job.input.sha256,
                            );
                            if release.assets.iter().any(|a| a.forge_asset_id == id) {
                                continue;
                            }
                            if let Some(reason) = format_skip(*format, &job.architecture) {
                                let key = format!(
                                    "skip:{}:{}:{}:{}",
                                    source.id,
                                    recipe.revision,
                                    format.as_str(),
                                    job.architecture
                                );
                                if !self.backed_off(&key, now) {
                                    let note = format!(
                                        "{}/{} ({}, {}): not built: {}",
                                        source.owner,
                                        source.repo,
                                        job.architecture,
                                        format.as_str(),
                                        reason.describe()
                                    );
                                    self.back_off(key, now, source.id, note.clone());
                                    summary.notes.push(note);
                                }
                                continue;
                            }
                            // The id holds the input's SHA-256: new bytes try again.
                            if !self.backed_off(&failure_key(source.id, &id), now) {
                                wanted.push((*format, id));
                            }
                        }
                        if wanted.is_empty() {
                            continue;
                        }
                        if budget == 0 || started.elapsed() > ROUND_TIME {
                            summary.deferred += 1;
                            continue;
                        }
                        budget -= 1;
                        let ids: Vec<String> = wanted.iter().map(|(_, id)| id.clone()).collect();
                        let outcome = self.build(&job, wanted).await;
                        let label = |format: Option<PackageFormat>| {
                            format!(
                                "{}/{} {} ({}{})",
                                source.owner,
                                source.repo,
                                release.tag,
                                job.architecture,
                                format
                                    .map(|f| format!(", {}", f.as_str()))
                                    .unwrap_or_default()
                            )
                        };
                        match outcome {
                            // Download or extraction failed: every format waits.
                            Err(e) => {
                                for id in ids {
                                    self.back_off(
                                        failure_key(source.id, &id),
                                        now,
                                        source.id,
                                        e.clone(),
                                    );
                                }
                                summary.failed.push(format!("{}: {e}", label(None)));
                            }
                            Ok(results) => {
                                for (format, id, result) in results {
                                    match result {
                                        Ok(asset) => {
                                            self.failures
                                                .lock()
                                                .expect("not poisoned")
                                                .remove(&failure_key(source.id, &id));
                                            summary.built.push(asset.name);
                                        }
                                        Err(e) => {
                                            self.back_off(
                                                failure_key(source.id, &id),
                                                now,
                                                source.id,
                                                e.clone(),
                                            );
                                            summary
                                                .failed
                                                .push(format!("{}: {e}", label(Some(format))));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(summary)
    }

    /// The raw assets to build for one release: per architecture of the
    /// recipe that the source keeps, the input of each format (the same for
    /// all, unless the recipe scopes a pattern to some). Several assets
    /// matching the same architecture and format are reported (once per
    /// `BUILD_RETRY`) rather than guessed between.
    #[allow(clippy::too_many_arguments)]
    fn jobs<'a>(
        &self,
        source: &'a Source,
        recipe: &'a SourceRecipe,
        matcher: &AssetMatcher,
        formats: &[PackageFormat],
        release: &'a Release,
        now: DateTime<Utc>,
        summary: &mut BuildSummary,
    ) -> Vec<Job<'a>> {
        let raw = raw_inputs(release, matcher);
        let mut jobs: Vec<Job<'a>> = Vec::new();
        for architecture in matcher.architectures() {
            if !arch_matches(&source.rules.architectures, architecture) {
                continue;
            }
            for &format in formats {
                if !matcher.has_pattern(architecture, format) {
                    continue;
                }
                match inputs_for(&raw, matcher, architecture, format).as_slice() {
                    [] => {}
                    [input] => match jobs
                        .iter_mut()
                        .find(|j| j.architecture == architecture && j.input.id == input.id)
                    {
                        Some(job) => job.formats.push(format),
                        None => jobs.push(Job {
                            source,
                            recipe,
                            release,
                            input,
                            architecture: architecture.to_owned(),
                            formats: vec![format],
                        }),
                    },
                    // Not built anyway (planning says why): no ambiguity to fix.
                    _ if format_skip(format, architecture).is_some() => {}
                    several => {
                        let names: Vec<&str> = several.iter().map(|a| a.name.as_str()).collect();
                        self.report_once(
                            format!(
                                "several:{}:{}:{architecture}:{}",
                                recipe.revision,
                                release.id,
                                format.as_str()
                            ),
                            now,
                            source.id,
                            summary,
                            format!(
                                "{}/{} {} ({architecture}, {}): several assets match: {}; make the pattern stricter",
                                source.owner,
                                source.repo,
                                release.tag,
                                format.as_str(),
                                names.join(", ")
                            ),
                        );
                    }
                }
            }
        }
        jobs
    }

    /// Where each package of a source's recipe stands: per kept release,
    /// architecture of the recipe and format the source publishes. Empty
    /// without a recipe.
    pub async fn build_states(
        &self,
        source_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<Vec<BuildState>, String> {
        let err = |e: shelf_core::repository::PersistenceError| e.to_string();
        let (Some(source), Some(recipe)) = (
            self.repo.find_source(source_id).await.map_err(err)?,
            self.repo.find_recipe(source_id).await.map_err(err)?,
        ) else {
            return Ok(Vec::new());
        };
        let formats: Vec<PackageFormat> = BUILT_FORMATS
            .iter()
            .copied()
            .filter(|f| source.rules.formats.contains(f))
            .collect();
        let releases = self.repo.list_releases(source_id).await.map_err(err)?;
        let matcher = recipe.recipe.matcher();
        let mut states = Vec::new();
        // Nothing is built: say why, once per release, rather than leave
        // every package pending.
        let idle = if !source.enabled {
            Some(SkipReason::SourceDisabled)
        } else if formats.is_empty() {
            Some(SkipReason::NoFormat)
        } else if let Err(e) = recipe.recipe.clone().validated() {
            Some(SkipReason::InvalidRecipe { error: e.0 })
        } else {
            None
        };
        if let Some(reason) = idle {
            return Ok(
                kept_releases(&source, &releases, source.rules.include_prereleases)
                    .map(|release| BuildState {
                        release_id: release.id,
                        tag: release.tag.clone(),
                        architecture: String::new(),
                        format: None,
                        input: None,
                        status: BuildStatus::Skipped {
                            reason: reason.clone(),
                        },
                    })
                    .collect(),
            );
        }
        let claims = self.repo.version_claims(source_id).await.map_err(err)?;
        let skips = version_skips(
            kept_releases(&source, &releases, source.rules.include_prereleases),
            &source,
            &matcher,
            &formats,
            recipe.revision,
            &claims,
        );
        for release in kept_releases(&source, &releases, source.rules.include_prereleases) {
            let state = |architecture: &str, format, input: Option<&str>, status| BuildState {
                release_id: release.id,
                tag: release.tag.clone(),
                architecture: architecture.to_owned(),
                format,
                input: input.map(str::to_owned),
                status,
            };
            let raw = raw_inputs(release, &matcher);
            for arch in matcher.architectures() {
                if !arch_matches(&source.rules.architectures, arch) {
                    states.push(state(
                        arch,
                        None,
                        None,
                        BuildStatus::Skipped {
                            reason: SkipReason::ArchitectureNotKept,
                        },
                    ));
                    continue;
                }
                // A format without a pattern for this architecture is not
                // built there, by design: no state for it.
                let picks: Vec<(PackageFormat, Result<&Asset, SkipReason>)> = formats
                    .iter()
                    .filter(|&&format| matcher.has_pattern(arch, format))
                    .map(|&format| {
                        let pick = match inputs_for(&raw, &matcher, arch, format).as_slice() {
                            [] => Err(SkipReason::NoAsset),
                            [input] => Ok(*input),
                            several => Err(SkipReason::SeveralAssets {
                                assets: several.iter().map(|a| a.name.clone()).collect(),
                            }),
                        };
                        // A format not built anyway says why, rather than
                        // what its input lacks.
                        let pick = pick.map_err(|e| format_skip(format, arch).unwrap_or(e));
                        let pick = pick.and_then(|input| {
                            match skips.get(&(release.id, format, arch.to_owned())) {
                                Some(reason) => Err(reason.clone()),
                                None => Ok(input),
                            }
                        });
                        (format, pick)
                    })
                    .collect();
                // No format has an input, for the same reason: one state for
                // the architecture.
                if let Some((_, Err(first))) = picks.first()
                    && picks.iter().all(|(_, p)| p.as_ref().err() == Some(first))
                {
                    states.push(state(
                        arch,
                        None,
                        None,
                        BuildStatus::Skipped {
                            reason: first.clone(),
                        },
                    ));
                    continue;
                }
                for (format, pick) in picks {
                    let input = match pick {
                        Ok(input) => input,
                        Err(reason) => {
                            states.push(state(
                                arch,
                                Some(format),
                                None,
                                BuildStatus::Skipped { reason },
                            ));
                            continue;
                        }
                    };
                    let id = built_asset_id(recipe.revision, format, arch, &input.sha256);
                    let status = if let Some(built) =
                        release.assets.iter().find(|a| a.forge_asset_id == id)
                    {
                        BuildStatus::Built {
                            name: built.name.clone(),
                        }
                    } else if let Some(reason) = format_skip(format, arch) {
                        BuildStatus::Skipped { reason }
                    } else if let Some(failure) = self.failure(&failure_key(source_id, &id), now) {
                        BuildStatus::Failed {
                            error: failure.error,
                            retry_at: failure.retry_at,
                        }
                    } else {
                        BuildStatus::Pending
                    };
                    states.push(state(arch, Some(format), Some(&input.name), status));
                }
            }
        }
        Ok(states)
    }

    /// Download an input: at most `MAX_INPUT_SIZE` bytes, with the
    /// SHA-256 the forge publishes.
    async fn download(&self, source: &Source, input: &Asset) -> Result<Vec<u8>, String> {
        let (data, sha) = self.fetch(source, input, MAX_INPUT_SIZE).await?;
        if input.sha256.is_empty() || sha != input.sha256 {
            return Err(format!(
                "{} does not match the digest the forge publishes",
                input.name
            ));
        }
        Ok(data)
    }

    /// Download a checksum or signature file: at most `MAX_CHECK_FILE`
    /// bytes, with the forge's SHA-256 if it publishes one (Forgejo and
    /// Gitea only know the digests a checksum file lists; the signature
    /// is what vouches for these files).
    async fn download_check(&self, source: &Source, asset: &Asset) -> Result<Vec<u8>, String> {
        let (data, sha) = self.fetch(source, asset, MAX_CHECK_FILE).await?;
        if !asset.sha256.is_empty() && sha != asset.sha256 {
            return Err(format!(
                "{} does not match the digest the forge publishes",
                asset.name
            ));
        }
        Ok(data)
    }

    /// The bytes of an asset of `source`, at most `cap` of them, and their
    /// SHA-256.
    async fn fetch(
        &self,
        source: &Source,
        asset: &Asset,
        cap: u64,
    ) -> Result<(Vec<u8>, String), String> {
        let too_large = || format!("{} is larger than {cap} bytes", asset.name);
        if asset.size > cap {
            return Err(too_large());
        }
        let download = self
            .forge
            .download(
                &shelf_forge::SourceOrigin::from(source),
                &asset.download_url,
            )
            .await
            .map_err(|e| format!("downloading {}: {e}", asset.name))?;
        let mut body = download.body;
        let mut data = Vec::with_capacity(usize::try_from(asset.size).unwrap_or(0));
        let mut hasher = Sha256::new();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|e| format!("downloading {}: {e}", asset.name))?;
            if (data.len() + chunk.len()) as u64 > cap {
                return Err(too_large());
            }
            hasher.update(&chunk);
            data.extend_from_slice(&chunk);
        }
        let sha: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Ok((data, sha))
    }

    /// Download the input once and write one package per format of
    /// `wanted` (with its built asset id) within `BUILD_TIMEOUT`, then
    /// store and record each on its own (not cut short: a half stored
    /// package would leave a file behind).
    async fn build(
        &self,
        job: &Job<'_>,
        wanted: Vec<(PackageFormat, String)>,
    ) -> Result<Built, String> {
        let deadline = tokio::time::Instant::now() + BUILD_TIMEOUT;
        let too_long = || format!("took more than {} s", BUILD_TIMEOUT.as_secs());
        let (data, binary_sha) = tokio::time::timeout_at(deadline, async {
            let data = self.download(job.source, job.input).await?;
            let binary_sha = self.verify(job, &data).await?;
            Ok::<_, String>((data, binary_sha))
        })
        .await
        .map_err(|_| too_long())??;
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut packaging = Self::package(job, wanted, data, binary_sha, cancelled.clone());
        let written = match tokio::time::timeout_at(deadline, &mut packaging).await {
            Ok(joined) => joined.map_err(|e| format!("build interrupted: {e}"))??,
            Err(_) => {
                // The packaging thread checks this between its steps: wait
                // for it, so that cut builds never pile up in the background.
                cancelled.store(true, Ordering::Relaxed);
                let _ = packaging.await;
                return Err(too_long());
            }
        };
        let mut out = Vec::new();
        for (format, id, result) in written {
            let stored = match result {
                Ok((bytes, name)) => self.store_built(job, format, id.clone(), bytes, name).await,
                Err(e) => Err(e),
            };
            out.push((format, id, stored));
        }
        Ok(out)
    }

    /// Write the packages of `wanted` from the downloaded input, on a
    /// blocking thread that checks `cancelled` between its steps.
    fn package(
        job: &Job<'_>,
        wanted: Vec<(PackageFormat, String)>,
        data: Vec<u8>,
        binary_sha: Option<String>,
        cancelled: Arc<AtomicBool>,
    ) -> tokio::task::JoinHandle<Result<Packaged, String>> {
        let recipe = job.recipe.recipe.clone();
        let upstream = upstream_version(&job.release.tag);
        let revision = job.recipe.revision;
        let architecture = job.architecture.clone();
        let repository = format!("{}/{}", job.source.owner, job.source.repo);
        let input_name = job.input.name.clone();
        let mtime = u64::try_from(job.release.published_at.timestamp()).unwrap_or(0);
        tokio::task::spawn_blocking(move || {
            let sources: Vec<&str> = recipe.files.iter().map(|f| f.source.as_str()).collect();
            let (binary, extras) = extract_files_cancellable(
                &input_name,
                &data,
                recipe.binary_path.as_deref(),
                recipe.binary_name(),
                &sources,
                cancelled.clone(),
            )
            .map_err(|e| e.to_string())?;
            // The asset is no longer needed: free it before packaging.
            drop(data);
            if let Some(expected) = &binary_sha
                && hex_sha256(&binary) != *expected
            {
                return Err(format!(
                    "the binary extracted from {input_name} does not have the SHA-256 its checksum file lists"
                ));
            }
            if cancelled.load(Ordering::Relaxed) {
                return Err("cancelled".to_owned());
            }
            let name = &recipe.package_name;
            let built: Packaged = wanted
                .into_iter()
                .map(|(format, id)| {
                    if cancelled.load(Ordering::Relaxed) {
                        return (format, id, Err("cancelled".to_owned()));
                    }
                    // Every format borrows the binary and the extra files.
                    let build = RecipeBuild {
                        recipe: &recipe,
                        upstream: &upstream,
                        revision,
                        architecture: &architecture,
                        repository: &repository,
                        binary: &binary,
                        extras: &extras,
                        mtime,
                    };
                    let result = match format {
                        PackageFormat::Rpm => target_arch(&architecture)
                            .and_then(|arch| {
                                build_recipe_rpm(build).map(|b| {
                                    (b, format!("{name}-{upstream}-{revision}.{arch}.rpm"))
                                })
                            })
                            .map_err(|e| e.to_string()),
                        PackageFormat::Arch => {
                            shelf_formats::arch_writer::target_arch(&architecture)
                                .and_then(|arch| {
                                    shelf_formats::arch_writer::build_recipe_arch(build).map(|b| {
                                        (
                                            b,
                                            shelf_formats::arch_writer::file_name(
                                                name, &upstream, revision, arch,
                                            ),
                                        )
                                    })
                                })
                                .map_err(|e| e.to_string())
                        }
                        PackageFormat::Alpine => {
                            shelf_formats::alpine_writer::build_recipe_apk(build)
                                .map(|b| {
                                    let version = shelf_core::recipe::alpine_version(&upstream);
                                    (b, format!("{name}-{version}-r{revision}.apk"))
                                })
                                .map_err(|e| e.to_string())
                        }
                        _ => build_recipe_deb(build)
                            .map(|b| {
                                (
                                    b,
                                    format!("{name}_{upstream}-{revision}_{architecture}.deb"),
                                )
                            })
                            .map_err(|e| e.to_string()),
                    };
                    (format, id, result)
                })
                .collect();
            Ok::<_, String>(built)
        })
    }

    /// The one raw asset of the release `matches` names, for the checks.
    fn check_file<'a>(
        &self,
        job: &Job<'a>,
        matches: impl Fn(&str) -> bool,
        what: &str,
    ) -> Result<&'a Asset, String> {
        let found: Vec<&Asset> = job
            .release
            .assets
            .iter()
            .filter(|a| a.format == PackageFormat::Raw && matches(&a.name))
            .collect();
        match found.as_slice() {
            [one] => Ok(one),
            [] => Err(format!("the release has no {what}")),
            several => Err(format!(
                "several {what}s: {}",
                several
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// The upstream project's own checks, before packaging: its checksum
    /// file lists the input with the same SHA-256, and the signed file
    /// (the checksum file, or else the input) carries a valid minisign or
    /// cosign signature. The SHA-256 the extracted binary must have, when
    /// the input's own checksum file lists that binary rather than the
    /// input.
    async fn verify(&self, job: &Job<'_>, data: &[u8]) -> Result<Option<String>, String> {
        let recipe = &job.recipe.recipe;
        let Some(verify) = &recipe.verify else {
            return Ok(None);
        };
        let mut binary_sha = None;
        let sums = match &verify.checksums {
            Some(_) => {
                let file = match verify.checksums_template() {
                    Some(template) => {
                        let name = template.file_of(&job.input.name);
                        self.check_file(job, |n| n == name, &format!("checksum file {name}"))?
                    }
                    None => {
                        let matcher = recipe.matcher();
                        self.check_file(job, |n| matcher.is_checksums(n), "checksum file")?
                    }
                };
                let bytes = self.download_check(job.source, file).await?;
                let text = String::from_utf8_lossy(&bytes);
                let mut listed = shelf_forge::checksums::parse(&file.name, &text);
                // An input's own file may hold the bare hash, or name its
                // file `-` (`sha256sum < file`).
                if verify.checksums_template().is_some() {
                    if let Some(hex) = lone_sha256(&text) {
                        listed.entry(job.input.name.clone()).or_insert(hex);
                    }
                    if listed.len() == 1
                        && let Some(hex) = listed.remove("-")
                    {
                        listed.insert(job.input.name.clone(), hex);
                    }
                }
                match listed.get(&job.input.name) {
                    Some(sha) if sha.eq_ignore_ascii_case(&job.input.sha256) => {}
                    Some(_) => {
                        return Err(format!(
                            "{} lists another SHA-256 for {}",
                            file.name, job.input.name
                        ));
                    }
                    // The input's own file listing only the binary (a
                    // build path, `target/…/tool`): checked once extracted.
                    None if verify.checksums_template().is_some() && listed.len() == 1 => {
                        let (listed_name, sha) = listed.iter().next().expect("one entry");
                        if !binary_named(recipe, listed_name) {
                            return Err(format!(
                                "{} lists neither {} nor its binary ({listed_name})",
                                file.name, job.input.name
                            ));
                        }
                        if !recipe.files.is_empty() {
                            return Err(format!(
                                "{} vouches for the binary only: the other files the recipe \
                                 takes from {} would go unchecked",
                                file.name, job.input.name
                            ));
                        }
                        binary_sha = Some(sha.to_ascii_lowercase());
                    }
                    None => {
                        return Err(format!("{} does not list {}", file.name, job.input.name));
                    }
                }
                Some((file.name.clone(), bytes))
            }
            None => None,
        };
        let (signed_name, signed): (&str, &[u8]) = match &sums {
            Some((name, bytes)) => (name, bytes),
            None => (&job.input.name, data),
        };
        if let Some(key) = &verify.minisign_key {
            let name = format!("{signed_name}.minisig");
            let sig = self.check_file(job, |n| n == name, "minisign signature")?;
            let sig =
                String::from_utf8_lossy(&self.download_check(job.source, sig).await?).into_owned();
            let tag = verify.minisign_tag.then_some(job.release.tag.as_str());
            shelf_signing::upstream::verify_minisign(key, &sig, signed, signed_name, tag)
                .map_err(|e| format!("{name}: {e}"))?;
        }
        if let Some(key) = &verify.cosign_key {
            let name = format!("{signed_name}.sig");
            let sig = self.check_file(job, |n| n == name, "cosign signature")?;
            let sig =
                String::from_utf8_lossy(&self.download_check(job.source, sig).await?).into_owned();
            shelf_signing::upstream::verify_cosign(key, &sig, signed)
                .map_err(|e| format!("{name}: {e}"))?;
        }
        if let Some(check) = &verify.sigstore {
            let name = check
                .template()
                .ok_or("verify.sigstore.bundle names no file")?
                .file_of(signed_name);
            let bundle = self.check_file(job, |n| n == name, &format!("Sigstore bundle {name}"))?;
            let bundle = self.download_check(job.source, bundle).await?;
            shelf_signing::sigstore::verify_bundle(
                &self.trust_root.verifier(),
                &bundle,
                &hex_sha256(signed),
                &check.identity_for(&job.release.tag),
                check.issuer(),
            )
            .map_err(|e| format!("{name}: {e}"))?;
        }
        if let Some(check) = &verify.attestation {
            // The input itself, or else the checksum file that lists it.
            let mut files = vec![(job.input.name.as_str(), hex_sha256(data))];
            if let Some((name, bytes)) = &sums {
                files.push((name, hex_sha256(bytes)));
            }
            self.verify_attestation(job, check, &files).await?;
        }
        Ok(binary_sha)
    }

    /// A GitHub artifact attestation of one of `files` (name, SHA-256),
    /// by a workflow of the repository the check names (the source's by
    /// default): any attestation that verifies is enough.
    async fn verify_attestation(
        &self,
        job: &Job<'_>,
        check: &shelf_core::recipe::AttestationCheck,
        files: &[(&str, String)],
    ) -> Result<(), String> {
        let github = self
            .repo
            .forge_id(shelf_core::model::ForgeKind::Github)
            .await
            .map_err(|e| e.to_string())?;
        if job.source.forge_id != github {
            return Err("attestations need a GitHub source".into());
        }
        let repository = check
            .repository
            .clone()
            .unwrap_or_else(|| format!("{}/{}", job.source.owner, job.source.repo));
        let (owner, repo) = repository
            .split_once('/')
            .ok_or("verify.attestation.repository is not owner/repo")?;
        let git_ref = check.ref_for(&job.release.tag);
        // Validation requires it: any workflow, on any branch, proves
        // nothing.
        let workflow = check
            .workflow
            .as_deref()
            .ok_or("verify.attestation.workflow is required")?;
        let policy = AttestationPolicy {
            repository: &repository,
            workflow,
            git_ref: git_ref.as_deref(),
        };
        let verifier = self.trust_root.verifier();
        let mut refused = Vec::new();
        for (name, sha256) in files {
            let bundles = self
                .forge
                .attestations(&shelf_forge::RepoRef::new(owner, repo), sha256)
                .await
                .map_err(|e| format!("attestations of {name}: {e}"))?;
            for (i, bundle) in bundles.iter().enumerate() {
                match shelf_signing::sigstore::verify_attestation(
                    &verifier, bundle, sha256, &policy,
                ) {
                    Ok(signer) => {
                        log::info!(
                            "{name} of {repository} {}: attested by {signer}",
                            job.release.tag
                        );
                        return Ok(());
                    }
                    Err(e) => refused.push(format!("{name} #{}: {e}", i + 1)),
                }
            }
        }
        let names: Vec<&str> = files.iter().map(|(n, _)| *n).collect();
        if refused.is_empty() {
            Err(format!(
                "{repository} holds no build provenance attestation of {}",
                names.join(" or ")
            ))
        } else {
            Err(format!(
                "no attestation of {} passes: {}",
                names.join(" or "),
                refused.join("; ")
            ))
        }
    }

    /// Store, index and record one built package.
    async fn store_built(
        &self,
        job: &Job<'_>,
        format: PackageFormat,
        id: String,
        bytes: Vec<u8>,
        name: String,
    ) -> Result<Asset, String> {
        let sha256 = sha256_hex(&bytes);
        let size = bytes.len() as u64;
        let (meta, _) =
            shelf_formats::parse_package(format, Box::new(Borrowed(&bytes)), size).await;
        let meta = meta.map_err(|e| format!("the built {name} does not parse: {e}"))?;
        let parser_version = shelf_formats::parser_versions()
            .get(format)
            .ok_or_else(|| format!("no parser for {}", format.as_str()))?;
        let key = built_key(&sha256);
        let _blobs = self.blobs.lock().await;
        self.store.put(&key, bytes).await?;
        let content_type = match format {
            PackageFormat::Rpm => "application/x-rpm",
            PackageFormat::Arch => "application/zstd",
            PackageFormat::Alpine => "application/octet-stream",
            _ => "application/vnd.debian.binary-package",
        };
        let recorded = async {
            self.repo
                .store_package_meta(
                    &MetaKey {
                        format,
                        parser_version,
                        sha256: sha256.clone(),
                        scope: job.source.id,
                    },
                    meta,
                )
                .await?;
            self.repo
                .record_built_asset(
                    job.release.id,
                    AssetData {
                        forge_asset_id: id,
                        name,
                        size,
                        sha256,
                        sha256_claimed: false,
                        download_url: format!("{BUILT_PREFIX}{key}"),
                        content_type: Some(content_type.into()),
                        format,
                    },
                )
                .await
        }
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

    /// Delete the source `id` with its built files, under the lock builds
    /// store files with: a build of the source cannot record a file the
    /// deletion misses, and another source storing the same bytes keeps
    /// its file. Once the source is deleted, returns the files left
    /// behind, with why, rather than an error.
    pub async fn delete_source(
        &self,
        id: Uuid,
    ) -> Result<Vec<(String, String)>, shelf_core::repository::PersistenceError> {
        let _blobs = self.blobs.lock().await;
        let built_keys = |built: Vec<shelf_core::repository::BuiltAsset>, only: Option<Uuid>| {
            built
                .into_iter()
                .filter(|b| only.is_none_or(|id| b.source_id == id))
                .filter_map(|b| b.asset.built_storage_key().map(str::to_owned))
                .collect::<HashSet<String>>()
        };
        let keys = built_keys(self.repo.list_built_assets().await?, Some(id));
        self.repo.delete_source(id).await?;
        // The source is gone: what follows can only leave files behind.
        let used = match self.repo.list_built_assets().await {
            Ok(built) => built_keys(built, None),
            Err(e) => {
                let why = format!("left behind, the built assets could not be read: {e}");
                return Ok(keys.into_iter().map(|k| (k, why.clone())).collect());
            }
        };
        let mut failed = Vec::new();
        for key in keys.iter().filter(|k| !used.contains(*k)) {
            if let Err(e) = self.store.delete(key).await {
                failed.push((key.clone(), e));
            }
        }
        Ok(failed)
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
            let invalid = self
                .repo
                .find_recipe(source_id)
                .await
                .map_err(|e| e.to_string())?
                .is_some_and(|r| r.recipe.validated().is_err());
            if !source.enabled || invalid {
                // A disabled source, or one whose recipe no longer
                // validates, publishes nothing but keeps what it built:
                // enabling or fixing it needs no download.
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
                    // A format the source no longer publishes goes too.
                    .filter(|a| a.is_built() && source.rules.formats.contains(&a.format))
                    .map(|a| a.id),
            );
        }

        let gone: Vec<_> = built
            .into_iter()
            .filter(|b| !(published.contains(&b.asset.id) || listed.contains(&b.asset.sha256)))
            .collect();
        let mut summary = PruneBuilt::default();
        let _blobs = self.blobs.lock().await;
        for b in &gone {
            self.repo
                .delete_built_asset(b.asset.id)
                .await
                .map_err(|e| e.to_string())?;
        }
        // Read again under the lock: two recipes may build the same bytes,
        // and a build may have recorded them since the list above.
        let still: HashSet<String> = self
            .repo
            .list_built_assets()
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|b| b.asset.sha256)
            .collect();
        for b in gone {
            if !still.contains(&b.asset.sha256)
                && let Some(key) = b.asset.built_storage_key()
            {
                self.store.delete(key).await?;
            }
            summary.deleted.push(b.asset.name);
        }
        Ok(summary)
    }
}
