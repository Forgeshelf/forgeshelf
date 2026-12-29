//! Builder against a forge serving in-memory archives, an in-memory store
//! and a real (in-memory SQLite) repository.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};
use shelf_core::model::{ForgeKind, PackageFormat};
use shelf_core::package::{IndexState, MetaKey};
use shelf_core::range::RangeReader;
use shelf_core::recipe::{Recipe, RecipeAsset};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    ForgeRepository, PackageMetaRepository, RecipeRepository, ReleaseRepository, SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};
use shelf_forge::{Download, Forge, ForgeError, ReleaseList, RepoRef};
use shelf_persistence::{SeaOrmRepository, connect, run_migrations};
use shelf_sync::{BUILD_RETRY, Builder, BuiltStore};
use uuid::Uuid;

const ELF: &[u8] = b"\x7fELF a program";

fn hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, path, *data).unwrap();
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&tar.into_inner().unwrap()).unwrap();
    gz.finish().unwrap()
}

/// Serves files by URL and counts downloads.
#[derive(Default)]
struct FileForge {
    files: HashMap<String, Vec<u8>>,
    downloads: Mutex<Vec<String>>,
    /// The GitHub client of a mocked attestations API, if any.
    attestations: Option<shelf_forge::GitHub>,
}

#[async_trait]
impl Forge for FileForge {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Github
    }
    async fn list_releases(
        &self,
        _: &RepoRef,
        _: Option<&str>,
        _: usize,
    ) -> Result<ReleaseList, ForgeError> {
        unimplemented!("the builder never lists releases")
    }
    async fn download(
        &self,
        _: &shelf_forge::SourceOrigin,
        url: &str,
    ) -> Result<Download, ForgeError> {
        self.downloads.lock().unwrap().push(url.to_owned());
        let bytes = self
            .files
            .get(url)
            .cloned()
            .ok_or(ForgeError::Status { status: 404 })?;
        Ok(Download {
            content_length: Some(bytes.len() as u64),
            body: Box::pin(futures_util::stream::iter(
                bytes
                    .chunks(7)
                    .map(|c| Ok(Bytes::copy_from_slice(c)))
                    .collect::<Vec<_>>(),
            )),
        })
    }
    fn range_reader(&self, _: &shelf_forge::SourceOrigin, _: &str) -> Box<dyn RangeReader> {
        unimplemented!("the builder never reads ranges")
    }
    async fn attestations(&self, repo: &RepoRef, sha256: &str) -> Result<Vec<Vec<u8>>, ForgeError> {
        match &self.attestations {
            Some(github) => github.attestations(repo, sha256).await,
            None => Ok(Vec::new()),
        }
    }
}

#[derive(Default)]
struct MemoryStore(Mutex<HashMap<String, Vec<u8>>>);

#[async_trait]
impl BuiltStore for MemoryStore {
    async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<(), String> {
        self.0.lock().unwrap().insert(key.to_owned(), bytes);
        Ok(())
    }
    async fn delete(&self, key: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

impl MemoryStore {
    fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.0.lock().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    }
}

fn recipe() -> Recipe {
    Recipe {
        package_name: "tool".into(),
        description: None,
        license: None,
        homepage: None,
        maintainer: None,
        binary_name: None,
        binary_path: None,
        assets: vec![
            RecipeAsset {
                pattern: r"linux_amd64\.tar\.gz$".into(),
                architecture: "amd64".into(),
                formats: vec![],
            },
            RecipeAsset {
                pattern: r"linux_arm64".into(),
                architecture: "arm64".into(),
                formats: vec![],
            },
        ],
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
    }
}

struct Fixture {
    repo: SeaOrmRepository,
    forge: Arc<FileForge>,
    store: Arc<MemoryStore>,
    builder: Builder,
    source: Uuid,
}

/// A raw asset served by the forge; `digest` is what the forge publishes.
fn raw(forge: &mut FileForge, name: &str, bytes: Vec<u8>, digest: Option<String>) -> AssetData {
    let url = format!("https://example.test/{name}");
    let data = AssetData {
        forge_asset_id: name.into(),
        name: name.into(),
        size: bytes.len() as u64,
        sha256: digest.unwrap_or_else(|| hex(&bytes)),
        sha256_claimed: false,
        download_url: url.clone(),
        content_type: None,
        format: PackageFormat::Raw,
    };
    forge.files.insert(url, bytes);
    data
}

fn release(tag: &str, age_days: i64, assets: Vec<AssetData>) -> ReleaseData {
    ReleaseData {
        forge_release_id: tag.into(),
        tag: tag.into(),
        name: None,
        prerelease: false,
        published_at: Utc::now() - Duration::days(age_days),
        assets,
    }
}

async fn fixture(keep: u32, releases: impl FnOnce(&mut FileForge) -> Vec<ReleaseData>) -> Fixture {
    fixture_with(vec![PackageFormat::Deb], recipe(), keep, releases).await
}

async fn fixture_with(
    formats: Vec<PackageFormat>,
    recipe: Recipe,
    keep: u32,
    releases: impl FnOnce(&mut FileForge) -> Vec<ReleaseData>,
) -> Fixture {
    fixture_on(ForgeKind::Github, formats, recipe, keep, releases).await
}

/// A source `o/tool` on a forge of `kind`: GitHub's, or a Forgejo.
async fn fixture_on(
    kind: ForgeKind,
    formats: Vec<PackageFormat>,
    recipe: Recipe,
    keep: u32,
    releases: impl FnOnce(&mut FileForge) -> Vec<ReleaseData>,
) -> Fixture {
    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    let repo = SeaOrmRepository::new(conn);
    let forge = match kind {
        ForgeKind::Github => repo.find_forge(kind).await.unwrap(),
        _ => repo
            .upsert_forge(kind, "codeberg", "https://codeberg.org")
            .await
            .unwrap(),
    };
    let source = repo
        .create_source(
            forge.id,
            SourceInput {
                owner: "o".into(),
                repo: "tool".into(),
                enabled: true,
                private: false,
                rules: SelectionRules {
                    formats,
                    architectures: vec![],
                    include_pattern: Some("nothing-matches".into()),
                    exclude_pattern: None,
                    keep_releases: Some(keep),
                    include_prereleases: false,
                },
                poll_interval_secs: 3600,
            },
        )
        .await
        .unwrap()
        .id;
    repo.set_recipe(source, recipe).await.unwrap();
    let mut forge = FileForge::default();
    let releases = releases(&mut forge);
    repo.sync_releases(source, releases).await.unwrap();
    let forge = Arc::new(forge);
    let store = Arc::new(MemoryStore::default());
    let builder = Builder::new(Arc::new(repo.clone()), forge.clone(), store.clone());
    Fixture {
        repo,
        forge,
        store,
        builder,
        source,
    }
}

#[tokio::test]
async fn kept_releases_are_built_once_stored_and_indexed() {
    let f = fixture(1, |forge| {
        vec![
            release(
                "v1.1.0",
                1,
                vec![raw(
                    forge,
                    "tool_1.1.0_linux_amd64.tar.gz",
                    tar_gz(&[("tool-1.1.0/tool", ELF), ("tool-1.1.0/README", b"hi")]),
                    None,
                )],
            ),
            // Outside the one release kept: not built.
            release(
                "v1.0.0",
                9,
                vec![raw(
                    forge,
                    "tool_1.0.0_linux_amd64.tar.gz",
                    tar_gz(&[("tool", ELF)]),
                    None,
                )],
            ),
        ]
    })
    .await;

    let summary = f.builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(summary.failed, Vec::<String>::new());
    assert_eq!(summary.built, ["tool_1.1.0-1_amd64.deb"]);

    let releases = f.repo.list_releases(f.source).await.unwrap();
    let built = releases[0].assets.iter().find(|a| a.is_built()).unwrap();
    assert_eq!(built.format, PackageFormat::Deb);
    assert_eq!(f.store.keys(), [built.built_storage_key().unwrap()]);
    let stored = f.store.0.lock().unwrap()[built.built_storage_key().unwrap()].clone();
    assert_eq!(hex(&stored), built.sha256);
    assert_eq!(stored.len() as u64, built.size);
    let states = f
        .repo
        .index_states(&[MetaKey {
            format: PackageFormat::Deb,
            parser_version: shelf_formats::DEB_PARSER_VERSION,
            sha256: built.sha256.clone(),
            scope: f.source,
        }])
        .await
        .unwrap();
    let IndexState::Indexed(summary) = &states[0] else {
        panic!("not indexed: {states:?}");
    };
    assert_eq!(
        (
            summary.name.as_str(),
            summary.version.as_str(),
            summary.arch.as_str()
        ),
        ("tool", "1.1.0-1", "amd64")
    );

    // Built packages escape the source's name patterns.
    let source = f.repo.find_source(f.source).await.unwrap().unwrap();
    let selected = shelf_core::shelf::select(
        &source,
        &releases,
        PackageFormat::Deb,
        shelf_core::model::Channel::Stable,
    );
    assert_eq!(selected.len(), 1);

    // Nothing left to do.
    let again = f.builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(again, Default::default());
    assert_eq!(f.forge.downloads.lock().unwrap().len(), 1);

    // A new recipe revision builds again, with a new package revision.
    let mut changed = recipe();
    changed.description = Some("Tool".into());
    f.repo.set_recipe(f.source, changed).await.unwrap();
    let summary = f.builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(summary.built, ["tool_1.1.0-2_amd64.deb"]);
}

#[tokio::test]
async fn failures_are_reported_then_retried_later() {
    let f = fixture(5, |forge| {
        vec![release(
            "v2",
            1,
            vec![
                raw(
                    forge,
                    "tool_linux_amd64.tar.gz",
                    tar_gz(&[("tool", ELF)]),
                    Some("0".repeat(64)),
                ),
                raw(
                    forge,
                    "tool_linux_arm64.tar.gz",
                    tar_gz(&[("tool", ELF)]),
                    None,
                ),
                raw(forge, "tool_linux_arm64.zip", vec![1, 2, 3], None),
            ],
        )]
    })
    .await;

    let now = Utc::now();
    let summary = f.builder.build_pending(now).await.unwrap();
    assert!(summary.built.is_empty());
    assert_eq!(summary.failed.len(), 2, "{:?}", summary.failed);
    assert!(
        summary
            .failed
            .iter()
            .any(|m| m.contains("does not match the digest")),
        "{:?}",
        summary.failed
    );
    assert!(
        summary
            .failed
            .iter()
            .any(|m| m.contains("several assets match") && m.contains("(arm64, deb)")),
        "{:?}",
        summary.failed
    );
    assert!(f.store.keys().is_empty());

    // The failed download is not tried again before the delay.
    f.builder
        .build_pending(now + Duration::minutes(5))
        .await
        .unwrap();
    assert_eq!(f.forge.downloads.lock().unwrap().len(), 1);
    f.builder
        .build_pending(now + BUILD_RETRY + Duration::seconds(1))
        .await
        .unwrap();
    assert_eq!(f.forge.downloads.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn packages_go_once_unpublished_and_unlisted() {
    let mut forge_files = FileForge::default();
    let v1 = release(
        "v1",
        9,
        vec![raw(
            &mut forge_files,
            "tool_v1_linux_amd64.tar.gz",
            tar_gz(&[("tool", ELF)]),
            None,
        )],
    );
    let v2 = release(
        "v2",
        1,
        vec![raw(
            &mut forge_files,
            "tool_v2_linux_amd64.tar.gz",
            tar_gz(&[("tool", b"#!/bin/sh\necho v2\n")]),
            None,
        )],
    );
    let files = forge_files.files.clone();
    let (first, second) = (v1.clone(), v2.clone());
    let f = fixture(1, move |forge| {
        forge.files = files;
        vec![first]
    })
    .await;
    f.builder.build_pending(Utc::now()).await.unwrap();
    let v1_pkg = f.repo.list_built_assets().await.unwrap()[0].asset.clone();

    // v2 comes out and pushes v1 out of the window (and of the forge list).
    f.repo.sync_releases(f.source, vec![second]).await.unwrap();
    f.builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(f.repo.list_built_assets().await.unwrap().len(), 2);

    // A kept snapshot still lists v1's package: it stays.
    let listed: HashSet<String> = [v1_pkg.sha256.clone()].into();
    let pruned = f.builder.prune(&listed).await.unwrap();
    assert!(pruned.deleted.is_empty());
    assert_eq!(f.store.keys().len(), 2);

    // Once no snapshot lists it, it goes, with its release.
    let pruned = f.builder.prune(&HashSet::new()).await.unwrap();
    assert_eq!(pruned.deleted, std::slice::from_ref(&v1_pkg.name));
    let left = f.repo.list_built_assets().await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(f.store.keys(), [left[0].asset.built_storage_key().unwrap()]);

    // Without a recipe, the last one goes too.
    f.repo.delete_recipe(f.source).await.unwrap();
    let pruned = f.builder.prune(&HashSet::new()).await.unwrap();
    assert_eq!(pruned.deleted.len(), 1);
    assert!(f.store.keys().is_empty());
    let _ = v2;
}

#[tokio::test]
async fn rounds_build_a_few_packages_and_report_colliding_versions_once() {
    let f = fixture(10, |forge| {
        let mut releases: Vec<ReleaseData> = (0..6)
            .map(|i| {
                release(
                    &format!("v1.{i}"),
                    i64::from(10 - i),
                    vec![raw(
                        forge,
                        &format!("tool_1.{i}_linux_amd64.tar.gz"),
                        tar_gz(&[("tool", ELF)]),
                        None,
                    )],
                )
            })
            .collect();
        // "1.0" and "v1.0" give the same version: the older is skipped.
        releases.push(release(
            "1.0",
            20,
            vec![raw(
                forge,
                "tool_old_linux_amd64.tar.gz",
                tar_gz(&[("tool", ELF)]),
                None,
            )],
        ));
        releases.reverse();
        releases
    })
    .await;

    let now = Utc::now();
    let first = f.builder.build_pending(now).await.unwrap();
    assert_eq!(first.built.len(), shelf_sync::MAX_BUILDS_PER_ROUND);
    assert_eq!(first.deferred, 2);
    assert_eq!(first.failed.len(), 1, "{:?}", first.failed);
    assert!(
        first.failed[0].contains("version 1.0 again"),
        "{:?}",
        first.failed
    );

    let second = f.builder.build_pending(now).await.unwrap();
    assert_eq!(second.built.len(), 2);
    assert_eq!(second.deferred, 0);
    assert!(
        second.failed.is_empty(),
        "reported once: {:?}",
        second.failed
    );
}

#[tokio::test]
async fn a_published_version_keeps_its_bytes_when_a_newer_tag_repeats_it() {
    let mut forge_files = FileForge::default();
    let old = release(
        "v1.0",
        9,
        vec![raw(
            &mut forge_files,
            "tool_old_linux_amd64.tar.gz",
            tar_gz(&[("tool", b"#!/bin/sh\necho old\n")]),
            None,
        )],
    );
    let new = release(
        "1.0",
        1,
        vec![raw(
            &mut forge_files,
            "tool_new_linux_amd64.tar.gz",
            tar_gz(&[("tool", b"#!/bin/sh\necho new\n")]),
            None,
        )],
    );
    let files = forge_files.files.clone();
    let first = old.clone();
    let f = fixture(10, move |forge| {
        forge.files = files;
        vec![first]
    })
    .await;
    let now = Utc::now();
    assert_eq!(f.builder.build_pending(now).await.unwrap().built.len(), 1);
    let published = f.repo.list_built_assets().await.unwrap()[0].asset.clone();

    f.repo
        .sync_releases(f.source, vec![new.clone(), old])
        .await
        .unwrap();
    let round = f.builder.build_pending(now).await.unwrap();
    assert!(round.built.is_empty(), "{:?}", round.built);
    assert!(
        round
            .failed
            .iter()
            .any(|n| n.contains("1.0 (amd64, deb): version 1.0 already published by v1.0")),
        "{:?}",
        round.failed
    );
    let releases = f.repo.list_releases(f.source).await.unwrap();
    let built: Vec<_> = releases[1].assets.iter().filter(|a| a.is_built()).collect();
    assert_eq!(built.len(), 1);
    assert_eq!(built[0].sha256, published.sha256);

    let states = f.builder.build_states(f.source, now).await.unwrap();
    assert!(
        states.iter().any(|s| s.tag == "1.0"
            && s.status
                == shelf_sync::BuildStatus::Skipped {
                    reason: shelf_sync::SkipReason::VersionPublished {
                        version: "1.0".into(),
                        by: "v1.0".into(),
                    }
                }),
        "{states:?}"
    );

    // v1.0 deleted upstream: its package still holds the version.
    f.repo.sync_releases(f.source, vec![new]).await.unwrap();
    let round = f.builder.build_pending(now).await.unwrap();
    assert!(round.built.is_empty(), "{:?}", round.built);
}

/// Two tags of one version: the older one built first (`old`), then the
/// newer one synchronized with it.
struct Retag {
    f: Fixture,
    old: ReleaseData,
}

async fn retag(
    formats: Vec<PackageFormat>,
    keep: u32,
    (old_tag, old_files): (&str, &[&str]),
    (new_tag, new_files): (&str, &[&str]),
) -> Retag {
    let mut forge_files = FileForge::default();
    let mut make = |tag: &str, age: i64, files: &[&str]| {
        let assets = files
            .iter()
            .map(|name| {
                raw(
                    &mut forge_files,
                    &format!("{tag}_{name}"),
                    tar_gz(&[("tool", format!("#!/bin/sh\necho {tag}\n").as_bytes())]),
                    None,
                )
            })
            .collect();
        release(tag, age, assets)
    };
    let old = make(old_tag, 9, old_files);
    let new = make(new_tag, 1, new_files);
    let files = forge_files.files.clone();
    let first = old.clone();
    let f = fixture_with(formats, recipe(), keep, move |forge| {
        forge.files = files;
        vec![first]
    })
    .await;
    let built = f.builder.build_pending(Utc::now()).await.unwrap();
    assert!(built.failed.is_empty(), "{:?}", built.failed);
    f.repo
        .sync_releases(f.source, vec![new.clone(), old.clone()])
        .await
        .unwrap();
    Retag { f, old }
}

const AMD64: &str = "linux_amd64.tar.gz";
const ARM64: &str = "linux_arm64.tar.gz";

fn state<'a>(
    states: &'a [shelf_sync::BuildState],
    tag: &str,
    arch: &str,
    format: Option<PackageFormat>,
) -> &'a shelf_sync::BuildStatus {
    &states
        .iter()
        .find(|s| s.tag == tag && s.architecture == arch && s.format == format)
        .unwrap_or_else(|| panic!("{tag} {arch} {format:?}: {states:?}"))
        .status
}

#[tokio::test]
async fn a_newer_tag_builds_the_architectures_the_first_one_lacked() {
    let Retag { f, .. } = retag(
        vec![PackageFormat::Deb],
        10,
        ("v1.0", &[AMD64]),
        ("1.0", &[AMD64, ARM64]),
    )
    .await;
    let now = Utc::now();
    assert_eq!(
        f.builder.build_pending(now).await.unwrap().built,
        ["tool_1.0-1_arm64.deb"]
    );
    let states = f.builder.build_states(f.source, now).await.unwrap();
    assert_eq!(
        state(&states, "1.0", "amd64", None),
        &shelf_sync::BuildStatus::Skipped {
            reason: shelf_sync::SkipReason::VersionPublished {
                version: "1.0".into(),
                by: "v1.0".into(),
            }
        }
    );
    assert!(matches!(
        state(&states, "1.0", "arm64", Some(PackageFormat::Deb)),
        shelf_sync::BuildStatus::Built { .. }
    ));
}

#[tokio::test]
async fn an_alpine_only_collision_keeps_the_first_alpine_package() {
    let Retag { f, .. } = retag(
        vec![PackageFormat::Deb, PackageFormat::Alpine],
        10,
        ("1.0-rc1", &[AMD64]),
        ("1.0-RC1", &[AMD64]),
    )
    .await;
    let now = Utc::now();
    assert_eq!(
        f.builder.build_pending(now).await.unwrap().built,
        ["tool_1.0~RC1-1_amd64.deb"]
    );
    let states = f.builder.build_states(f.source, now).await.unwrap();
    assert!(matches!(
        state(&states, "1.0-RC1", "amd64", Some(PackageFormat::Deb)),
        shelf_sync::BuildStatus::Built { .. }
    ));
    assert_eq!(
        state(&states, "1.0-RC1", "amd64", Some(PackageFormat::Alpine)),
        &shelf_sync::BuildStatus::Skipped {
            reason: shelf_sync::SkipReason::VersionPublished {
                version: "1.0_rc1".into(),
                by: "1.0-rc1".into(),
            }
        }
    );
}

#[tokio::test]
async fn a_new_recipe_revision_frees_the_version() {
    let Retag { f, .. } = retag(
        vec![PackageFormat::Deb],
        10,
        ("v1.0", &[AMD64]),
        ("1.0", &[AMD64]),
    )
    .await;
    let now = Utc::now();
    assert!(f.builder.build_pending(now).await.unwrap().built.is_empty());
    let mut changed = recipe();
    changed.description = Some("new".into());
    f.repo.set_recipe(f.source, changed).await.unwrap();
    assert_eq!(
        f.builder.build_pending(now).await.unwrap().built,
        ["tool_1.0-2_amd64.deb"]
    );
    let new = f.repo.list_releases(f.source).await.unwrap()[0].clone();
    assert_eq!(new.tag, "1.0");
    assert!(
        new.assets
            .iter()
            .any(|a| a.built_from().is_some_and(|b| b.revision == 2))
    );
}

#[tokio::test]
async fn the_next_release_builds_a_version_once_its_package_is_gone() {
    let Retag { f, .. } = retag(
        vec![PackageFormat::Deb],
        10,
        ("v1.0", &[AMD64]),
        ("1.0", &[AMD64]),
    )
    .await;
    let now = Utc::now();
    assert!(f.builder.build_pending(now).await.unwrap().built.is_empty());
    let first = f.repo.list_built_assets().await.unwrap().remove(0);
    f.repo.delete_built_asset(first.asset.id).await.unwrap();
    assert_eq!(
        f.builder.build_pending(now).await.unwrap().built,
        ["tool_1.0-1_amd64.deb"]
    );
}

#[tokio::test]
async fn a_version_past_the_kept_releases_stays_published() {
    let Retag { f, old, .. } = retag(
        vec![PackageFormat::Deb],
        1,
        ("v1.0", &[AMD64]),
        ("1.0", &[AMD64]),
    )
    .await;
    let now = Utc::now();
    assert!(f.builder.build_pending(now).await.unwrap().built.is_empty());
    let releases = f.repo.list_releases(f.source).await.unwrap();
    let first = f.repo.list_built_assets().await.unwrap().remove(0);
    assert_eq!(releases[0].tag, "1.0");
    assert!(releases[0].assets.iter().any(|a| a.id == first.asset.id));
    assert!(!releases[1].assets.iter().any(|a| a.is_built()), "moved");
    let states = f.builder.build_states(f.source, now).await.unwrap();
    assert_eq!(
        state(&states, "1.0", "amd64", None),
        &shelf_sync::BuildStatus::Skipped {
            reason: shelf_sync::SkipReason::VersionKept {
                version: "1.0".into(),
                from: old.tag.clone(),
            }
        }
    );
    // Published, so kept.
    assert!(
        f.builder
            .prune(&HashSet::new())
            .await
            .unwrap()
            .deleted
            .is_empty()
    );
}

/// A package recorded as built from `input` at `revision`.
fn built_from(input: &AssetData, revision: u32, byte: char) -> AssetData {
    let sha256 = byte.to_string().repeat(64);
    AssetData {
        forge_asset_id: shelf_core::recipe::built_asset_id(
            revision,
            PackageFormat::Deb,
            "amd64",
            &input.sha256,
        ),
        name: format!("tool_1.0-{revision}_amd64.deb"),
        size: 1,
        download_url: format!(
            "{}built/{}/{sha256}",
            shelf_core::recipe::BUILT_PREFIX,
            &sha256[..2]
        ),
        sha256,
        sha256_claimed: false,
        content_type: None,
        format: PackageFormat::Deb,
    }
}

/// `1.0` (kept, built at `own`) and `v1.0` (built at 3, then gone from the
/// forge), the recipe at `revision`.
async fn moved_over(own: u32, revision: u32) -> Fixture {
    let mut forge_files = FileForge::default();
    let mut make = |tag: &str, age: i64| {
        let input = raw(
            &mut forge_files,
            &format!("{tag}_{AMD64}"),
            tar_gz(&[("tool", ELF)]),
            None,
        );
        release(tag, age, vec![input])
    };
    let kept = make("1.0", 1);
    let gone = make("v1.0", 9);
    let files = forge_files.files.clone();
    let both = vec![kept.clone(), gone.clone()];
    let f = fixture(10, move |forge| {
        forge.files = files;
        both
    })
    .await;
    for n in 2..=revision {
        let mut changed = recipe();
        changed.description = Some(format!("revision {n}"));
        f.repo.set_recipe(f.source, changed).await.unwrap();
    }
    let releases = f.repo.list_releases(f.source).await.unwrap();
    let id = |tag: &str| releases.iter().find(|r| r.tag == tag).unwrap().id;
    f.repo
        .record_built_asset(id("1.0"), built_from(&kept.assets[0], own, 't'))
        .await
        .unwrap();
    f.repo
        .record_built_asset(id("v1.0"), built_from(&gone.assets[0], 3, 'r'))
        .await
        .unwrap();
    f.repo.sync_releases(f.source, vec![kept]).await.unwrap();
    f
}

fn built_shas(release: &shelf_core::release::Release) -> Vec<String> {
    release
        .assets
        .iter()
        .filter(|a| a.is_built())
        .map(|a| a.sha256.clone())
        .collect()
}

#[tokio::test]
async fn a_newer_revision_of_a_gone_release_replaces_the_kept_one_s_older() {
    let f = moved_over(2, 3).await;
    let releases = f.repo.list_releases(f.source).await.unwrap();
    assert_eq!(built_shas(&releases[0]), ["r".repeat(64)]);
    let states = f.builder.build_states(f.source, Utc::now()).await.unwrap();
    assert_eq!(
        state(&states, "1.0", "amd64", None),
        &shelf_sync::BuildStatus::Skipped {
            reason: shelf_sync::SkipReason::VersionKept {
                version: "1.0".into(),
                from: "v1.0".into(),
            }
        }
    );
}

#[tokio::test]
async fn an_older_revision_of_a_gone_release_never_replaces_a_newer_one() {
    let f = moved_over(4, 4).await;
    let releases = f.repo.list_releases(f.source).await.unwrap();
    assert_eq!(built_shas(&releases[0]), ["t".repeat(64)]);
}

#[tokio::test]
async fn the_same_script_for_two_architectures_gives_two_packages() {
    let script: &[u8] = b"#!/bin/sh\necho tool\n";
    let f = fixture(1, |forge| {
        vec![release(
            "v1.0",
            1,
            vec![
                raw(
                    forge,
                    "tool_linux_amd64.tar.gz",
                    tar_gz(&[("tool", script)]),
                    None,
                ),
                raw(
                    forge,
                    "tool_linux_arm64.tar.gz",
                    tar_gz(&[("tool", script)]),
                    None,
                ),
            ],
        )]
    })
    .await;
    let mut built = f.builder.build_pending(Utc::now()).await.unwrap().built;
    built.sort();
    assert_eq!(built, ["tool_1.0-1_amd64.deb", "tool_1.0-1_arm64.deb"]);
    let releases = f.repo.list_releases(f.source).await.unwrap();
    assert_eq!(
        releases[0].assets.iter().filter(|a| a.is_built()).count(),
        2
    );
}

#[tokio::test]
async fn rpm_and_debian_packages_come_from_one_download() {
    let mut recipe = recipe();
    recipe.user = Some(shelf_core::recipe::SystemUser {
        name: "tool".into(),
        home: Some("/var/lib/tool".into()),
    });
    recipe.service = Some(shelf_core::recipe::Service {
        arguments: vec!["serve".into()],
        environment_file: None,
        working_directory: None,
        restart: Default::default(),
        enable: true,
        restart_on_upgrade: true,
    });
    recipe.files = vec![shelf_core::recipe::RecipeFile {
        source: "*/config.toml".into(),
        destination: "/etc/tool/config.toml".into(),
        mode: None,
        config: true,
    }];
    let f = fixture_with(
        vec![PackageFormat::Deb, PackageFormat::Rpm],
        recipe,
        1,
        |forge| {
            vec![release(
                "v2.0.0",
                1,
                vec![raw(
                    forge,
                    "tool_2.0.0_linux_arm64.tar.gz",
                    tar_gz(&[
                        ("tool-2.0.0/tool", ELF),
                        ("tool-2.0.0/config.toml", b"port = 1"),
                    ]),
                    None,
                )],
            )]
        },
    )
    .await;

    let summary = f.builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(summary.failed, Vec::<String>::new());
    assert_eq!(
        summary.built,
        ["tool_2.0.0-1_arm64.deb", "tool-2.0.0-1.aarch64.rpm"]
    );
    assert_eq!(f.forge.downloads.lock().unwrap().len(), 1);
    let releases = f.repo.list_releases(f.source).await.unwrap();
    let rpm = releases[0]
        .assets
        .iter()
        .find(|a| a.format == PackageFormat::Rpm)
        .unwrap();
    assert!(rpm.is_built());
    let states = f
        .repo
        .index_states(&[MetaKey {
            format: PackageFormat::Rpm,
            parser_version: shelf_formats::RPM_PARSER_VERSION,
            sha256: rpm.sha256.clone(),
            scope: f.source,
        }])
        .await
        .unwrap();
    assert!(
        matches!(&states[0], IndexState::Indexed(s) if s.arch == "aarch64"),
        "{states:?}"
    );

    // Both are there: nothing more to build.
    assert_eq!(
        f.builder.build_pending(Utc::now()).await.unwrap(),
        Default::default()
    );
}

#[tokio::test]
async fn an_architecture_rpm_lacks_still_gets_its_debian_package() {
    let mut recipe = recipe();
    recipe.assets = vec![RecipeAsset {
        pattern: "linux_armel".into(),
        architecture: "armel".into(),
        formats: vec![],
    }];
    let f = fixture_with(
        vec![PackageFormat::Deb, PackageFormat::Rpm],
        recipe,
        1,
        |forge| {
            vec![release(
                "v1.0",
                1,
                vec![raw(
                    forge,
                    "tool_linux_armel.tar.gz",
                    tar_gz(&[("tool", ELF)]),
                    None,
                )],
            )]
        },
    )
    .await;
    let now = Utc::now();
    let summary = f.builder.build_pending(now).await.unwrap();
    assert_eq!(summary.built, ["tool_1.0-1_armel.deb"]);
    assert!(summary.failed.is_empty(), "{:?}", summary.failed);
    assert_eq!(summary.notes.len(), 1, "{:?}", summary.notes);
    assert!(summary.notes[0].contains("RPM has no such architecture"));
    let again = f.builder.build_pending(now).await.unwrap();
    assert_eq!(again, Default::default(), "reported once, nothing retried");
}

#[tokio::test]
async fn a_format_the_source_drops_is_pruned() {
    let f = fixture_with(
        vec![PackageFormat::Deb, PackageFormat::Rpm],
        recipe(),
        1,
        |forge| {
            vec![release(
                "v1.0",
                1,
                vec![raw(
                    forge,
                    "tool_linux_amd64.tar.gz",
                    tar_gz(&[("tool", ELF)]),
                    None,
                )],
            )]
        },
    )
    .await;
    f.builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(f.repo.list_built_assets().await.unwrap().len(), 2);

    let source = f.repo.find_source(f.source).await.unwrap().unwrap();
    let mut rules = source.rules.clone();
    rules.formats = vec![PackageFormat::Deb];
    f.repo
        .update_source(
            f.source,
            SourceInput {
                owner: source.owner,
                repo: source.repo,
                enabled: true,
                private: false,
                rules,
                poll_interval_secs: source.poll_interval_secs,
            },
        )
        .await
        .unwrap();
    let pruned = f.builder.prune(&HashSet::new()).await.unwrap();
    assert_eq!(pruned.deleted, ["tool-1.0-1.x86_64.rpm"]);
    let left = f.repo.list_built_assets().await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].asset.format, PackageFormat::Deb);
}

#[tokio::test]
async fn deleting_a_source_deletes_its_built_files() {
    let f = fixture(1, |forge| {
        vec![release(
            "v1.0",
            1,
            vec![raw(
                forge,
                "tool_linux_amd64.tar.gz",
                tar_gz(&[("tool", ELF)]),
                None,
            )],
        )]
    })
    .await;
    f.builder.build_pending(Utc::now()).await.unwrap();
    let key = f.repo.list_built_assets().await.unwrap()[0]
        .asset
        .built_storage_key()
        .unwrap()
        .to_owned();
    assert!(f.store.0.lock().unwrap().contains_key(&key));

    let failed = f.builder.delete_source(f.source).await.unwrap();
    assert!(failed.is_empty());
    assert!(f.repo.find_source(f.source).await.unwrap().is_none());
    assert!(!f.store.0.lock().unwrap().contains_key(&key));
    assert!(matches!(
        f.builder.delete_source(f.source).await,
        Err(shelf_core::repository::PersistenceError::NotFound)
    ));
}

#[tokio::test]
async fn a_recipe_no_longer_valid_is_not_built_and_keeps_its_packages() {
    let f = fixture(5, |forge| {
        vec![release(
            "v1",
            1,
            vec![raw(
                forge,
                "tool_linux_amd64.tar.gz",
                tar_gz(&[("tool", ELF)]),
                None,
            )],
        )]
    })
    .await;
    let now = Utc::now();
    f.builder.build_pending(now).await.unwrap();
    assert_eq!(f.repo.list_built_assets().await.unwrap().len(), 1);

    // Stored before its name was reserved: a new revision, never built.
    let mut reserved = recipe();
    reserved.package_name = "forgeshelf.packages".into();
    f.repo.set_recipe(f.source, reserved).await.unwrap();
    let summary = f.builder.build_pending(now).await.unwrap();
    assert!(summary.built.is_empty());
    assert_eq!(summary.failed.len(), 1, "{:?}", summary.failed);
    assert!(
        summary.failed[0].contains("reserved"),
        "{:?}",
        summary.failed
    );
    assert!(
        f.builder
            .build_pending(now)
            .await
            .unwrap()
            .failed
            .is_empty()
    );
    // The screen says why, rather than leave it pending.
    let states = f.builder.build_states(f.source, now).await.unwrap();
    assert_eq!(states.len(), 1);
    assert!(
        matches!(
            &states[0].status,
            shelf_sync::BuildStatus::Skipped {
                reason: shelf_sync::SkipReason::InvalidRecipe { error }
            } if error.contains("reserved")
        ),
        "{states:?}"
    );

    // What it built before is withdrawn, not deleted.
    let built = |releases: &[shelf_core::release::Release]| {
        releases
            .iter()
            .flat_map(|r| &r.assets)
            .filter(|a| a.is_built())
            .count()
    };
    assert_eq!(built(&f.repo.list_releases(f.source).await.unwrap()), 0);
    assert!(
        f.builder
            .prune(&HashSet::new())
            .await
            .unwrap()
            .deleted
            .is_empty()
    );
    assert_eq!(f.repo.list_built_assets().await.unwrap().len(), 1);
}

/// The built packages a source publishes now.
async fn published(f: &Fixture) -> Vec<String> {
    f.repo
        .list_releases(f.source)
        .await
        .unwrap()
        .iter()
        .flat_map(|r| &r.assets)
        .filter(|a| a.is_built())
        .map(|a| a.forge_asset_id.clone())
        .collect()
}

async fn published_revisions(f: &Fixture) -> Vec<u32> {
    published(f)
        .await
        .iter()
        .map(|id| shelf_core::recipe::parse_built_id(id).unwrap().revision)
        .collect()
}

#[tokio::test]
async fn a_recipe_set_again_after_its_invalid_one_was_removed_publishes_rebuilds_only() {
    let f = fixture(5, |forge| {
        vec![release(
            "v1",
            1,
            vec![raw(
                forge,
                "tool_linux_amd64.tar.gz",
                tar_gz(&[("tool", ELF)]),
                None,
            )],
        )]
    })
    .await;
    let now = Utc::now();
    f.builder.build_pending(now).await.unwrap();
    let mut reserved = recipe();
    reserved.package_name = "forgeshelf.packages".into();
    f.repo.set_recipe(f.source, reserved).await.unwrap();
    f.repo.delete_recipe(f.source).await.unwrap();
    let again = f.repo.set_recipe(f.source, recipe()).await.unwrap();
    assert_eq!(published(&f).await, Vec::<String>::new());
    f.builder.build_pending(now).await.unwrap();
    assert_eq!(published_revisions(&f).await, [again.revision]);
}

#[tokio::test]
async fn what_a_recipe_built_while_invalid_is_never_published_again() {
    let f = fixture(5, |forge| {
        vec![release(
            "v1",
            1,
            vec![raw(
                forge,
                "tool_linux_amd64.tar.gz",
                tar_gz(&[("tool", ELF)]),
                None,
            )],
        )]
    })
    .await;
    let now = Utc::now();
    f.builder.build_pending(now).await.unwrap();
    let old = f.repo.list_built_assets().await.unwrap().remove(0);

    // Stored before its name was reserved, and built under it then.
    let mut reserved = recipe();
    reserved.package_name = "forgeshelf.packages".into();
    let invalid = f.repo.set_recipe(f.source, reserved).await.unwrap();
    let id = shelf_core::recipe::parse_built_id(&old.asset.forge_asset_id).unwrap();
    shelf_core::repository::RecipeRepository::record_built_asset(
        &f.repo,
        old.release_id,
        shelf_core::release::AssetData {
            forge_asset_id: shelf_core::recipe::built_asset_id(
                invalid.revision,
                PackageFormat::Deb,
                id.architecture,
                id.input,
            ),
            name: "forgeshelf.packages_1.0-2_amd64.deb".into(),
            size: old.asset.size,
            sha256: "f".repeat(64),
            sha256_claimed: false,
            download_url: format!(
                "{}built/ff/{}",
                shelf_core::recipe::BUILT_PREFIX,
                "f".repeat(64)
            ),
            content_type: None,
            format: PackageFormat::Deb,
        },
    )
    .await
    .unwrap();
    assert_eq!(published(&f).await, Vec::<String>::new());

    // Renamed, but its build fails: nothing built before comes back.
    let mut renamed = recipe();
    renamed.package_name = "tool2".into();
    renamed.binary_path = Some("nothing-here".into());
    f.repo.set_recipe(f.source, renamed).await.unwrap();
    assert_eq!(published(&f).await, Vec::<String>::new());
    let summary = f.builder.build_pending(now).await.unwrap();
    assert!(summary.built.is_empty(), "{:?}", summary.built);
    assert_eq!(summary.failed.len(), 1, "{:?}", summary.failed);
    assert_eq!(published(&f).await, Vec::<String>::new());

    // A rebuild that works is published.
    let fixed = f.repo.set_recipe(f.source, recipe()).await.unwrap();
    let summary = f.builder.build_pending(now).await.unwrap();
    assert_eq!(summary.built.len(), 1, "{:?}", summary.failed);
    let now_published = published(&f).await;
    assert_eq!(now_published.len(), 1);
    assert_eq!(
        shelf_core::recipe::parse_built_id(&now_published[0])
            .unwrap()
            .revision,
        fixed.revision
    );

    // Below the floor: pruned, unless a kept snapshot lists them.
    let listed: HashSet<String> = [old.asset.sha256.clone()].into();
    let pruned = f.builder.prune(&listed).await.unwrap();
    assert_eq!(pruned.deleted, ["forgeshelf.packages_1.0-2_amd64.deb"]);
    let left: Vec<String> = f
        .repo
        .list_built_assets()
        .await
        .unwrap()
        .into_iter()
        .map(|b| b.asset.forge_asset_id)
        .collect();
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.contains(&old.asset.forge_asset_id));
    assert!(
        f.store
            .keys()
            .contains(&old.asset.built_storage_key().unwrap().to_owned())
    );

    // A valid change keeps the floor: the fixed revision stays published
    // until the next one is built.
    let mut described = recipe();
    described.description = Some("Changed".into());
    let next = f.repo.set_recipe(f.source, described).await.unwrap();
    assert_eq!(published_revisions(&f).await, [fixed.revision]);
    f.builder.build_pending(now).await.unwrap();
    assert_eq!(published_revisions(&f).await, [next.revision]);
}

#[tokio::test]
async fn every_recipe_s_newest_release_is_built_first() {
    let mut other = Vec::new();
    let f = fixture(5, |forge| {
        let mut releases = |prefix: &str| -> Vec<ReleaseData> {
            (1..=5)
                .map(|n| {
                    let script = format!("#!/bin/sh\necho {prefix}{n}\n");
                    release(
                        &format!("v{n}.0"),
                        i64::from(n),
                        vec![raw(
                            forge,
                            &format!("tool_{prefix}{n}_linux_amd64.tar.gz"),
                            tar_gz(&[("tool", script.as_bytes())]),
                            None,
                        )],
                    )
                })
                .collect()
        };
        other = releases("b");
        releases("a")
    })
    .await;
    let github = f.repo.find_forge(ForgeKind::Github).await.unwrap();
    let second = f
        .repo
        .create_source(
            github.id,
            SourceInput {
                owner: "o".into(),
                repo: "other".into(),
                enabled: true,
                private: false,
                rules: SelectionRules {
                    formats: vec![PackageFormat::Deb],
                    architectures: vec![],
                    include_pattern: Some("nothing-matches".into()),
                    exclude_pattern: None,
                    keep_releases: Some(5),
                    include_prereleases: false,
                },
                poll_interval_secs: 3600,
            },
        )
        .await
        .unwrap()
        .id;
    f.repo.set_recipe(second, recipe()).await.unwrap();
    f.repo.sync_releases(second, other).await.unwrap();

    // Ten inputs, four a round: both newest releases come first.
    let summary = f.builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(
        summary.built.len(),
        shelf_sync::MAX_BUILDS_PER_ROUND,
        "{:?}",
        summary.failed
    );
    assert_eq!(summary.deferred, 6);
    for source in [f.source, second] {
        let releases = f.repo.list_releases(source).await.unwrap();
        assert_eq!(releases[0].tag, "v1.0");
        assert!(releases[0].assets.iter().any(|a| a.is_built()), "{source}");
    }

    // The next rounds build the rest.
    let mut built = summary.built;
    for _ in 0..5 {
        let summary = f.builder.build_pending(Utc::now()).await.unwrap();
        assert!(summary.failed.is_empty(), "{:?}", summary.failed);
        built.extend(summary.built);
        if summary.deferred == 0 {
            break;
        }
    }
    assert_eq!(built.len(), 10);
    let ids: HashSet<String> = f
        .repo
        .list_built_assets()
        .await
        .unwrap()
        .into_iter()
        .map(|b| b.asset.forge_asset_id)
        .collect();
    assert_eq!(ids.len(), 10);
}

#[tokio::test]
async fn build_states_show_failures_until_a_retry() {
    let f = fixture(5, |forge| {
        vec![release(
            "v2",
            1,
            vec![
                raw(
                    forge,
                    "tool_linux_amd64.tar.gz",
                    tar_gz(&[("tool", ELF)]),
                    Some("0".repeat(64)),
                ),
                raw(
                    forge,
                    "tool_linux_arm64.tar.gz",
                    tar_gz(&[("tool", ELF)]),
                    None,
                ),
                raw(forge, "tool_linux_arm64.zip", vec![1, 2, 3], None),
            ],
        )]
    })
    .await;
    let now = Utc::now();
    let pending = f.builder.build_states(f.source, now).await.unwrap();
    assert_eq!(pending.len(), 2, "{pending:?}");
    assert_eq!(pending[0].status, shelf_sync::BuildStatus::Pending);
    assert!(matches!(
        &pending[1].status,
        shelf_sync::BuildStatus::Skipped { reason: shelf_sync::SkipReason::SeveralAssets { assets } }
            if assets.len() == 2
    ));

    f.builder.build_pending(now).await.unwrap();
    let states = f.builder.build_states(f.source, now).await.unwrap();
    let shelf_sync::BuildStatus::Failed { error, .. } = &states[0].status else {
        panic!("{states:?}");
    };
    assert!(error.contains("does not match the digest"), "{error}");
    assert_eq!(states[0].input.as_deref(), Some("tool_linux_amd64.tar.gz"));

    // A manual retry forgets the failure (one failed build; the report
    // about several assets goes too): pending again, tried at once.
    assert_eq!(f.builder.retry(f.source, now), 1);
    let states = f.builder.build_states(f.source, now).await.unwrap();
    assert_eq!(states[0].status, shelf_sync::BuildStatus::Pending);
    f.builder.build_pending(now).await.unwrap();
    assert_eq!(f.forge.downloads.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_disabled_source_shows_why_nothing_is_built() {
    let f = fixture(5, |forge| {
        vec![release(
            "v1",
            1,
            vec![raw(
                forge,
                "tool_linux_amd64.tar.gz",
                tar_gz(&[("tool", ELF)]),
                None,
            )],
        )]
    })
    .await;
    let source = f.repo.find_source(f.source).await.unwrap().unwrap();
    f.repo
        .update_source(
            f.source,
            SourceInput {
                owner: source.owner,
                repo: source.repo,
                enabled: false,
                private: false,
                rules: source.rules,
                poll_interval_secs: source.poll_interval_secs,
            },
        )
        .await
        .unwrap();
    let states = f.builder.build_states(f.source, Utc::now()).await.unwrap();
    assert_eq!(states.len(), 1);
    assert_eq!(
        states[0].status,
        shelf_sync::BuildStatus::Skipped {
            reason: shelf_sync::SkipReason::SourceDisabled
        }
    );
}

/// A minisign public key and the signature file of `data`.
fn minisign(data: &[u8]) -> (String, String) {
    minisign_file(data, "SHA256SUMS")
}

/// A minisign public key and the signature file of `data`, whose trusted
/// comment names `file`, as minisign writes it.
fn minisign_file(data: &[u8], file: &str) -> (String, String) {
    use base64::Engine;
    use ed25519_dalek::{Signer, SigningKey};
    let b64 = base64::engine::general_purpose::STANDARD;
    let key = SigningKey::from_bytes(&[3; 32]);
    let id = [8, 7, 6, 5, 4, 3, 2, 1];
    let mut public = b"Ed".to_vec();
    public.extend(id);
    public.extend(key.verifying_key().to_bytes());
    let sig = key.sign(data).to_bytes();
    let mut line = b"Ed".to_vec();
    line.extend(id);
    line.extend(sig);
    let trusted = format!("timestamp:1\tfile:{file}\thashed");
    let mut comment = sig.to_vec();
    comment.extend(trusted.as_bytes());
    (
        b64.encode(public),
        format!(
            "untrusted comment: x\n{}\ntrusted comment: {trusted}\n{}\n",
            b64.encode(line),
            b64.encode(key.sign(&comment).to_bytes())
        ),
    )
}

/// Build one release of `assets` (name, bytes, forge digest: `Some("")`
/// for none, as Forgejo gives for files no checksum file lists) with
/// `recipe`: the built packages, or the failure.
async fn build_checked(
    recipe: shelf_core::recipe::Recipe,
    assets: Vec<(&'static str, Vec<u8>, Option<String>)>,
) -> Result<Vec<String>, String> {
    let f = fixture_with(vec![PackageFormat::Deb], recipe, 1, move |forge| {
        let assets = assets
            .into_iter()
            .map(|(name, bytes, digest)| raw(forge, name, bytes, digest))
            .collect();
        vec![release("v1", 1, assets)]
    })
    .await;
    // The check files are kept, and are not inputs.
    let states = f.builder.build_states(f.source, Utc::now()).await.unwrap();
    let inputs: Vec<_> = states.iter().filter_map(|s| s.input.as_deref()).collect();
    assert_eq!(inputs, ["tool_linux_amd64.tar.gz"], "{states:?}");
    let summary = f.builder.build_pending(Utc::now()).await.unwrap();
    match summary.failed.as_slice() {
        [] => Ok(summary.built),
        failed => Err(failed.join("; ")),
    }
}

#[tokio::test]
async fn checksums_and_signatures_are_checked_before_building() {
    const INPUT: &str = "tool_linux_amd64.tar.gz";
    let archive = tar_gz(&[("tool", ELF)]);
    let sums = format!("{}  {INPUT}\n", hex(&archive)).into_bytes();
    let (key, sig) = minisign(&sums);
    let mut recipe = recipe();
    recipe.verify = Some(shelf_core::recipe::Verify {
        checksums: Some("SHA256SUMS".into()),
        minisign_key: Some(key),
        cosign_key: None,
        ..Default::default()
    });
    let other_sums = format!("{}  {INPUT}\n", "0".repeat(64)).into_bytes();
    let none = || Some(String::new());
    let input = || (INPUT, archive.clone(), None);
    for (assets, expected) in [
        // The checksum file and its signature without forge digests.
        (
            vec![
                input(),
                ("SHA256SUMS", sums.clone(), none()),
                ("SHA256SUMS.minisig", sig.clone().into_bytes(), none()),
            ],
            Ok(()),
        ),
        (
            vec![
                input(),
                ("SHA256SUMS", sums.clone(), None),
                (
                    "SHA256SUMS.minisig",
                    b"untrusted comment: x\nbroken".to_vec(),
                    None,
                ),
            ],
            Err("SHA256SUMS.minisig: "),
        ),
        (
            vec![
                input(),
                ("SHA256SUMS", other_sums, None),
                ("SHA256SUMS.minisig", sig.clone().into_bytes(), None),
            ],
            Err("another SHA-256"),
        ),
        (
            vec![input(), ("SHA256SUMS", sums.clone(), None)],
            Err("no minisign signature"),
        ),
        (
            vec![
                input(),
                ("SHA256SUMS.minisig", sig.clone().into_bytes(), None),
            ],
            Err("no checksum file"),
        ),
        (
            vec![
                input(),
                ("SHA256SUMS", vec![b'x'; 2 << 20], none()),
                ("SHA256SUMS.minisig", sig.clone().into_bytes(), None),
            ],
            Err("larger than"),
        ),
    ] {
        let names: Vec<_> = assets.iter().map(|a| a.0).collect();
        match (build_checked(recipe.clone(), assets).await, expected) {
            (Ok(built), Ok(())) => assert_eq!(built, ["tool_1-1_amd64.deb"]),
            (Err(failure), Err(message)) => {
                assert!(failure.contains(message), "{names:?}: {failure}");
            }
            (got, _) => panic!("{names:?}: {got:?}"),
        }
    }
}

#[tokio::test]
async fn a_minisign_tag_binds_the_signature_to_the_release() {
    const INPUT: &str = "tool_linux_amd64.tar.gz";
    let archive = tar_gz(&[("tool", ELF)]);
    let sums = format!("{}  {INPUT}\n", hex(&archive)).into_bytes();
    let mut recipe = recipe();
    for (comment, expected) in [
        ("SHA256SUMS\ttool v1", Ok(())),
        (
            "SHA256SUMS\ttool v0",
            Err("does not name the release's tag v1"),
        ),
    ] {
        let (key, sig) = minisign_file(&sums, comment);
        recipe.verify = Some(shelf_core::recipe::Verify {
            checksums: Some("SHA256SUMS".into()),
            minisign_key: Some(key),
            minisign_tag: true,
            ..Default::default()
        });
        let assets = vec![
            (INPUT, archive.clone(), None),
            ("SHA256SUMS", sums.clone(), None),
            ("SHA256SUMS.minisig", sig.into_bytes(), None),
        ];
        match (build_checked(recipe.clone(), assets).await, expected) {
            (Ok(built), Ok(())) => assert_eq!(built, ["tool_1-1_amd64.deb"]),
            (Err(failure), Err(message)) => assert!(failure.contains(message), "{failure}"),
            (got, _) => panic!("{comment}: {got:?}"),
        }
    }
}

#[tokio::test]
async fn a_cosign_signature_of_the_input_is_checked() {
    use base64::Engine;
    use p256::ecdsa::signature::Signer;
    use p256::ecdsa::{DerSignature, SigningKey};
    use p256::pkcs8::{EncodePublicKey, LineEnding};
    const INPUT: &str = "tool_linux_amd64.tar.gz";
    let archive = tar_gz(&[("tool", ELF)]);
    let key = SigningKey::from_slice(&[5; 32]).unwrap();
    let sign = |data: &[u8]| {
        let sig: DerSignature = key.sign(data);
        base64::engine::general_purpose::STANDARD
            .encode(sig.as_bytes())
            .into_bytes()
    };
    let mut recipe = recipe();
    recipe.verify = Some(shelf_core::recipe::Verify {
        checksums: None,
        minisign_key: None,
        cosign_key: Some(
            key.verifying_key()
                .to_public_key_pem(LineEnding::LF)
                .unwrap(),
        ),
        ..Default::default()
    });
    let built = build_checked(
        recipe.clone(),
        vec![
            (INPUT, archive.clone(), None),
            ("tool_linux_amd64.tar.gz.sig", sign(&archive), None),
        ],
    )
    .await;
    assert_eq!(built.unwrap(), ["tool_1-1_amd64.deb"]);
    let failed = build_checked(
        recipe,
        vec![
            (INPUT, archive.clone(), None),
            ("tool_linux_amd64.tar.gz.sig", sign(b"other bytes"), None),
        ],
    )
    .await;
    assert!(failed.unwrap_err().contains(".sig: "));
}

#[tokio::test]
async fn arch_and_alpine_packages_are_built_when_they_can_be() {
    let mut with_user = recipe();
    with_user.user = Some(shelf_core::recipe::SystemUser {
        name: "tool".into(),
        home: None,
    });
    let formats = vec![
        PackageFormat::Deb,
        PackageFormat::Rpm,
        PackageFormat::Arch,
        PackageFormat::Alpine,
    ];
    // A system user: Alpine's scripts create it, as the others'.
    for recipe in [recipe(), with_user] {
        let f = fixture_with(formats.clone(), recipe, 1, |forge| {
            vec![release(
                "v2.0.0",
                1,
                vec![raw(
                    forge,
                    "tool_linux_amd64.tar.gz",
                    tar_gz(&[("tool", ELF)]),
                    None,
                )],
            )]
        })
        .await;
        let mut built = f.builder.build_pending(Utc::now()).await.unwrap().built;
        built.sort();
        assert_eq!(
            built,
            [
                "tool-2.0.0-1-x86_64.pkg.tar.zst",
                "tool-2.0.0-1.x86_64.rpm",
                "tool-2.0.0-r1.apk",
                "tool_2.0.0-1_amd64.deb",
            ]
        );
    }
}

#[tokio::test]
async fn a_pattern_scoped_to_alpine_builds_it_from_its_own_asset() {
    let mut recipe = recipe();
    recipe.assets.push(RecipeAsset {
        pattern: r"linux_amd64_musl\.tar\.gz$".into(),
        architecture: "amd64".into(),
        formats: vec!["alpine".into()],
    });
    let glibc = tar_gz(&[("tool", ELF)]);
    let musl = tar_gz(&[("tool", b"\x7fELF musl build")]);
    let f = fixture_with(
        vec![PackageFormat::Deb, PackageFormat::Alpine],
        recipe,
        1,
        move |forge| {
            vec![release(
                "v1",
                1,
                vec![
                    raw(forge, "tool_linux_amd64.tar.gz", glibc, None),
                    raw(forge, "tool_linux_amd64_musl.tar.gz", musl, None),
                ],
            )]
        },
    )
    .await;
    let states = f.builder.build_states(f.source, Utc::now()).await.unwrap();
    let amd64: Vec<_> = states
        .iter()
        .filter(|s| s.architecture == "amd64")
        .map(|s| (s.format, s.input.as_deref()))
        .collect();
    assert_eq!(
        amd64,
        [
            (Some(PackageFormat::Deb), Some("tool_linux_amd64.tar.gz")),
            (
                Some(PackageFormat::Alpine),
                Some("tool_linux_amd64_musl.tar.gz")
            ),
        ]
    );
    let mut built = f.builder.build_pending(Utc::now()).await.unwrap().built;
    built.sort();
    assert_eq!(built, ["tool-1-r1.apk", "tool_1-1_amd64.deb"]);
    // Each package holds its own input's binary.
    let releases = f.repo.list_releases(f.source).await.unwrap();
    let inputs: Vec<_> = releases[0]
        .assets
        .iter()
        .filter_map(|a| {
            shelf_core::recipe::parse_built_id(&a.forge_asset_id).map(|id| id.input.to_owned())
        })
        .collect();
    assert_eq!(inputs.len(), 2);
    assert_ne!(inputs[0], inputs[1]);
}

fn musl_scoped(mut recipe: Recipe, default_pattern: &str) -> Recipe {
    recipe.assets[0].pattern = default_pattern.into();
    recipe.assets.push(RecipeAsset {
        pattern: r"linux_amd64_musl\.tar\.gz$".into(),
        architecture: "amd64".into(),
        formats: vec!["alpine".into()],
    });
    recipe
}

#[tokio::test]
async fn each_format_s_input_is_checked_against_the_checksums() {
    let glibc = tar_gz(&[("tool", ELF)]);
    let musl = tar_gz(&[("tool", b"\x7fELF musl build")]);
    let mut recipe = musl_scoped(recipe(), r"linux_amd64\.tar\.gz$");
    recipe.verify = Some(shelf_core::recipe::Verify {
        checksums: Some("^SHA256SUMS$".into()),
        minisign_key: None,
        cosign_key: None,
        ..Default::default()
    });
    let both = format!(
        "{}  tool_linux_amd64.tar.gz\n{}  tool_linux_amd64_musl.tar.gz\n",
        hex(&glibc),
        hex(&musl)
    );
    let glibc_only = format!("{}  tool_linux_amd64.tar.gz\n", hex(&glibc));
    for (sums, built, failed) in [
        (both, vec!["tool-1-r1.apk", "tool_1-1_amd64.deb"], None),
        (
            glibc_only,
            vec!["tool_1-1_amd64.deb"],
            Some("does not list tool_linux_amd64_musl.tar.gz"),
        ),
    ] {
        let (glibc, musl) = (glibc.clone(), musl.clone());
        let f = fixture_with(
            vec![PackageFormat::Deb, PackageFormat::Alpine],
            recipe.clone(),
            1,
            move |forge| {
                vec![release(
                    "v1",
                    1,
                    vec![
                        raw(forge, "tool_linux_amd64.tar.gz", glibc, None),
                        raw(forge, "tool_linux_amd64_musl.tar.gz", musl, None),
                        raw(forge, "SHA256SUMS", sums.into_bytes(), None),
                    ],
                )]
            },
        )
        .await;
        let summary = f.builder.build_pending(Utc::now()).await.unwrap();
        let mut got = summary.built.clone();
        got.sort();
        assert_eq!(got, built, "{:?}", summary.failed);
        match failed {
            None => assert!(summary.failed.is_empty(), "{:?}", summary.failed),
            Some(message) => {
                assert_eq!(summary.failed.len(), 1, "{:?}", summary.failed);
                assert!(summary.failed[0].contains(message), "{:?}", summary.failed);
            }
        }
    }
}

#[tokio::test]
async fn an_unscoped_pattern_matching_the_scoped_asset_blocks_only_its_formats() {
    let recipe = musl_scoped(recipe(), "linux_amd64");
    let f = fixture_with(
        vec![PackageFormat::Deb, PackageFormat::Alpine],
        recipe,
        1,
        |forge| {
            vec![release(
                "v1",
                1,
                vec![
                    raw(
                        forge,
                        "tool_linux_amd64.tar.gz",
                        tar_gz(&[("tool", ELF)]),
                        None,
                    ),
                    raw(
                        forge,
                        "tool_linux_amd64_musl.tar.gz",
                        tar_gz(&[("tool", ELF)]),
                        None,
                    ),
                ],
            )]
        },
    )
    .await;
    let summary = f.builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(summary.built, ["tool-1-r1.apk"]);
    assert!(
        summary
            .failed
            .iter()
            .any(|n| n.contains("(amd64, deb): several assets match")),
        "{:?}",
        summary.failed
    );
    let states = f.builder.build_states(f.source, Utc::now()).await.unwrap();
    let amd64: Vec<_> = states
        .iter()
        .filter(|s| s.architecture == "amd64")
        .map(|s| {
            (
                s.format,
                matches!(
                    s.status,
                    shelf_sync::BuildStatus::Skipped {
                        reason: shelf_sync::SkipReason::SeveralAssets { .. }
                    }
                ),
            )
        })
        .collect();
    assert_eq!(
        amd64,
        [
            (Some(PackageFormat::Deb), true),
            (Some(PackageFormat::Alpine), false)
        ]
    );
}

#[tokio::test]
async fn an_architecture_with_only_an_alpine_pattern_shows_only_alpine() {
    let mut recipe = recipe();
    recipe.assets[1].formats = vec!["alpine".into()];
    let f = fixture_with(
        vec![PackageFormat::Deb, PackageFormat::Alpine],
        recipe,
        1,
        |forge| {
            vec![release(
                "v1",
                1,
                vec![raw(
                    forge,
                    "tool_linux_arm64.tar.gz",
                    tar_gz(&[("tool", ELF)]),
                    None,
                )],
            )]
        },
    )
    .await;
    let states = f.builder.build_states(f.source, Utc::now()).await.unwrap();
    let arm64: Vec<_> = states
        .iter()
        .filter(|s| s.architecture == "arm64")
        .map(|s| s.format)
        .collect();
    assert_eq!(arm64, [Some(PackageFormat::Alpine)], "{states:?}");
    let summary = f.builder.build_pending(Utc::now()).await.unwrap();
    assert_eq!(summary.built, ["tool-1-r1.apk"], "{:?}", summary.failed);
}

/// A release file: name, bytes, forge digest.
type ReleaseFile = (&'static str, Vec<u8>, Option<String>);

#[tokio::test]
async fn each_input_s_own_checksum_file_is_checked() {
    const INPUT: &str = "tool_linux_amd64.tar.gz";
    const SUMS: &str = "tool_linux_amd64.tar.gz.sha256sum";
    let archive = tar_gz(&[("tool", ELF)]);
    let binary_sha = hex(ELF);
    let verify = |key: Option<String>| shelf_core::recipe::Verify {
        checksums: Some("{asset}.sha256sum".into()),
        minisign_key: key,
        cosign_key: None,
        ..Default::default()
    };
    let with = |verify: shelf_core::recipe::Verify, files: bool| {
        let mut r = recipe();
        r.verify = Some(verify);
        if files {
            r.files = vec![shelf_core::recipe::RecipeFile {
                source: "README".into(),
                destination: "/usr/share/doc/tool/README".into(),
                mode: None,
                config: false,
            }];
        }
        r
    };
    let archive_sums = format!("{}  {INPUT}\n", hex(&archive)).into_bytes();
    let (key, sig) = minisign_file(&archive_sums, SUMS);
    let (_, moved) = minisign_file(&archive_sums, "tool_linux_amd64.tar.gz.sha256");
    let stem_sums =
        format!("{binary_sha}  target/x86_64-unknown-linux-musl/release/tool\n").into_bytes();
    let (stem_key, stem_sig) = minisign_file(&stem_sums, "tool_linux_amd64.sha256sum");
    let none = || Some(String::new());
    let cosign = p256::ecdsa::SigningKey::from_slice(&[5; 32]).unwrap();
    let cosign_pem = {
        use p256::pkcs8::{EncodePublicKey, LineEnding};
        cosign
            .verifying_key()
            .to_public_key_pem(LineEnding::LF)
            .unwrap()
    };
    let cosign_sign = |data: &[u8]| {
        use base64::Engine;
        use p256::ecdsa::DerSignature;
        use p256::ecdsa::signature::Signer;
        let sig: DerSignature = cosign.sign(data);
        base64::engine::general_purpose::STANDARD
            .encode(sig.as_bytes())
            .into_bytes()
    };
    let cases: Vec<(
        shelf_core::recipe::Recipe,
        Vec<ReleaseFile>,
        Result<(), &str>,
    )> = vec![
        // The archive's digest, signed, files without forge digests.
        (
            with(verify(Some(key.clone())), false),
            vec![
                (SUMS, archive_sums.clone(), none()),
                (
                    "tool_linux_amd64.tar.gz.sha256sum.minisig",
                    sig.into_bytes(),
                    none(),
                ),
            ],
            Ok(()),
        ),
        // A bare hash.
        (
            with(verify(None), false),
            vec![(SUMS, format!("{}\n", hex(&archive)).into_bytes(), None)],
            Ok(()),
        ),
        // The binary's digest, under its build path: checked once extracted.
        (
            with(verify(None), false),
            vec![(
                SUMS,
                format!("{binary_sha}  target/x86_64-unknown-linux-musl/release/tool\n")
                    .into_bytes(),
                None,
            )],
            Ok(()),
        ),
        (
            with(verify(None), false),
            vec![(
                SUMS,
                format!("{}  target/release/tool\n", "0".repeat(64)).into_bytes(),
                None,
            )],
            Err("does not have the SHA-256 its checksum file lists"),
        ),
        (
            with(verify(None), true),
            vec![(
                SUMS,
                format!("{binary_sha}  target/release/tool\n").into_bytes(),
                None,
            )],
            Err("vouches for the binary only"),
        ),
        (
            with(verify(None), false),
            vec![(
                SUMS,
                format!("{binary_sha}  target/release/other\n").into_bytes(),
                None,
            )],
            Err("lists neither"),
        ),
        // A signature moved from another file does not count.
        (
            with(verify(Some(key.clone())), false),
            vec![
                (SUMS, archive_sums.clone(), None),
                (
                    "tool_linux_amd64.tar.gz.sha256sum.minisig",
                    moved.into_bytes(),
                    None,
                ),
            ],
            Err("is for tool_linux_amd64.tar.gz.sha256, not tool_linux_amd64.tar.gz.sha256sum"),
        ),
        // Another digest for the archive.
        (
            with(verify(None), false),
            vec![(
                SUMS,
                format!("{}  {INPUT}\n", "0".repeat(64)).into_bytes(),
                None,
            )],
            Err("lists another SHA-256"),
        ),
        // Two names, neither the input.
        (
            with(verify(None), false),
            vec![(
                SUMS,
                format!("{binary_sha}  tool\n{binary_sha}  other\n").into_bytes(),
                None,
            )],
            Err("does not list tool_linux_amd64.tar.gz"),
        ),
        // zellij's naming, the binary's digest, signed.
        (
            {
                let mut r = with(verify(Some(stem_key.clone())), false);
                r.verify.as_mut().unwrap().checksums = Some("{stem}.sha256sum".into());
                r.binary_path = Some("tool".into());
                r
            },
            vec![
                ("tool_linux_amd64.sha256sum", stem_sums.clone(), None),
                (
                    "tool_linux_amd64.sha256sum.minisig",
                    stem_sig.clone().into_bytes(),
                    None,
                ),
            ],
            Ok(()),
        ),
        // A bare hash in a file whose name says nothing of its target.
        (
            {
                let mut r = with(verify(None), false);
                r.verify.as_mut().unwrap().checksums = Some("{asset}.sha256.txt".into());
                r
            },
            vec![(
                "tool_linux_amd64.tar.gz.sha256.txt",
                format!("{}\n", hex(&archive)).into_bytes(),
                None,
            )],
            Ok(()),
        ),
        // `sha256sum < file`: named `-`.
        (
            with(verify(None), false),
            vec![(SUMS, format!("{}  -\n", hex(&archive)).into_bytes(), None)],
            Ok(()),
        ),
        // A bare hash is the input's: the binary's does not match it.
        (
            {
                let mut r = with(verify(None), false);
                r.verify.as_mut().unwrap().checksums = Some("{stem}.sha256sum".into());
                r
            },
            vec![(
                "tool_linux_amd64.sha256sum",
                format!("{binary_sha}\n").into_bytes(),
                None,
            )],
            Err("lists another SHA-256"),
        ),
        // `binaryPath` with wildcards: the listed name matches its last segment.
        (
            {
                let mut r = with(verify(None), false);
                r.binary_path = Some("to?l".into());
                r
            },
            vec![(
                SUMS,
                format!("{binary_sha}  target/release/tool\n").into_bytes(),
                None,
            )],
            Ok(()),
        ),
        // The regex mode reads no bare hash.
        (
            {
                let mut r = with(verify(None), false);
                r.verify.as_mut().unwrap().checksums = Some("^SUMS$".into());
                r
            },
            vec![("SUMS", format!("{}\n", hex(&archive)).into_bytes(), None)],
            Err("SUMS does not list tool_linux_amd64.tar.gz"),
        ),
        // The input's own file, signed with cosign.
        (
            {
                let mut r = with(verify(None), false);
                r.verify.as_mut().unwrap().cosign_key = Some(cosign_pem.clone());
                r
            },
            vec![
                (SUMS, archive_sums.clone(), None),
                (
                    "tool_linux_amd64.tar.gz.sha256sum.sig",
                    cosign_sign(&archive_sums),
                    None,
                ),
            ],
            Ok(()),
        ),
        (
            with(verify(None), false),
            vec![],
            Err("no checksum file tool_linux_amd64.tar.gz.sha256sum"),
        ),
    ];
    for (recipe, files, expected) in cases {
        let names: Vec<_> = files.iter().map(|f| f.0).collect();
        let mut assets = vec![(INPUT, archive.clone(), None)];
        assets.extend(files);
        match (build_checked(recipe, assets).await, expected) {
            (Ok(built), Ok(())) => assert_eq!(built, ["tool_1-1_amd64.deb"], "{names:?}"),
            (Err(failure), Err(message)) => {
                assert!(failure.contains(message), "{names:?}: {failure}")
            }
            (got, _) => panic!("{names:?}: {got:?}"),
        }
    }
}

/// A recorded Sigstore fixture (see shelf-signing's fixtures README).
fn sigstore_fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../shelf-signing/tests/fixtures/sigstore/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// uv 0.14.0's installer: a script, so a bare input, and one of the
/// subjects of the release's recorded attestation.
const UV_INSTALLER: &str = "uv-installer.sh";

fn uv_recipe(attestation: shelf_core::recipe::AttestationCheck) -> Recipe {
    let mut recipe = recipe();
    recipe.binary_name = Some("uv-installer".into());
    recipe.assets = vec![RecipeAsset {
        pattern: r"^uv-installer\.sh$".into(),
        architecture: "amd64".into(),
        formats: vec![],
    }];
    recipe.verify = Some(shelf_core::recipe::Verify {
        attestation: Some(attestation),
        ..Default::default()
    });
    recipe
}

/// The workflow that attested uv 0.14.0.
const UV_WORKFLOW: &str = ".github/workflows/release.yml";

/// An attestation check of astral-sh/uv, by `workflow`, on `git_ref`.
fn uv_check(workflow: Option<&str>, git_ref: Option<&str>) -> shelf_core::recipe::AttestationCheck {
    shelf_core::recipe::AttestationCheck {
        repository: Some("astral-sh/uv".into()),
        workflow: workflow.map(str::to_owned),
        git_ref: git_ref.map(str::to_owned),
    }
}

/// Mount the attestations API's `answer` for the file whose SHA-256 is
/// `sha256`, asked for `times`.
async fn mount_attestations(
    server: &wiremock::MockServer,
    sha256: &str,
    answer: wiremock::ResponseTemplate,
    times: impl Into<wiremock::Times>,
) {
    use wiremock::matchers::{method, path, query_param};
    wiremock::Mock::given(method("GET"))
        .and(path(format!(
            "/repos/astral-sh/uv/attestations/sha256:{sha256}"
        )))
        .and(query_param("predicate_type", "provenance"))
        .respond_with(answer)
        .expect(times)
        .mount(server)
        .await;
}

/// Build the uv installer, its attestations served by `server` as
/// `answer` (the API's JSON, or a status).
async fn build_attested(
    server: &wiremock::MockServer,
    recipe: Recipe,
    answer: wiremock::ResponseTemplate,
) -> Result<Vec<String>, String> {
    let installer = sigstore_fixture(UV_INSTALLER);
    mount_attestations(server, &hex(&installer), answer, 1).await;
    build_uv(server, recipe, None).await
}

/// Build the uv installer of release 0.14.0, with `sums` as its
/// `SHA256SUMS` when given, the attestations API mocked by `server`.
async fn build_uv(
    server: &wiremock::MockServer,
    recipe: Recipe,
    sums: Option<Vec<u8>>,
) -> Result<Vec<String>, String> {
    let installer = sigstore_fixture(UV_INSTALLER);
    let github = shelf_forge::GitHub::new(&server.uri(), None).unwrap();
    let f = fixture_with(vec![PackageFormat::Deb], recipe, 1, move |forge| {
        forge.attestations = Some(github);
        let mut assets = vec![raw(forge, UV_INSTALLER, installer, None)];
        if let Some(sums) = sums {
            assets.push(raw(forge, "SHA256SUMS", sums, None));
        }
        vec![release("0.14.0", 1, assets)]
    })
    .await;
    let summary = f.builder.build_pending(Utc::now()).await.unwrap();
    match summary.failed.as_slice() {
        [] => Ok(summary.built),
        failed => Err(failed.join("; ")),
    }
}

fn uv_attestations() -> serde_json::Value {
    serde_json::from_slice(&sigstore_fixture("uv-attestations.json")).unwrap()
}

#[tokio::test]
async fn an_attestation_of_the_input_lets_it_build() {
    let server = wiremock::MockServer::start().await;
    let check = uv_check(Some(UV_WORKFLOW), Some("refs/heads/main"));
    let built = build_attested(
        &server,
        uv_recipe(check),
        wiremock::ResponseTemplate::new(200).set_body_json(uv_attestations()),
    )
    .await
    .unwrap();
    assert_eq!(built, ["tool_0.14.0-1_amd64.deb"]);
}

#[tokio::test]
async fn an_offloaded_attestation_is_read_from_its_bundle_url() {
    use wiremock::matchers::{method, path};
    let server = wiremock::MockServer::start().await;
    let mut answer = uv_attestations();
    for a in answer["attestations"].as_array_mut().unwrap() {
        a["bundle"] = serde_json::Value::Null;
        a["bundle_url"] = format!(
            "{}/blob/{}.json.sn",
            server.uri(),
            a["initiator"].as_str().unwrap()
        )
        .into();
    }
    wiremock::Mock::given(method("GET"))
        .and(path("/blob/user.json.sn"))
        .respond_with(
            wiremock::ResponseTemplate::new(200)
                .set_body_bytes(sigstore_fixture("uv-bundle.json.sn")),
        )
        .expect(1)
        .mount(&server)
        .await;
    let built = build_attested(
        &server,
        // Any ref; the repository is set (the source is o/tool).
        uv_recipe(uv_check(Some(UV_WORKFLOW), None)),
        wiremock::ResponseTemplate::new(200).set_body_json(answer),
    )
    .await
    .unwrap();
    assert_eq!(built, ["tool_0.14.0-1_amd64.deb"]);
}

#[tokio::test]
async fn a_missing_or_foreign_attestation_fails_the_build() {
    let uv = uv_check;
    let ok = || wiremock::ResponseTemplate::new(200).set_body_json(uv_attestations());
    for (check, answer, expected) in [
        (
            uv(Some(".github/workflows/publish.yml"), None),
            ok(),
            "not workflow .github/workflows/publish.yml",
        ),
        // `{tag}` is the release's: uv signs on its main branch.
        (
            uv(Some(UV_WORKFLOW), Some("refs/tags/{tag}")),
            ok(),
            "not on refs/tags/0.14.0",
        ),
        (
            uv(Some(UV_WORKFLOW), None),
            wiremock::ResponseTemplate::new(404),
            "astral-sh/uv holds no build provenance attestation of uv-installer.sh",
        ),
        (
            uv(Some(UV_WORKFLOW), None),
            wiremock::ResponseTemplate::new(500),
            "attestations of uv-installer.sh: unexpected HTTP status 500",
        ),
    ] {
        let server = wiremock::MockServer::start().await;
        let failure = build_attested(&server, uv_recipe(check.clone()), answer)
            .await
            .unwrap_err();
        assert!(failure.contains(expected), "{check:?}: {failure}");
    }
    // A recipe without a workflow (saved before it was required, or
    // never validated) is refused before asking GitHub.
    let server = wiremock::MockServer::start().await;
    let failure = build_uv(&server, uv_recipe(uv(None, None)), None)
        .await
        .unwrap_err();
    assert!(
        failure.contains("verify.attestation.workflow is required"),
        "{failure}"
    );
    // The source's repository by default: o/tool attests nothing.
    let server = wiremock::MockServer::start().await;
    let github = shelf_forge::GitHub::new(&server.uri(), None).unwrap();
    let installer = sigstore_fixture(UV_INSTALLER);
    let f = fixture_with(
        vec![PackageFormat::Deb],
        uv_recipe(shelf_core::recipe::AttestationCheck {
            workflow: Some(UV_WORKFLOW.into()),
            ..Default::default()
        }),
        1,
        move |forge| {
            forge.attestations = Some(github);
            vec![release(
                "0.14.0",
                1,
                vec![raw(forge, UV_INSTALLER, installer, None)],
            )]
        },
    )
    .await;
    let summary = f.builder.build_pending(Utc::now()).await.unwrap();
    assert!(
        summary
            .failed
            .join("; ")
            .contains("o/tool holds no build provenance attestation"),
        "{summary:?}"
    );
}

/// The uv recipe, its installer listed in the release's `SHA256SUMS`.
fn uv_recipe_with_sums(check: shelf_core::recipe::AttestationCheck) -> Recipe {
    let mut recipe = uv_recipe(check);
    recipe.verify.as_mut().unwrap().checksums = Some("^SHA256SUMS$".into());
    recipe
}

// No recorded attestation names a checksum file whose bytes we hold (uv's
// subjects are its archives, installers, source and dist-manifest.json;
// cli/cli's, its archives): the checksum file's path is checked with the
// installer as the attested file, and with a real bundle that is not
// about the checksum file.

#[tokio::test]
async fn an_attested_input_listed_in_a_checksum_file_builds() {
    let server = wiremock::MockServer::start().await;
    let installer = sigstore_fixture(UV_INSTALLER);
    let sums = format!("{}  {UV_INSTALLER}\n", hex(&installer)).into_bytes();
    let ok = wiremock::ResponseTemplate::new(200).set_body_json(uv_attestations());
    mount_attestations(&server, &hex(&installer), ok, 1).await;
    // The input's attestation is enough: the checksum file's is not
    // asked for.
    mount_attestations(
        &server,
        &hex(&sums),
        wiremock::ResponseTemplate::new(404),
        0,
    )
    .await;
    let recipe = uv_recipe_with_sums(uv_check(Some(UV_WORKFLOW), Some("refs/heads/main")));
    let built = build_uv(&server, recipe, Some(sums)).await.unwrap();
    assert_eq!(built, ["tool_0.14.0-1_amd64.deb"]);
}

#[tokio::test]
async fn the_checksum_file_s_attestation_is_asked_for_and_must_name_it() {
    let server = wiremock::MockServer::start().await;
    let installer = sigstore_fixture(UV_INSTALLER);
    let sums = format!("{}  {UV_INSTALLER}\n", hex(&installer)).into_bytes();
    // None of the input: GitHub is asked about the checksum file, and
    // answers with a real bundle, about other files.
    mount_attestations(
        &server,
        &hex(&installer),
        wiremock::ResponseTemplate::new(404),
        1,
    )
    .await;
    mount_attestations(
        &server,
        &hex(&sums),
        wiremock::ResponseTemplate::new(200).set_body_json(uv_attestations()),
        1,
    )
    .await;
    let recipe = uv_recipe_with_sums(uv_check(Some(UV_WORKFLOW), None));
    let failure = build_uv(&server, recipe, Some(sums)).await.unwrap_err();
    assert!(
        failure.contains("no attestation of uv-installer.sh or SHA256SUMS passes: SHA256SUMS #1: the attestation does not verify"),
        "{failure}"
    );
}

#[tokio::test]
async fn an_attestation_never_vouches_for_a_checksum_mismatch() {
    let installer = sigstore_fixture(UV_INSTALLER);
    // The checksum file lists another SHA-256 for the input: refused,
    // whichever of the two GitHub attests.
    let sums = format!("{}  {UV_INSTALLER}\n", "0".repeat(64)).into_bytes();
    for attested in [hex(&installer), hex(&sums)] {
        let server = wiremock::MockServer::start().await;
        mount_attestations(
            &server,
            &attested,
            wiremock::ResponseTemplate::new(200).set_body_json(uv_attestations()),
            0..=1,
        )
        .await;
        let recipe = uv_recipe_with_sums(uv_check(Some(UV_WORKFLOW), None));
        let failure = build_uv(&server, recipe, Some(sums.clone()))
            .await
            .unwrap_err();
        assert!(
            failure.contains("SHA256SUMS lists another SHA-256 for uv-installer.sh"),
            "{failure}"
        );
    }
}

#[tokio::test]
async fn attestations_need_a_github_source_at_build_time() {
    // A recipe saved before its source moved to another forge (or never
    // validated): refused when building, before asking anyone.
    let server = wiremock::MockServer::start().await;
    let github = shelf_forge::GitHub::new(&server.uri(), None).unwrap();
    let installer = sigstore_fixture(UV_INSTALLER);
    let f = fixture_on(
        ForgeKind::Forgejo,
        vec![PackageFormat::Deb],
        uv_recipe(uv_check(Some(UV_WORKFLOW), None)),
        1,
        move |forge| {
            forge.attestations = Some(github);
            vec![release(
                "0.14.0",
                1,
                vec![raw(forge, UV_INSTALLER, installer, None)],
            )]
        },
    )
    .await;
    let summary = f.builder.build_pending(Utc::now()).await.unwrap();
    assert!(
        summary
            .failed
            .join("; ")
            .contains("attestations need a GitHub source"),
        "{summary:?}"
    );
    assert!(summary.built.is_empty());
}

#[tokio::test]
async fn a_keyless_cosign_bundle_of_the_input_is_checked() {
    const INPUT: &str = "tool_linux_amd64.tar.gz";
    let archive = tar_gz(&[("tool", ELF)]);
    let mut recipe = recipe();
    recipe.verify = Some(shelf_core::recipe::Verify {
        sigstore: Some(shelf_core::recipe::SigstoreCheck {
            bundle: "{asset}.sigstore.json".into(),
            identity: "keyless@projectsigstore.iam.gserviceaccount.com".into(),
            issuer: Some("https://accounts.google.com".into()),
        }),
        ..Default::default()
    });
    // A real bundle, of another file (cosign's own binary): the check
    // reads it, and refuses it for this input.
    let failure = build_checked(
        recipe.clone(),
        vec![
            (INPUT, archive.clone(), None),
            (
                "tool_linux_amd64.tar.gz.sigstore.json",
                sigstore_fixture("cosign.sigstore.json"),
                Some(String::new()),
            ),
        ],
    )
    .await
    .unwrap_err();
    assert!(
        failure
            .contains("tool_linux_amd64.tar.gz.sigstore.json: the Sigstore bundle does not verify"),
        "{failure}"
    );
    let failure = build_checked(recipe, vec![(INPUT, archive, None)])
        .await
        .unwrap_err();
    assert!(
        failure.contains("no Sigstore bundle tool_linux_amd64.tar.gz.sigstore.json"),
        "{failure}"
    );
}

#[tokio::test]
async fn a_large_package_is_stored_whole_in_parts() {
    let store = shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap();
    let bytes: Vec<u8> = (0..(20 << 20) + 1).map(|i| (i % 251) as u8).collect();
    BuiltStore::put(&store, "built/aa/x", bytes.clone())
        .await
        .unwrap();
    assert!(store.read_all("built/aa/x").await.unwrap() == bytes);
}
