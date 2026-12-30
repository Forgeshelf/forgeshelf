//! Indexer against a forge serving in-memory packages and a real
//! (in-memory SQLite) repository.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Utc;
use shelf_core::model::{ForgeKind, PackageFormat};
use shelf_core::package::IndexState;
use shelf_core::range::{RangeError, RangeReader};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    ForgeRepository, PackageMetaRepository, ReleaseRepository, SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};
use shelf_forge::{Forge, ForgeError, ReleaseList, RepoRef};
use shelf_persistence::{SeaOrmRepository, connect, run_migrations};
use shelf_sync::{IndexSummary, Indexer};

fn deb(package: &str) -> Vec<u8> {
    let control = format!("Package: {package}\nVersion: 1.2.3\nArchitecture: arm64\n");
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(control.len() as u64);
    header.set_cksum();
    tar.append_data(&mut header, "./control", control.as_bytes())
        .unwrap();
    let tar = tar.into_inner().unwrap();

    let mut out = b"!<arch>\n".to_vec();
    for (name, data) in [("debian-binary", b"2.0\n".to_vec()), ("control.tar", tar)] {
        let header = format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            name,
            0,
            0,
            0,
            100644,
            data.len()
        );
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(&data);
        if data.len() % 2 == 1 {
            out.push(b'\n');
        }
    }
    out
}

/// Serves files by URL; unknown URLs fail with a network error.
#[derive(Default)]
struct FileForge {
    files: HashMap<String, Vec<u8>>,
    reads: Arc<Mutex<Vec<String>>>,
}

struct Served {
    url: String,
    bytes: Option<Vec<u8>>,
    reads: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl RangeReader for Served {
    async fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>, RangeError> {
        self.reads.lock().unwrap().push(self.url.clone());
        match &self.bytes {
            Some(bytes) => bytes.as_slice().read_at(offset, len).await,
            None => Err(RangeError::Network("connection reset".into())),
        }
    }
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
        unimplemented!("the indexer never lists releases")
    }
    async fn download(
        &self,
        _: &shelf_forge::SourceOrigin,
        _url: &str,
    ) -> Result<shelf_forge::Download, ForgeError> {
        unimplemented!("not downloaded in these tests")
    }
    fn range_reader(&self, _: &shelf_forge::SourceOrigin, url: &str) -> Box<dyn RangeReader> {
        Box::new(Served {
            url: url.to_owned(),
            bytes: self.files.get(url).cloned(),
            reads: self.reads.clone(),
        })
    }
}

fn asset(name: &str, sha: char) -> AssetData {
    AssetData {
        forge_asset_id: name.into(),
        name: format!("{name}.deb"),
        size: 1000,
        sha256: sha.to_string().repeat(64),
        sha256_claimed: false,
        download_url: format!("https://example.test/{name}.deb"),
        content_type: None,
        format: PackageFormat::Deb,
    }
}

async fn repo_with(assets: Vec<AssetData>) -> SeaOrmRepository {
    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    let repo = SeaOrmRepository::new(conn);
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let source = repo
        .create_source(
            github.id,
            SourceInput {
                owner: "o".into(),
                repo: "r".into(),
                enabled: true,
                private: false,
                rules: SelectionRules {
                    formats: vec![PackageFormat::Deb],
                    architectures: vec![],
                    include_pattern: None,
                    exclude_pattern: None,
                    keep_releases: None,
                    include_prereleases: false,
                },
                poll_interval_secs: 3600,
            },
        )
        .await
        .unwrap();
    let release = ReleaseData {
        forge_release_id: "1".into(),
        tag: "v1".into(),
        name: None,
        prerelease: false,
        published_at: Utc::now(),
        assets,
    };
    repo.sync_releases(source.id, vec![release]).await.unwrap();
    repo
}

#[tokio::test]
async fn pending_packages_are_parsed_and_failures_recorded() {
    let repo = Arc::new(
        repo_with(vec![
            asset("good", 'a'),
            asset("junk", 'b'),
            asset("offline", 'c'),
        ])
        .await,
    );
    let mut forge = FileForge::default();
    forge
        .files
        .insert("https://example.test/good.deb".into(), deb("tool"));
    forge.files.insert(
        "https://example.test/junk.deb".into(),
        b"<html>not found</html>".to_vec(),
    );
    let forge = Arc::new(forge);

    let indexer = Indexer::new(repo.clone(), forge.clone()).with_limits(2, 10);
    let summary = indexer.index_all(Utc::now()).await.unwrap();
    assert_eq!(
        summary,
        IndexSummary {
            indexed: 1,
            failed: 2
        }
    );

    let versions = shelf_formats::parser_versions();
    let source = &repo.list_sources().await.unwrap()[0];
    let keys: Vec<_> = ['a', 'b', 'c']
        .map(|c| {
            versions
                .key(PackageFormat::Deb, &c.to_string().repeat(64), source.id)
                .unwrap()
        })
        .into();
    let states = repo.index_states(&keys).await.unwrap();
    match &states[0] {
        IndexState::Indexed(s) => assert_eq!(
            (s.name.as_str(), s.version.as_str(), s.arch.as_str()),
            ("tool", "1.2.3", "arm64")
        ),
        other => panic!("{other:?}"),
    }
    // Not a package: never retried. Network error: retried later.
    assert!(
        matches!(&states[1], IndexState::Failed { retry_at: None, error } if error.contains("not an ar archive"))
    );
    assert!(matches!(
        &states[2],
        IndexState::Failed {
            retry_at: Some(_),
            ..
        }
    ));
    let json = repo.package_meta(&keys[0]).await.unwrap().unwrap();
    assert!(json.contains(r#""Package","tool""#), "{json}");

    // Nothing left until the retry time.
    let reads = forge.reads.lock().unwrap().len();
    assert_eq!(
        indexer.index_all(Utc::now()).await.unwrap(),
        IndexSummary::default()
    );
    assert_eq!(forge.reads.lock().unwrap().len(), reads);
}

#[tokio::test]
async fn batches_are_chained_until_nothing_is_pending() {
    let names: Vec<String> = (0..7).map(|i| format!("pkg{i}")).collect();
    let shas = ['a', 'b', 'c', 'd', 'e', 'f', '1'];
    let assets = names.iter().zip(shas).map(|(n, s)| asset(n, s)).collect();
    let repo = Arc::new(repo_with(assets).await);
    let mut forge = FileForge::default();
    for n in &names {
        forge
            .files
            .insert(format!("https://example.test/{n}.deb"), deb(n));
    }

    let indexer = Indexer::new(repo, Arc::new(forge)).with_limits(3, 2);
    assert_eq!(
        indexer.index_all(Utc::now()).await.unwrap(),
        IndexSummary {
            indexed: 7,
            failed: 0
        }
    );
}

/// Pointed at another repository: the former one's releases are hidden at
/// once, its packages are no longer queued, and a header read for it
/// meanwhile is dropped.
#[tokio::test]
async fn a_move_drops_the_former_repository_from_indexing() {
    use shelf_core::package::{PackageSummary, ParsedMeta};

    let repo = repo_with(vec![asset("good", 'a')]).await;
    let versions = shelf_formats::parser_versions();
    let jobs = repo
        .pending_index_jobs(&versions, Utc::now(), 10)
        .await
        .unwrap();
    assert_eq!(jobs.len(), 1);
    let source = repo.list_sources().await.unwrap().remove(0);
    let mut moved = SourceInput {
        owner: source.owner.clone(),
        repo: "moved".into(),
        enabled: true,
        private: false,
        rules: source.rules.clone(),
        poll_interval_secs: source.poll_interval_secs,
    };
    moved.rules.keep_releases = None;
    repo.update_source(source.id, moved).await.unwrap();

    assert!(repo.list_releases(source.id).await.unwrap().is_empty());
    assert!(
        repo.pending_index_jobs(&versions, Utc::now(), 10)
            .await
            .unwrap()
            .is_empty()
    );
    let meta = ParsedMeta {
        summary: PackageSummary {
            name: "tool".into(),
            version: "1.0".into(),
            arch: "amd64".into(),
        },
        data: r#"{"Package":"tool"}"#.into(),
    };
    assert!(!repo.store_indexed_meta(&jobs[0], meta).await.unwrap());
    assert_eq!(
        repo.index_states(&[jobs[0].key.clone()]).await.unwrap(),
        [IndexState::Pending]
    );
}
