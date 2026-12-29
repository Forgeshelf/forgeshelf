//! Publication: turns the content of each shelf channel into an immutable,
//! signed snapshot, and switches clients to it.
//!
//! A channel is republished only when what it is built from changes (its
//! packages, the signing key, the generator); a channel waiting for package
//! headers keeps serving its previous snapshot.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use shelf_core::environment::{
    ALL_VERSIONS, Environment, EnvironmentVersion, NewEnvironmentVersion, VersionSource,
    rollback_target,
};
use shelf_core::model::{Channel, ShelfFormat};
use shelf_core::package::ParserVersions;
use shelf_core::repository::{
    EnvironmentRepository, ForgeRepository, PackageMetaRepository, PersistenceError,
    ReleaseRepository, ShelfRepository, SigningKeyRepository, SnapshotRepository, SourceRepository,
};
use shelf_core::shelf::{Shelf, ShelfContent, ShelfPackage, shelf_content};
use shelf_core::snapshot::NewSnapshot;
use shelf_formats::apt::{self, AptPackage, Suite};
use shelf_formats::deb::DebControl;
use shelf_formats::fdroid::{self, FdroidPackage, FdroidRepo};
use shelf_formats::rpm::RpmHeader;
use shelf_formats::rpm_repo::{self, RpmPackage};
use shelf_signing::{Signer, SigningError};
use uuid::Uuid;

/// Bump when generated files change for the same packages: every channel
/// is republished.
pub const GENERATOR_VERSION: u32 = 2;

pub const ORIGIN: &str = "Forgeshelf";

#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error(transparent)]
    Persistence(#[from] PersistenceError),
    #[error(transparent)]
    Signing(#[from] SigningError),
    #[error(transparent)]
    Format(#[from] shelf_formats::FormatError),
    #[error("stored header of {0} is unreadable: {1}")]
    Meta(String, String),
    /// Promoting a channel that has no snapshot yet.
    #[error("the {0} channel is not published yet")]
    NotPublished(&'static str),
    /// Rolling back an environment without an earlier version.
    #[error("no earlier version to roll back to")]
    NothingToRollBack,
    #[error("blob {0} of the published files is missing")]
    MissingBlob(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishOutcome {
    Published {
        packages: usize,
        duplicates: Vec<Duplicate>,
    },
    Unchanged,
    /// Headers still to index: the previous snapshot stays current, signed
    /// again (`resigned`) when its apt `Valid-Until` was due.
    Waiting {
        pending: usize,
        resigned: bool,
    },
    /// No generator for the format yet (F-Droid).
    Unsupported,
    /// Unchanged, its apt `Valid-Until` renewed: the current snapshot
    /// signed again, in place.
    Resigned,
}

/// The same package from several sources of a channel: apt and dnf pick
/// one, Alpine and pacman list only one, AppImage's `latest/` goes to the
/// newest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Duplicate {
    /// `name version (arch)`, or the AppImage's `latest/<name>-<arch>.AppImage`.
    pub package: String,
    /// `owner/repo` of each source, sorted.
    pub sources: Vec<String>,
}

/// Architectures a package of any architecture is listed under.
const ANY_ARCH: [&str; 3] = ["all", "noarch", "any"];

/// The packages of a channel that several of its sources publish. An
/// architecture-independent package (`all`, `noarch`, `any`) is listed
/// under every architecture, so it collides with each of them.
pub fn duplicates(format: ShelfFormat, packages: &[ShelfPackage]) -> Vec<Duplicate> {
    use std::collections::{BTreeMap, BTreeSet};
    type Sources<'a> = BTreeMap<Uuid, &'a str>;
    // (name, version) or the AppImage address, then architecture.
    let mut by_package: BTreeMap<String, BTreeMap<&str, Sources<'_>>> = BTreeMap::new();
    for p in packages {
        let (key, arch) = if format == ShelfFormat::AppImage {
            let (name, _) = shelf_formats::appimage::name_and_version(&p.asset.name);
            (format!("latest/{name}-{}.AppImage", p.summary.arch), "")
        } else {
            (
                format!("{} {}", p.summary.name, p.summary.version),
                p.summary.arch.as_str(),
            )
        };
        by_package
            .entry(key)
            .or_default()
            .entry(arch)
            .or_default()
            .insert(p.source_id, &p.repo);
    }
    let mut found = Vec::new();
    for (key, arches) in by_package {
        let any: Sources<'_> = arches
            .iter()
            .filter(|(arch, _)| ANY_ARCH.contains(arch))
            .flat_map(|(_, sources)| sources.clone())
            .collect();
        let specific: Vec<(&str, Sources<'_>)> = arches
            .iter()
            .filter(|(arch, _)| !ANY_ARCH.contains(arch))
            .map(|(arch, sources)| (*arch, sources.clone()))
            .collect();
        let groups: Vec<(&str, Sources<'_>)> = if specific.is_empty() {
            let arch = arches.keys().next().copied().unwrap_or_default();
            vec![(arch, any)]
        } else {
            specific
                .into_iter()
                .map(|(arch, mut sources)| {
                    sources.extend(any.clone());
                    (arch, sources)
                })
                .collect()
        };
        for (arch, sources) in groups {
            if sources.len() < 2 {
                continue;
            }
            found.push(Duplicate {
                package: if arch.is_empty() {
                    key.clone()
                } else {
                    format!("{key} ({arch})")
                },
                sources: sources
                    .into_values()
                    .map(str::to_owned)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            });
        }
    }
    found
}

/// Every repository the publisher needs.
pub trait PublishRepository:
    ForgeRepository
    + ShelfRepository
    + SourceRepository
    + ReleaseRepository
    + PackageMetaRepository
    + SnapshotRepository
    + EnvironmentRepository
    + SigningKeyRepository
{
}

impl<T> PublishRepository for T where
    T: ForgeRepository
        + ShelfRepository
        + SourceRepository
        + ReleaseRepository
        + PackageMetaRepository
        + SnapshotRepository
        + EnvironmentRepository
        + SigningKeyRepository
{
}

/// What publishing one shelf channel did.
pub type ChannelOutcome = (Shelf, Channel, Result<PublishOutcome, PublishError>);

pub struct Publisher<R> {
    repo: Arc<R>,
    signer: Signer,
    versions: ParserVersions,
    /// `https://packages.example.org`: F-Droid indexes announce their
    /// address; relative without it.
    public_url: Option<String>,
    /// Signs `entry.jar` and `index-v1.jar`; without it (tests), only the
    /// JSON files are published.
    jar: Option<shelf_signing::jar::JarSigner>,
    /// Shelves managed for each source (`/gh/{owner}/{repo}`).
    source_shelves: bool,
    /// Unlocks the shelves' own keys.
    passphrase: Option<String>,
    shelf_keys: std::sync::Mutex<std::collections::HashMap<String, Keys>>,
    /// How long an apt `Release` stays valid (`Valid-Until`); for ever
    /// without it.
    apt_valid: Option<chrono::Duration>,
}

/// The keys signing one shelf.
#[derive(Clone)]
struct Keys {
    signer: Signer,
    jar: Option<shelf_signing::jar::JarSigner>,
}

impl<R: PublishRepository> Publisher<R> {
    pub fn repo(&self) -> &Arc<R> {
        &self.repo
    }

    pub fn new(repo: Arc<R>, signer: Signer) -> Self {
        Self {
            repo,
            signer,
            versions: shelf_formats::parser_versions(),
            public_url: None,
            jar: None,
            source_shelves: true,
            passphrase: None,
            shelf_keys: std::sync::Mutex::default(),
            apt_valid: None,
        }
    }

    /// Dates apt metadata `Valid-Until` this many days after it is signed
    /// (`FORGESHELF_APT_VALID_DAYS`), signing it again once half of them
    /// are gone.
    #[must_use]
    pub fn with_apt_valid_days(mut self, days: Option<u32>) -> Self {
        self.apt_valid = days.map(|d| chrono::Duration::days(i64::from(d)));
        self
    }

    /// The `Valid-Until` of apt metadata signed at `now`.
    fn valid_until(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.apt_valid.map(|valid| now + valid)
    }

    /// The `Valid-Until` of `shelf`'s metadata signed at `now`: apt only.
    fn apt_valid_until(&self, shelf: &Shelf, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.valid_until(now)
            .filter(|_| shelf.format == ShelfFormat::Apt)
    }

    /// Whether apt metadata valid until `until` must be signed again at
    /// `now`: half its validity gone, longer than configured, or a
    /// `Valid-Until` no longer wanted, or missing.
    fn resign_due(&self, until: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
        match (self.apt_valid, until) {
            (None, None) => false,
            (Some(valid), Some(until)) => until - now <= valid / 2 || until - now > valid,
            _ => true,
        }
    }

    /// Unlocks the keys shelves sign with (`FORGESHELF_SIGNING_KEY_PASSPHRASE`).
    #[must_use]
    pub fn with_passphrase(mut self, passphrase: Option<String>) -> Self {
        self.passphrase = passphrase;
        self
    }

    /// Turns the shelves managed for each source on or off.
    #[must_use]
    pub fn with_source_shelves(mut self, on: bool) -> Self {
        self.source_shelves = on;
        self
    }

    /// The key signing F-Droid indexes.
    #[must_use]
    pub fn with_jar_signer(mut self, jar: shelf_signing::jar::JarSigner) -> Self {
        self.jar = Some(jar);
        self
    }

    /// The address clients reach the server at, without a trailing slash.
    #[must_use]
    pub fn with_public_url(mut self, url: Option<String>) -> Self {
        self.public_url = url.map(|u| u.trim_end_matches('/').to_owned());
        self
    }

    /// Every channel of every shelf. One channel failing (unreadable header,
    /// database error) does not keep the others from being published.
    pub async fn publish_all(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<ChannelOutcome>, PublishError> {
        if let Err(e) = self.sync_source_shelves().await {
            log::error!("updating the shelves managed for sources failed: {e}");
        }
        let mut outcomes = Vec::new();
        for shelf in self.repo.list_shelves().await? {
            for channel in Channel::ALL.iter().copied() {
                let outcome = self.publish(&shelf, channel, now).await;
                outcomes.push((shelf.clone(), channel, outcome));
            }
        }
        Ok(outcomes)
    }

    /// Creates and deletes the shelves managed for each source (none when
    /// they are turned off). New ones take the visibility of the default
    /// shelf of their format.
    pub async fn sync_source_shelves(&self) -> Result<(usize, usize), PublishError> {
        let wanted = if self.source_shelves {
            // `/gh/{owner}/{repo}`: GitHub sources only; those of other
            // forges are served by the shelves that include them.
            let github = self
                .repo
                .forge_id(shelf_core::model::ForgeKind::Github)
                .await?;
            let sources: Vec<_> = self
                .repo
                .list_sources()
                .await?
                .into_iter()
                .filter(|s| s.forge_id == github)
                .collect();
            shelf_core::shelf::source_shelves(&sources)
        } else {
            Vec::new()
        };
        let defaults: Vec<(ShelfFormat, shelf_core::model::Visibility)> = self
            .repo
            .list_shelves()
            .await?
            .into_iter()
            .filter(|s| s.slug == "default")
            .map(|s| (s.format, s.visibility))
            .collect();
        let visibility = move |format: ShelfFormat| {
            defaults
                .iter()
                .find(|(f, _)| *f == format)
                .map_or(shelf_core::model::Visibility::Public, |(_, v)| *v)
        };
        Ok(self.repo.sync_source_shelves(&wanted, &visibility).await?)
    }

    /// Publishes a channel again if its content changed. Whatever happens,
    /// the snapshot it serves is signed again when its apt `Valid-Until` is
    /// due: a publication that keeps failing must not let it expire.
    pub async fn publish(
        &self,
        shelf: &Shelf,
        channel: Channel,
        now: DateTime<Utc>,
    ) -> Result<PublishOutcome, PublishError> {
        let outcome = self.publish_content(shelf, channel, now).await;
        if outcome.is_err()
            && let Ok(Some(current)) = self.repo.current_snapshot(shelf.id, channel).await
            && self.expiring(shelf, &current, now)
            && let Err(e) = self.resign_snapshot(shelf, &current, now).await
        {
            log::error!(
                "signing {}/{} {} again failed: {e}",
                shelf.format.as_str(),
                shelf.slug,
                channel.as_str()
            );
        }
        outcome
    }

    async fn publish_content(
        &self,
        shelf: &Shelf,
        channel: Channel,
        now: DateTime<Utc>,
    ) -> Result<PublishOutcome, PublishError> {
        let repo = &*self.repo;
        let content = shelf_content(shelf, channel, &self.versions, repo, repo, repo, repo).await?;
        let current = repo.current_snapshot(shelf.id, channel).await?;
        if !content.is_complete() {
            // Waiting keeps serving the current snapshot: it must not expire.
            let resigned = match &current {
                Some(current) if self.expiring(shelf, current, now) => {
                    self.resign_snapshot(shelf, current, now).await?;
                    true
                }
                _ => false,
            };
            return Ok(PublishOutcome::Waiting {
                pending: content.pending,
                resigned,
            });
        }
        let keys = self.keys_for(shelf).await?;
        let fingerprint = self.fingerprint(shelf, channel, &content, &keys);
        if let Some(current) = current
            && current.fingerprint == fingerprint
        {
            if self.expiring(shelf, &current, now) {
                self.resign_snapshot(shelf, &current, now).await?;
                return Ok(PublishOutcome::Resigned);
            }
            return Ok(PublishOutcome::Unchanged);
        }

        let files = match shelf.format {
            ShelfFormat::Apt => self.apt_files(channel, &content, now, &keys.signer).await?,
            ShelfFormat::Rpm => self.rpm_files(&content, now, &keys.signer).await?,
            ShelfFormat::Fdroid => {
                self.fdroid_files(shelf, channel, &content, now, keys.jar.as_ref())
                    .await?
            }
            ShelfFormat::Alpine => {
                self.alpine_files(channel, &content, now, keys.jar.as_ref())
                    .await?
            }
            ShelfFormat::Arch => self.arch_files(&content, now, &keys.signer).await?,
            ShelfFormat::AppImage => self.appimage_files(&content).await?,
        };
        let packages = content.packages.len();
        let duplicates = duplicates(shelf.format, &content.packages);
        repo.publish_snapshot(NewSnapshot {
            shelf_id: shelf.id,
            channel,
            fingerprint,
            packages,
            files: files.into_iter().map(|f| (f.path, f.bytes)).collect(),
            valid_until: self.apt_valid_until(shelf, now),
        })
        .await?;
        Ok(PublishOutcome::Published {
            packages,
            duplicates,
        })
    }

    fn fingerprint(
        &self,
        shelf: &Shelf,
        channel: Channel,
        content: &ShelfContent,
        keys: &Keys,
    ) -> String {
        let mut h = Sha256::new();
        h.update(format!(
            "generator {GENERATOR_VERSION}\nkey {}\njar {:?}\nurl {:?}\nshelf {} {}\nchannel {}\nparsers {:?}\n",
            keys.signer.fingerprint(),
            keys.jar.as_ref().map(shelf_signing::jar::JarSigner::fingerprint),
            self.public_url,
            shelf.format.as_str(),
            shelf.slug,
            channel.as_str(),
            self.versions.0,
        ));
        if let Some(valid) = self.apt_valid
            && shelf.format == ShelfFormat::Apt
        {
            h.update(format!("valid {}\n", valid.num_days()));
        }
        for p in &content.packages {
            h.update(format!(
                "{} {} {}\n",
                p.asset.sha256, p.asset.size, p.asset.name
            ));
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    async fn meta<T: serde::de::DeserializeOwned>(
        &self,
        content: &ShelfContent,
    ) -> Result<Vec<T>, PublishError> {
        let mut out = Vec::with_capacity(content.packages.len());
        for p in &content.packages {
            let key = self
                .versions
                .asset_key(&p.asset, p.source_id)
                .expect("selected packages have a parser");
            let json = self
                .repo
                .package_meta(&key)
                .await?
                .ok_or_else(|| PublishError::Meta(key.to_string(), "missing".into()))?;
            out.push(
                serde_json::from_str(&json)
                    .map_err(|e| PublishError::Meta(key.to_string(), e.to_string()))?,
            );
        }
        Ok(out)
    }

    async fn apt_files(
        &self,
        channel: Channel,
        content: &ShelfContent,
        now: DateTime<Utc>,
        signer: &Signer,
    ) -> Result<Vec<shelf_formats::File>, PublishError> {
        let controls: Vec<DebControl> = self.meta(content).await?;
        let packages: Vec<AptPackage> = content
            .packages
            .iter()
            .zip(controls)
            .map(|(p, control)| AptPackage {
                control,
                filename: apt::pool_path(&p.asset.sha256, &p.asset.name),
                size: p.asset.size,
                sha256: p.asset.sha256.clone(),
            })
            .collect();
        let suite = Suite {
            origin: ORIGIN.into(),
            label: ORIGIN.into(),
            suite: channel.as_str().into(),
            component: "main".into(),
            description: format!("{ORIGIN} {} packages from forge releases", channel.as_str()),
            date: now,
            valid_until: self.valid_until(now),
        };
        Ok(apt::build_suite(&suite, &packages, signer)?)
    }

    async fn fdroid_files(
        &self,
        shelf: &Shelf,
        channel: Channel,
        content: &ShelfContent,
        now: DateTime<Utc>,
        jar: Option<&shelf_signing::jar::JarSigner>,
    ) -> Result<Vec<shelf_formats::File>, PublishError> {
        let manifests: Vec<shelf_formats::apk::ApkManifest> = self.meta(content).await?;
        let forges = self.repo.list_forges().await?;
        let packages: Vec<FdroidPackage> = content
            .packages
            .iter()
            .zip(manifests)
            .map(|(p, manifest)| FdroidPackage {
                manifest,
                path: fdroid::apk_path(&p.asset.sha256, &p.asset.name),
                size: p.asset.size,
                sha256: p.asset.sha256.clone(),
                repo: p.repo.clone(),
                source_url: format!(
                    "{}/{}",
                    forges
                        .iter()
                        .find(|f| f.id == p.forge_id)
                        .map_or_else(|| "https://github.com".to_owned(), |f| f.web_url()),
                    p.repo
                ),
                published_at: p.published_at,
            })
            .collect();
        let path = fdroid_repo_path(&self.fdroid_root(shelf).await?, channel);
        let repo = FdroidRepo {
            name: match channel {
                Channel::Stable => ORIGIN.to_owned(),
                Channel::Prerelease => format!("{ORIGIN} (prereleases)"),
            },
            description: format!(
                "{ORIGIN} {} Android packages from forge releases",
                channel.as_str()
            ),
            address: format!("{}{path}", self.public_url.as_deref().unwrap_or("")),
            timestamp: now,
        };
        let mut files = fdroid::build_index(&repo, &packages);
        if let Some(jar) = jar {
            let mut jars = Vec::new();
            for (json, jar_name) in [
                ("entry.json", "entry.jar"),
                ("index-v1.json", "index-v1.jar"),
            ] {
                let content = &files
                    .iter()
                    .find(|f| f.path == json)
                    .expect("generated")
                    .bytes;
                jars.push(shelf_formats::File {
                    path: jar_name.into(),
                    bytes: jar.sign_jar(&[(json, content)])?,
                });
            }
            files.extend(jars);
        }
        Ok(files)
    }

    async fn alpine_files(
        &self,
        channel: Channel,
        content: &ShelfContent,
        now: DateTime<Utc>,
        rsa: Option<&shelf_signing::jar::JarSigner>,
    ) -> Result<Vec<shelf_formats::File>, PublishError> {
        let packages: Vec<shelf_formats::alpine::AlpinePackage> = self.meta(content).await?;
        let entries: Vec<shelf_formats::alpine::IndexEntry> = content
            .packages
            .iter()
            .zip(packages)
            .map(|(p, package)| shelf_formats::alpine::IndexEntry {
                package,
                size: p.asset.size,
                sha256: p.asset.sha256.clone(),
            })
            .collect();
        let description = format!("{ORIGIN} {} packages from forge releases", channel.as_str());
        let mtime = u64::try_from(now.timestamp()).unwrap_or(0);
        let sign = |data: &[u8]| rsa.expect("checked").sign_sha256(data);
        Ok(shelf_formats::alpine::build_index(
            &entries,
            &description,
            &rsa.map(alpine_key_name).unwrap_or_default(),
            mtime,
            rsa.is_some()
                .then_some(&sign as &shelf_formats::alpine::IndexSigner<'_>),
        ))
    }

    async fn arch_files(
        &self,
        content: &ShelfContent,
        now: DateTime<Utc>,
        signer: &Signer,
    ) -> Result<Vec<shelf_formats::File>, PublishError> {
        let packages: Vec<shelf_formats::arch::ArchPackage> = self.meta(content).await?;
        let entries: Vec<shelf_formats::arch::DbEntry> = content
            .packages
            .iter()
            .zip(packages)
            .map(|(p, package)| shelf_formats::arch::DbEntry {
                package,
                // Unique however many sources publish a file of that name.
                file_name: format!("{}_{}", p.asset.sha256, p.asset.name),
                size: p.asset.size,
                sha256: p.asset.sha256.clone(),
            })
            .collect();
        let mut files =
            shelf_formats::arch::build_db(&entries, u64::try_from(now.timestamp()).unwrap_or(0))?;
        let mut signatures = Vec::new();
        for f in files.iter().filter(|f| f.path.ends_with(".db")) {
            signatures.push(shelf_formats::File {
                path: format!("{}.sig", f.path),
                bytes: signer.sign_detached_binary(&f.bytes)?,
            });
        }
        files.extend(signatures);
        Ok(files)
    }

    async fn appimage_files(
        &self,
        content: &ShelfContent,
    ) -> Result<Vec<shelf_formats::File>, PublishError> {
        use shelf_formats::appimage;
        let headers: Vec<appimage::AppImageHeader> = self.meta(content).await?;
        let entries: Vec<appimage::Entry> = content
            .packages
            .iter()
            .zip(headers)
            .map(|(p, header)| {
                let (name, version) = appimage::name_and_version(&p.asset.name);
                let version = if version.is_empty() {
                    p.tag.trim_start_matches(['v', 'V']).to_owned()
                } else {
                    version
                };
                appimage::Entry {
                    name,
                    version,
                    arch: header.arch,
                    repo: p.repo.clone(),
                    size: p.asset.size,
                    sha256: p.asset.sha256.clone(),
                    path: format!("{}_{}", p.asset.sha256, p.asset.name),
                    published_at: p.published_at,
                }
            })
            .collect();
        Ok(appimage::build_index(&entries))
    }

    async fn rpm_files(
        &self,
        content: &ShelfContent,
        now: DateTime<Utc>,
        signer: &Signer,
    ) -> Result<Vec<shelf_formats::File>, PublishError> {
        let headers: Vec<RpmHeader> = self.meta(content).await?;
        let packages: Vec<RpmPackage> = content
            .packages
            .iter()
            .zip(headers)
            .map(|(p, header)| RpmPackage {
                header,
                location: apt::pool_path(&p.asset.sha256, &p.asset.name),
                size: p.asset.size,
                sha256: p.asset.sha256.clone(),
            })
            .collect();
        Ok(rpm_repo::build_repo(&packages, now, signer)?)
    }
}

impl<R: PublishRepository> Publisher<R> {
    /// Pins `env` to the current snapshot of its channel.
    pub async fn promote(
        &self,
        shelf: &Shelf,
        env: &Environment,
        by: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<EnvironmentVersion, PublishError> {
        let snapshot = self
            .repo
            .current_snapshot(shelf.id, env.channel)
            .await?
            .ok_or(PublishError::NotPublished(env.channel.as_str()))?;
        let files = self.read_files(&snapshot.files).await?;
        let derived = self
            .environment_files(shelf, env.channel.as_str(), &env.name, &files, now)
            .await?;
        Ok(self
            .repo
            .promote_environment(NewEnvironmentVersion {
                environment_id: env.id,
                source: VersionSource::Snapshot {
                    id: snapshot.id,
                    published_at: snapshot.published_at,
                },
                packages: snapshot.packages,
                files: derived,
                promoted_by: by,
                valid_until: self.apt_valid_until(shelf, now),
            })
            .await?)
    }

    /// Pins `env` back to the promotion before the one it serves, dated
    /// again: rolling back twice goes two promotions back.
    pub async fn rollback(
        &self,
        shelf: &Shelf,
        env: &Environment,
        by: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<EnvironmentVersion, PublishError> {
        let versions = self.repo.environment_versions(env.id, ALL_VERSIONS).await?;
        let previous = rollback_target(&versions).ok_or(PublishError::NothingToRollBack)?;
        let files = self.read_files(&previous.files).await?;
        let derived = self
            .environment_files(shelf, &env.name, &env.name, &files, now)
            .await?;
        Ok(self
            .repo
            .promote_environment(NewEnvironmentVersion {
                environment_id: env.id,
                source: VersionSource::Rollback {
                    version_id: previous.id,
                },
                packages: previous.packages,
                files: derived,
                promoted_by: by,
                valid_until: self.apt_valid_until(shelf, now),
            })
            .await?)
    }

    /// Signs the apt environments again whose `Valid-Until` is due (see
    /// [`Self::with_apt_valid_days`]), in place: the version they serve
    /// stays the same, dated and signed anew. Whether each was signed again.
    pub async fn refresh_environments(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<(Shelf, Environment, Result<bool, PublishError>)>, PublishError> {
        let mut outcomes = Vec::new();
        for shelf in self.repo.list_shelves().await? {
            if shelf.format != ShelfFormat::Apt {
                continue;
            }
            for env in self.repo.list_environments(shelf.id).await? {
                let outcome = self.refresh_environment(&shelf, &env, now).await;
                outcomes.push((shelf.clone(), env, outcome));
            }
        }
        Ok(outcomes)
    }

    async fn refresh_environment(
        &self,
        shelf: &Shelf,
        env: &Environment,
        now: DateTime<Utc>,
    ) -> Result<bool, PublishError> {
        let Some(version) = self.repo.environment_versions(env.id, 1).await?.pop() else {
            return Ok(false);
        };
        if !self.resign_due(version.valid_until, now) {
            return Ok(false);
        }
        let files = self.read_files(&version.files).await?;
        let derived = self
            .environment_files(shelf, &env.name, &env.name, &files, now)
            .await?;
        self.repo
            .resign_environment_version(version.id, derived, now, self.valid_until(now))
            .await?;
        Ok(true)
    }

    /// Whether the current apt snapshot of a channel must be signed again.
    fn expiring(
        &self,
        shelf: &Shelf,
        current: &shelf_core::snapshot::Snapshot,
        now: DateTime<Utc>,
    ) -> bool {
        shelf.format == ShelfFormat::Apt && self.resign_due(current.valid_until, now)
    }

    /// Signs the current snapshot of an apt channel again, in place: only
    /// `Release`, `Release.gpg` and `InRelease` change, so the snapshots
    /// kept for older clients are not pushed out.
    async fn resign_snapshot(
        &self,
        shelf: &Shelf,
        current: &shelf_core::snapshot::Snapshot,
        now: DateTime<Utc>,
    ) -> Result<(), PublishError> {
        let keys = self.keys_for(shelf).await?;
        let suite = current.channel.as_str();
        let dists = format!("dists/{suite}/");
        let files = self.read_files(&current.files).await?;
        let valid_until = self.valid_until(now);
        let mut signed: Vec<(String, Vec<u8>)> = files
            .iter()
            .filter(|(path, _)| !path.starts_with(&dists))
            .cloned()
            .collect();
        signed.extend(
            shelf_formats::environment::retarget_apt(
                &files,
                suite,
                suite,
                now,
                valid_until,
                &keys.signer,
            )?
            .into_iter()
            .map(|f| (f.path, f.bytes)),
        );
        self.repo
            .resign_snapshot(current.id, signed, now, valid_until)
            .await?;
        Ok(())
    }

    /// The keys signing `shelf`: its own when it has one, else the
    /// instance's. Imported keys are kept, by fingerprint.
    async fn keys_for(&self, shelf: &Shelf) -> Result<Keys, PublishError> {
        let instance = Keys {
            signer: self.signer.clone(),
            jar: self.jar.clone(),
        };
        let Some(key) = self.repo.shelf_signing_key(shelf.id).await? else {
            return Ok(instance);
        };
        if let Some(keys) = self
            .shelf_keys
            .lock()
            .expect("keys lock")
            .get(&key.fingerprint)
        {
            return Ok(keys.clone());
        }
        let passphrase = self.passphrase.as_deref();
        // F-Droid and Alpine sign with RSA keys, apt and rpm with OpenPGP.
        let keys = if matches!(shelf.format, ShelfFormat::Fdroid | ShelfFormat::Alpine) {
            Keys {
                signer: self.signer.clone(),
                jar: Some(shelf_signing::jar::JarSigner::import(
                    &key.secret_key,
                    passphrase,
                )?),
            }
        } else {
            Keys {
                signer: Signer::import(&key.secret_key, passphrase)?,
                jar: self.jar.clone(),
            }
        };
        self.shelf_keys
            .lock()
            .expect("keys lock")
            .insert(key.fingerprint, keys.clone());
        Ok(keys)
    }

    async fn fdroid_root(&self, shelf: &Shelf) -> Result<String, PublishError> {
        let source = match shelf.source_id {
            Some(id) => self.repo.find_source(id).await?,
            None => None,
        };
        Ok(fdroid_root(
            shelf,
            source.as_ref().map(|s| (s.owner.as_str(), s.repo.as_str())),
        ))
    }

    async fn read_files(
        &self,
        files: &std::collections::BTreeMap<String, String>,
    ) -> Result<Vec<(String, Vec<u8>)>, PublishError> {
        let mut out = Vec::with_capacity(files.len());
        for (path, sha) in files {
            let bytes = self
                .repo
                .blob(sha)
                .await?
                .ok_or_else(|| PublishError::MissingBlob(sha.clone()))?;
            out.push((path.clone(), bytes));
        }
        Ok(out)
    }

    /// The files of `env`, from files served under `from` (a channel, or
    /// the environment itself), dated `now` and signed again.
    async fn environment_files(
        &self,
        shelf: &Shelf,
        from: &str,
        env: &str,
        files: &[(String, Vec<u8>)],
        now: DateTime<Utc>,
    ) -> Result<Vec<(String, Vec<u8>)>, PublishError> {
        use shelf_formats::environment::{retarget_apt, retarget_fdroid, retarget_rpm};
        let keys = self.keys_for(shelf).await?;
        let derived = match shelf.format {
            ShelfFormat::Apt => {
                retarget_apt(files, from, env, now, self.valid_until(now), &keys.signer)?
            }
            ShelfFormat::Rpm => retarget_rpm(files, now, &keys.signer)?,
            ShelfFormat::Fdroid => {
                let address = format!(
                    "{}{}/{env}/repo",
                    self.public_url.as_deref().unwrap_or(""),
                    self.fdroid_root(shelf).await?
                );
                retarget_fdroid(files, &address, now, keys.jar.as_ref())?
            }
            // Alpine indexes and pacman databases carry no date or
            // address: the same files.
            ShelfFormat::Alpine | ShelfFormat::Arch | ShelfFormat::AppImage => files
                .iter()
                .map(|(path, bytes)| shelf_formats::File {
                    path: path.clone(),
                    bytes: bytes.clone(),
                })
                .collect(),
        };
        Ok(derived.into_iter().map(|f| (f.path, f.bytes)).collect())
    }
}

/// The name of an RSA key in Alpine signatures and in clients'
/// `/etc/apk/keys/<name>.rsa.pub`: from its certificate fingerprint.
pub fn alpine_key_name(rsa: &shelf_signing::jar::JarSigner) -> String {
    format!("forgeshelf-{}", &rsa.fingerprint()[..8])
}

/// Where a shelf's F-Droid repositories live: `/fdroid` for the default
/// shelf, `/gh/{owner}/{repo}/fdroid` for one managed for a source,
/// `/s/{slug}/fdroid` otherwise.
pub fn fdroid_root(shelf: &Shelf, source: Option<(&str, &str)>) -> String {
    match source {
        Some((owner, repo)) => format!("/gh/{owner}/{repo}/fdroid"),
        None if shelf.slug == "default" => "/fdroid".to_owned(),
        None => format!("/s/{}/fdroid", shelf.slug),
    }
}

/// `<root>/repo` for the stable channel, `<root>/prerelease/repo` for the
/// prereleases.
pub fn fdroid_repo_path(root: &str, channel: Channel) -> String {
    match channel {
        Channel::Stable => format!("{root}/repo"),
        Channel::Prerelease => format!("{root}/prerelease/repo"),
    }
}

#[cfg(test)]
mod tests {
    use shelf_core::model::PackageFormat;
    use shelf_core::package::PackageSummary;
    use shelf_core::release::Asset;

    use super::*;

    fn package(source: u128, repo: &str, file: &str, name: &str, version: &str) -> ShelfPackage {
        ShelfPackage {
            source_id: Uuid::from_u128(source),
            forge_id: Uuid::nil(),
            repo: repo.into(),
            tag: version.into(),
            published_at: Utc::now(),
            asset: Asset {
                id: Uuid::now_v7(),
                forge_asset_id: file.into(),
                name: file.into(),
                size: 1,
                sha256: "a".repeat(64),
                sha256_claimed: false,
                download_url: String::new(),
                content_type: None,
                format: PackageFormat::AppImage,
            },
            summary: PackageSummary {
                name: name.into(),
                version: version.into(),
                arch: "x86_64".into(),
            },
        }
    }

    #[test]
    fn duplicates_are_the_same_package_from_several_sources() {
        let packages = [
            package(1, "a/tool", "tool-1.0.rpm", "tool", "1.0"),
            package(1, "a/tool", "tool-2.0.rpm", "tool", "2.0"),
            package(2, "b/tool", "tool-1.0.rpm", "tool", "1.0"),
            package(3, "c/other", "other-1.0.rpm", "other", "1.0"),
        ];
        assert_eq!(
            duplicates(ShelfFormat::Rpm, &packages),
            [Duplicate {
                package: "tool 1.0 (x86_64)".into(),
                sources: vec!["a/tool".into(), "b/tool".into()],
            }]
        );
        // One source publishing a version twice is not a duplicate.
        assert!(duplicates(ShelfFormat::Rpm, &packages[..2]).is_empty());
    }

    #[test]
    fn a_package_of_any_architecture_collides_with_every_architecture() {
        let mut noarch = package(2, "b/tool", "tool-1.0.apk", "tool", "1.0");
        noarch.summary.arch = "noarch".into();
        let mut aarch64 = package(3, "c/tool", "tool-1.0.apk", "tool", "1.0");
        aarch64.summary.arch = "aarch64".into();
        let packages = [
            package(1, "a/tool", "tool-1.0.apk", "tool", "1.0"),
            noarch.clone(),
            aarch64,
        ];
        let found = duplicates(ShelfFormat::Alpine, &packages);
        assert_eq!(
            found,
            [
                Duplicate {
                    package: "tool 1.0 (aarch64)".into(),
                    sources: vec!["b/tool".into(), "c/tool".into()],
                },
                Duplicate {
                    package: "tool 1.0 (x86_64)".into(),
                    sources: vec!["a/tool".into(), "b/tool".into()],
                },
            ]
        );
        let mut other = noarch.clone();
        other.source_id = Uuid::from_u128(9);
        other.repo = "z/tool".into();
        assert_eq!(
            duplicates(ShelfFormat::Alpine, &[noarch.clone(), other]),
            [Duplicate {
                package: "tool 1.0 (noarch)".into(),
                sources: vec!["b/tool".into(), "z/tool".into()],
            }]
        );
        assert!(duplicates(ShelfFormat::Alpine, &[noarch]).is_empty());
    }

    #[test]
    fn appimages_collide_on_their_latest_address() {
        let packages = [
            package(1, "a/tool", "Tool-1.0-x86_64.AppImage", "", ""),
            package(2, "b/tool", "Tool-2.0-x86_64.AppImage", "", ""),
        ];
        let found = duplicates(ShelfFormat::AppImage, &packages);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].package.starts_with("latest/"), "{found:?}");
        assert!(found[0].package.ends_with("-x86_64.AppImage"), "{found:?}");
        assert_eq!(found[0].sources, ["a/tool", "b/tool"]);
    }
}
