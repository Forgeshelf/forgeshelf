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
    Environment, EnvironmentVersion, NewEnvironmentVersion, VersionSource,
};
use shelf_core::model::{Channel, ShelfFormat};
use shelf_core::package::ParserVersions;
use shelf_core::repository::{
    EnvironmentRepository, PackageMetaRepository, PersistenceError, ReleaseRepository,
    ShelfRepository, SnapshotRepository, SourceRepository,
};
use shelf_core::shelf::{Shelf, ShelfContent, shelf_content};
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
pub const GENERATOR_VERSION: u32 = 1;

pub const ORIGIN: &str = "Forgeshelf";

#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error(transparent)]
    Persistence(#[from] PersistenceError),
    #[error(transparent)]
    Signing(#[from] SigningError),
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
    },
    Unchanged,
    /// Headers still to index: the previous snapshot stays current.
    Waiting {
        pending: usize,
    },
    /// No generator for the format yet (F-Droid).
    Unsupported,
}

/// Every repository the publisher needs.
pub trait PublishRepository:
    ShelfRepository
    + SourceRepository
    + ReleaseRepository
    + PackageMetaRepository
    + SnapshotRepository
    + EnvironmentRepository
{
}

impl<T> PublishRepository for T where
    T: ShelfRepository
        + SourceRepository
        + ReleaseRepository
        + PackageMetaRepository
        + SnapshotRepository
        + EnvironmentRepository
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
}

impl<R: PublishRepository> Publisher<R> {
    pub fn new(repo: Arc<R>, signer: Signer) -> Self {
        Self {
            repo,
            signer,
            versions: shelf_formats::parser_versions(),
            public_url: None,
            jar: None,
        }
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
        let mut outcomes = Vec::new();
        for shelf in self.repo.list_shelves().await? {
            for channel in Channel::ALL.iter().copied() {
                let outcome = self.publish(&shelf, channel, now).await;
                outcomes.push((shelf.clone(), channel, outcome));
            }
        }
        Ok(outcomes)
    }

    pub async fn publish(
        &self,
        shelf: &Shelf,
        channel: Channel,
        now: DateTime<Utc>,
    ) -> Result<PublishOutcome, PublishError> {
        let repo = &*self.repo;
        let content = shelf_content(shelf, channel, &self.versions, repo, repo, repo, repo).await?;
        if !content.is_complete() {
            return Ok(PublishOutcome::Waiting {
                pending: content.pending,
            });
        }
        let fingerprint = self.fingerprint(shelf, channel, &content);
        let current = repo.current_snapshot(shelf.id, channel).await?;
        if current.is_some_and(|s| s.fingerprint == fingerprint) {
            return Ok(PublishOutcome::Unchanged);
        }

        let files = match shelf.format {
            ShelfFormat::Apt => self.apt_files(channel, &content, now).await?,
            ShelfFormat::Rpm => self.rpm_files(&content, now).await?,
            ShelfFormat::Fdroid => self.fdroid_files(shelf, channel, &content, now).await?,
        };
        let packages = content.packages.len();
        repo.publish_snapshot(NewSnapshot {
            shelf_id: shelf.id,
            channel,
            fingerprint,
            packages,
            files: files.into_iter().map(|f| (f.path, f.bytes)).collect(),
        })
        .await?;
        Ok(PublishOutcome::Published { packages })
    }

    fn fingerprint(&self, shelf: &Shelf, channel: Channel, content: &ShelfContent) -> String {
        let mut h = Sha256::new();
        h.update(format!(
            "generator {GENERATOR_VERSION}\nkey {}\njar {:?}\nurl {:?}\nshelf {} {}\nchannel {}\nparsers {:?}\n",
            self.signer.fingerprint(),
            self.jar.as_ref().map(shelf_signing::jar::JarSigner::fingerprint),
            self.public_url,
            shelf.format.as_str(),
            shelf.slug,
            channel.as_str(),
            self.versions.0,
        ));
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
            let format = p.asset.format;
            let key = self
                .versions
                .key(format, &p.asset.sha256)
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
        };
        Ok(apt::build_suite(&suite, &packages, &self.signer)?)
    }

    async fn fdroid_files(
        &self,
        shelf: &Shelf,
        channel: Channel,
        content: &ShelfContent,
        now: DateTime<Utc>,
    ) -> Result<Vec<shelf_formats::File>, PublishError> {
        let manifests: Vec<shelf_formats::apk::ApkManifest> = self.meta(content).await?;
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
                published_at: p.published_at,
            })
            .collect();
        let path = fdroid_repo_path(shelf, channel);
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
        if let Some(jar) = &self.jar {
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

    async fn rpm_files(
        &self,
        content: &ShelfContent,
        now: DateTime<Utc>,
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
        Ok(rpm_repo::build_repo(&packages, now, &self.signer)?)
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
        let derived =
            self.environment_files(shelf, env.channel.as_str(), &env.name, &files, now)?;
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
            })
            .await?)
    }

    /// Pins `env` back to its previous version, dated again.
    pub async fn rollback(
        &self,
        shelf: &Shelf,
        env: &Environment,
        by: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<EnvironmentVersion, PublishError> {
        let versions = self.repo.environment_versions(env.id, 2).await?;
        let previous = versions.get(1).ok_or(PublishError::NothingToRollBack)?;
        let files = self.read_files(&previous.files).await?;
        let derived = self.environment_files(shelf, &env.name, &env.name, &files, now)?;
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
            })
            .await?)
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
    fn environment_files(
        &self,
        shelf: &Shelf,
        from: &str,
        env: &str,
        files: &[(String, Vec<u8>)],
        now: DateTime<Utc>,
    ) -> Result<Vec<(String, Vec<u8>)>, PublishError> {
        use shelf_formats::environment::{retarget_apt, retarget_fdroid, retarget_rpm};
        let derived = match shelf.format {
            ShelfFormat::Apt => retarget_apt(files, from, env, now, &self.signer)?,
            ShelfFormat::Rpm => retarget_rpm(files, now, &self.signer)?,
            ShelfFormat::Fdroid => {
                let address = format!(
                    "{}{}",
                    self.public_url.as_deref().unwrap_or(""),
                    fdroid_environment_path(shelf, env)
                );
                retarget_fdroid(files, &address, now, self.jar.as_ref())?
            }
        };
        Ok(derived.into_iter().map(|f| (f.path, f.bytes)).collect())
    }
}

/// Where an F-Droid environment is served: `/fdroid/<env>/repo`.
pub fn fdroid_environment_path(shelf: &Shelf, env: &str) -> String {
    if shelf.slug == "default" {
        format!("/fdroid/{env}/repo")
    } else {
        format!("/s/{}/fdroid/{env}/repo", shelf.slug)
    }
}

/// Where an F-Droid shelf channel is served: `/fdroid/repo` for the
/// default shelf's stable channel, `/fdroid/prerelease/repo` for its
/// prereleases, under `/s/{slug}` for other shelves.
pub fn fdroid_repo_path(shelf: &Shelf, channel: Channel) -> String {
    let root = if shelf.slug == "default" {
        "/fdroid".to_owned()
    } else {
        format!("/s/{}/fdroid", shelf.slug)
    };
    match channel {
        Channel::Stable => format!("{root}/repo"),
        Channel::Prerelease => format!("{root}/prerelease/repo"),
    }
}
