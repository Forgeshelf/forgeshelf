//! Lazy binary cache behind the repositories' `pool/` paths.

mod common;

use std::sync::Arc;
use std::time::Duration;

use actix_web::http::Method;
use actix_web::test;
use chrono::Utc;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use shelf_core::model::{ForgeKind, PackageFormat};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    CacheRepository, ForgeRepository, ReleaseRepository, SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};
use shelf_persistence::SeaOrmRepository;

const URL: &str = "https://github.com/o/r/releases/download/v1/tool_1_amd64.deb";

fn package() -> Vec<u8> {
    (0..25_000u32).map(|i| (i % 251) as u8).collect()
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A repository with one .deb asset of `package()`'s size and the given hash.
async fn repo_with(sha256: &str) -> SeaOrmRepository {
    let repo = common::repo().await;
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
    repo.sync_releases(
        source.id,
        vec![ReleaseData {
            forge_release_id: "1".into(),
            tag: "v1".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![AssetData {
                forge_asset_id: "a".into(),
                name: "tool_1_amd64.deb".into(),
                size: package().len() as u64,
                sha256: sha256.to_owned(),
                sha256_claimed: false,
                download_url: URL.into(),
                content_type: None,
                format: PackageFormat::Deb,
            }],
        }],
    )
    .await
    .unwrap();
    repo
}

async fn stored(repo: &SeaOrmRepository, sha256: &str) -> shelf_core::release::Asset {
    let sources: Vec<_> = repo
        .list_sources()
        .await
        .unwrap()
        .iter()
        .map(|s| s.id)
        .collect();
    repo.find_asset_by_sha256(PackageFormat::Deb, sha256, &sources)
        .await
        .unwrap()
        .unwrap()
        .0
}

fn origin() -> shelf_forge::SourceOrigin {
    shelf_forge::SourceOrigin::new(Default::default(), "o", "r")
}

fn pool(sha256: &str) -> String {
    format!("/apt/pool/{}/{sha256}/tool_1_amd64.deb", &sha256[..2])
}

/// The entry is committed by the background fill: wait for it.
async fn wait_for_entry(repo: &SeaOrmRepository, sha256: &str) -> shelf_core::cache::CacheEntry {
    for _ in 0..100 {
        if let Some(entry) = repo.find_cache_entry(sha256).await.unwrap() {
            return entry;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{sha256} was never cached");
}

#[actix_web::test]
async fn the_first_request_downloads_and_caches_then_the_cache_serves() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri(&pool(&digest)).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers().get("x-cache").unwrap(), "MISS");
    assert!(resp.headers().get("location").is_none(), "never a redirect");
    assert_eq!(resp.headers().get("content-length").unwrap(), "25000");
    assert_eq!(
        resp.headers().get("content-type").unwrap(),
        "application/vnd.debian.binary-package"
    );
    let got = test::read_body(resp).await.to_vec();
    let first_diff = got.iter().zip(package()).position(|(a, b)| *a != b);
    assert!(
        got == package(),
        "got {} bytes, first difference at {first_diff:?}",
        got.len()
    );
    let entry = wait_for_entry(&repo, &digest).await;
    assert_eq!(entry.size, 25_000);

    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri(&pool(&digest)).to_request(),
    )
    .await;
    assert_eq!(resp.headers().get("x-cache").unwrap(), "HIT");
    assert_eq!(test::read_body(resp).await.to_vec(), package());
    assert_eq!(forge.downloads(), 1, "served from the cache");
    assert_eq!(
        repo.find_cache_entry(&digest)
            .await
            .unwrap()
            .unwrap()
            .hit_count,
        1
    );
}

#[actix_web::test]
async fn a_corrupt_download_is_never_cached_and_fails_the_response() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    let mut corrupt = package();
    corrupt[1234] ^= 0xff;
    forge.serve(URL, corrupt);
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri(&pool(&digest)).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200, "headers left before the hash was known");
    // The body ends on an error: the client never takes it for a valid file.
    let mut body = std::pin::pin!(actix_web::body::to_bytes(resp.into_body()));
    assert!((&mut body).await.is_err());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(repo.find_cache_entry(&digest).await.unwrap().is_none());

    // Next request: downloaded again, not served from a bad copy.
    test::call_service(
        &app,
        test::TestRequest::get().uri(&pool(&digest)).to_request(),
    )
    .await;
    assert_eq!(forge.downloads(), 2);
}

#[actix_web::test]
async fn the_cache_fills_even_when_the_client_leaves() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let cache = common::test_cache(&repo, forge);
    let asset = stored(&repo, &digest).await;

    let mut served = cache.serve(&origin(), &asset).await.unwrap();
    let _ = served.body.next().await;
    drop(served); // the client hangs up after one chunk
    assert_eq!(wait_for_entry(&repo, &digest).await.size, 25_000);
}

#[actix_web::test]
async fn concurrent_requests_share_one_download() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(5));
    let cache = Arc::new(common::test_cache(&repo, forge.clone()));
    let asset = stored(&repo, &digest).await;

    // Ten clients, some arriving while the download is under way.
    let mut clients = Vec::new();
    for i in 0..10 {
        let (cache, asset) = (cache.clone(), asset.clone());
        clients.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(i * 7)).await;
            let served = cache.serve(&origin(), &asset).await.unwrap();
            let body: Vec<_> = served.body.map(|c| c.unwrap()).collect().await;
            body.concat()
        }));
    }
    for client in clients {
        assert_eq!(client.await.unwrap(), package());
    }
    assert_eq!(forge.downloads(), 1, "one download for every client");
    assert_eq!(cache.downloads_in_flight(), 0);
    wait_for_entry(&repo, &digest).await;
}

#[actix_web::test]
async fn followers_of_a_corrupt_download_all_fail() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    let mut corrupt = package();
    corrupt[20_000] ^= 0xff;
    forge.serve(URL, corrupt);
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(3));
    let cache = Arc::new(common::test_cache(&repo, forge.clone()));
    let asset = stored(&repo, &digest).await;

    let mut clients = Vec::new();
    for _ in 0..3 {
        let (cache, asset) = (cache.clone(), asset.clone());
        clients.push(tokio::spawn(async move {
            let served = cache.serve(&origin(), &asset).await.unwrap();
            let items: Vec<_> = served.body.collect().await;
            items.iter().any(Result::is_err)
        }));
    }
    for client in clients {
        assert!(client.await.unwrap(), "every client sees the failure");
    }
    assert_eq!(forge.downloads(), 1);
    assert!(repo.find_cache_entry(&digest).await.unwrap().is_none());
}

/// A download the digest does not vouch for: everything but the last
/// byte of a body reaching the end of the file, then an error; a range
/// before the end does not wait for the whole file.
#[actix_web::test]
async fn an_unverified_download_never_completes_a_file() {
    let forged = "f".repeat(64);
    let repo = repo_with(&forged).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let cache = common::test_cache(&repo, forge.clone());
    let asset = stored(&repo, &forged).await;

    for range in [0..25_000, 24_000..25_000] {
        let served = cache
            .serve_range(&origin(), &asset, range.clone())
            .await
            .unwrap();
        let items: Vec<_> = served.body.collect().await;
        let (last, bytes) = items.split_last().unwrap();
        assert!(last.is_err(), "{range:?} ends on an error");
        let received: usize = bytes.iter().map(|c| c.as_ref().unwrap().len()).sum();
        assert_eq!(
            received,
            range.end as usize - range.start as usize - 1,
            "{range:?}"
        );
    }
    // A probe of the first byte, on a slow download.
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(100));
    let served = cache.serve_range(&origin(), &asset, 0..1).await.unwrap();
    let probe = tokio::time::timeout(Duration::from_millis(500), served.body.collect::<Vec<_>>())
        .await
        .expect("not waiting for the whole file");
    assert_eq!(probe.len(), 1);
    assert_eq!(probe[0].as_ref().unwrap().as_ref(), &package()[..1]);
    assert!(repo.find_cache_entry(&forged).await.unwrap().is_none());
}

/// Another source claiming the same digest: a request never joins its
/// download in flight, whose bytes are not verified yet, nor waits for it.
#[actix_web::test]
async fn a_request_never_follows_nor_waits_for_another_source_s_download() {
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    let mut forged = package();
    forged[10] ^= 0xff;
    forge.serve(OTHER, forged);
    forge.serve(URL, package());
    // The other source's forge never answers.
    forge
        .open_delay
        .lock()
        .unwrap()
        .insert(OTHER.into(), Duration::from_secs(3600));
    let cache = Arc::new(common::test_cache(&repo, forge.clone()));
    let asset = stored(&repo, &digest).await;
    let theirs = shelf_core::release::Asset {
        download_url: OTHER.into(),
        ..asset.clone()
    };
    let attacker = shelf_forge::SourceOrigin::new(Default::default(), "a", "b");

    let stuck = {
        let cache = cache.clone();
        tokio::spawn(async move { cache.serve(&attacker, &theirs).await.map(|_| ()) })
    };
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(cache.downloads_in_flight(), 1);
    for range in [0..100, 0..25_000] {
        let served = tokio::time::timeout(
            Duration::from_secs(5),
            cache.serve_range(&origin(), &asset, range.clone()),
        )
        .await
        .expect("not waiting for the other download")
        .unwrap();
        let bytes: Vec<u8> = served
            .body
            .map(|c| c.unwrap().to_vec())
            .collect::<Vec<_>>()
            .await
            .concat();
        assert_eq!(bytes, package()[range.start as usize..range.end as usize]);
    }
    let entry = wait_for_entry(&repo, &digest).await;
    assert_eq!(entry.size, 25_000);
    stuck.abort();
}

/// A request going away while its download is being opened: the download
/// goes on, for the requests that joined it.
#[actix_web::test]
async fn an_abandoned_request_leaves_the_download_to_the_others() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    forge
        .open_delay
        .lock()
        .unwrap()
        .insert(URL.into(), Duration::from_millis(300));
    let cache = Arc::new(common::test_cache(&repo, forge.clone()));
    let asset = stored(&repo, &digest).await;

    let joined = {
        let (cache, asset) = (cache.clone(), asset.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let served = cache.serve(&origin(), &asset).await.unwrap();
            let body: Vec<_> = served.body.map(|c| c.unwrap()).collect().await;
            body.concat()
        })
    };
    let abandoned =
        tokio::time::timeout(Duration::from_millis(50), cache.serve(&origin(), &asset)).await;
    assert!(abandoned.is_err(), "still opening");
    assert_eq!(joined.await.unwrap(), package());
    assert_eq!(forge.downloads(), 1, "one download for both");
    wait_for_entry(&repo, &digest).await;
}

/// Two origins downloading the same bytes: the first verified copy is
/// cached, and stays.
#[actix_web::test]
async fn concurrent_copies_of_a_file_cache_one() {
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    forge.serve(OTHER, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(2));
    let store = shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap();
    let cache = Arc::new(common::cache_over(
        store.clone(),
        forge.clone(),
        Arc::new(repo.clone()),
    ));
    let asset = stored(&repo, &digest).await;
    let theirs = shelf_core::release::Asset {
        download_url: OTHER.into(),
        ..asset.clone()
    };
    let (ours, other) = (
        origin(),
        shelf_forge::SourceOrigin::new(Default::default(), "a", "b"),
    );
    let (a, b) = tokio::join!(cache.serve(&ours, &asset), cache.serve(&other, &theirs));
    for served in [a.unwrap(), b.unwrap()] {
        let body: Vec<_> = served.body.map(|c| c.unwrap()).collect().await;
        assert_eq!(body.concat(), package());
    }
    let entry = wait_for_entry(&repo, &digest).await;
    for _ in 0..100 {
        if cache.downloads_in_flight() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(cache.downloads_in_flight(), 0);
    assert_eq!(
        repo.find_cache_entry(&digest)
            .await
            .unwrap()
            .unwrap()
            .storage_key,
        entry.storage_key
    );
    assert_eq!(store.size(&entry.storage_key).await.unwrap(), Some(25_000));
    assert_eq!(forge.downloads(), 2);
    assert_eq!(
        blobs(&store).await,
        [entry.storage_key],
        "the other one removed"
    );
}

/// Another source claiming the digest of a file cached for a private one:
/// the cache never serves it the file, which it downloads from its own
/// upstream. Once it verified the same bytes itself, it shares the blob.
#[actix_web::test]
async fn a_cached_file_is_served_only_through_the_origins_that_verified_it() {
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let mut forged = package();
    forged[10] ^= 0xff;
    forge.serve(OTHER, forged.clone());
    let store = shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap();
    let cache = common::cache_over(store.clone(), forge.clone(), Arc::new(repo.clone()));
    let asset = stored(&repo, &digest).await;
    let theirs = shelf_core::release::Asset {
        download_url: OTHER.into(),
        ..asset.clone()
    };
    // A watched source listing the same digest.
    let claiming = add_source(&repo, "a", "b", OTHER, &digest, false).await;
    let other = shelf_forge::SourceOrigin::from(&claiming);
    let body = |served: shelf_http::cache::Served| async move {
        let items: Vec<_> = served.body.collect().await;
        let ok = items.iter().all(Result::is_ok);
        let bytes: Vec<u8> = items
            .into_iter()
            .filter_map(Result::ok)
            .flat_map(|c| c.to_vec())
            .collect();
        (bytes, ok)
    };

    let (bytes, ok) = body(cache.serve(&origin(), &asset).await.unwrap()).await;
    assert!(ok);
    assert_eq!(bytes, package());
    let entry = wait_for_entry(&repo, &digest).await;
    assert_eq!(forge.downloads(), 1);
    assert!(cache.cached_at(&origin(), &asset).await.unwrap().is_some());
    assert!(cache.cached_at(&other, &theirs).await.unwrap().is_none());

    // Its own upstream does not give these bytes: never the cached ones.
    let served = cache.serve(&other, &theirs).await.unwrap();
    assert!(!served.hit);
    let (bytes, ok) = body(served).await;
    assert!(!ok, "unverified");
    assert_ne!(bytes, package()[..bytes.len()]);
    assert_eq!(forge.downloads(), 2);
    assert!(cache.cached_at(&other, &theirs).await.unwrap().is_none());

    // It does now: verified by its own download, then served from the cache,
    // dated from that download.
    forge.serve(OTHER, package());
    let before = Utc::now() - chrono::Duration::seconds(1);
    let served = cache.serve(&other, &theirs).await.unwrap();
    assert!(!served.hit);
    let (bytes, ok) = body(served).await;
    assert!(ok);
    assert_eq!(bytes, package());
    assert_eq!(forge.downloads(), 3);
    let mut proven = None;
    for _ in 0..100 {
        proven = cache.cached_at(&other, &theirs).await.unwrap();
        if proven.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let proven = proven.unwrap();
    assert!(proven >= before, "{proven} {before}");
    assert!(proven > entry.created_at);
    let served = cache.serve(&other, &theirs).await.unwrap();
    assert!(served.hit);
    assert_eq!(served.cached_at, Some(proven));
    assert_eq!(body(served).await, (package(), true));
    assert_eq!(forge.downloads(), 3);
    for _ in 0..100 {
        if blobs(&store).await.len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(blobs(&store).await, [entry.storage_key], "one blob, shared");
}

/// A download in flight for one source is never joined by another source
/// claiming the same digest: it downloads from its own upstream.
#[actix_web::test]
async fn another_source_never_joins_a_download_in_flight() {
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let mut forged = package();
    forged[10] ^= 0xff;
    forge.serve(OTHER, forged.clone());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(5));
    let cache = Arc::new(common::test_cache(&repo, forge.clone()));
    let asset = stored(&repo, &digest).await;
    let theirs = shelf_core::release::Asset {
        download_url: OTHER.into(),
        ..asset.clone()
    };
    let other = shelf_forge::SourceOrigin::new(Default::default(), "a", "b");

    let ours = cache.serve(&origin(), &asset).await.unwrap();
    assert_eq!(cache.downloads_in_flight(), 1);
    let served = cache.serve(&other, &theirs).await.unwrap();
    assert!(!served.hit);
    assert_eq!(cache.downloads_in_flight(), 2, "its own download");
    assert_eq!(cache.counters().joined, 0);
    let items: Vec<_> = served.body.collect().await;
    assert!(items.last().unwrap().is_err(), "unverified");
    let bytes: Vec<u8> = items
        .into_iter()
        .filter_map(Result::ok)
        .flat_map(|c| c.to_vec())
        .collect();
    assert_eq!(bytes, forged[..bytes.len()]);
    let ours: Vec<_> = ours.body.map(|c| c.unwrap()).collect().await;
    assert_eq!(ours.concat(), package());
    assert_eq!(forge.downloads(), 2);
}

/// A blob stays while any source still proves it, and goes with the last
/// proof; a file no source proves is evicted whatever the limits.
#[actix_web::test]
async fn eviction_keeps_a_file_while_a_source_still_proves_it() {
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let other_source = repo
        .create_source(
            github.id,
            SourceInput {
                owner: "a".into(),
                repo: "b".into(),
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
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    forge.serve(OTHER, package());
    let store = shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap();
    let cache = common::cache_over(store.clone(), forge.clone(), Arc::new(repo.clone()));
    let asset = stored(&repo, &digest).await;
    let theirs = shelf_core::release::Asset {
        download_url: OTHER.into(),
        ..asset.clone()
    };
    let ours = shelf_forge::SourceOrigin::new(github.id, "o", "r");
    let other = shelf_forge::SourceOrigin::new(github.id, "a", "b");
    for (o, a) in [(&ours, &asset), (&other, &theirs)] {
        let _: Vec<_> = cache.serve(o, a).await.unwrap().body.collect().await;
        for _ in 0..100 {
            if cache.cached_at(o, a).await.unwrap().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    let entry = repo.find_cache_entry(&digest).await.unwrap().unwrap();
    assert_eq!(
        repo.list_cache_proofs(std::slice::from_ref(&digest))
            .await
            .unwrap()
            .len(),
        2
    );
    let unlimited = shelf_core::cache::CachePolicy::default();

    let first = repo
        .list_sources()
        .await
        .unwrap()
        .into_iter()
        .find(|s| s.repo == "r")
        .unwrap();
    repo.delete_source(first.id).await.unwrap();
    assert_eq!(cache.evict(&unlimited, Utc::now()).await.unwrap(), (0, 0));
    assert_eq!(store.size(&entry.storage_key).await.unwrap(), Some(25_000));
    assert!(cache.cached_at(&ours, &asset).await.unwrap().is_none());
    let served = cache.serve(&other, &theirs).await.unwrap();
    assert!(served.hit);

    repo.delete_source(other_source.id).await.unwrap();
    assert_eq!(
        cache.evict(&unlimited, Utc::now()).await.unwrap(),
        (1, 25_000)
    );
    assert!(repo.find_cache_entry(&digest).await.unwrap().is_none());
    assert_eq!(store.size(&entry.storage_key).await.unwrap(), None);
}

async fn blobs(store: &shelf_storage::BlobStore) -> Vec<String> {
    let mut keys: Vec<_> = store
        .list("packages/")
        .await
        .unwrap()
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    keys.sort();
    keys
}

/// A download that fails verification leaves no blob behind.
#[actix_web::test]
async fn a_corrupt_download_leaves_no_blob() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    let mut corrupt = package();
    corrupt[1234] ^= 0xff;
    forge.serve(URL, corrupt);
    let store = shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap();
    let cache = common::cache_over(store.clone(), forge.clone(), Arc::new(repo.clone()));
    let asset = stored(&repo, &digest).await;
    let items: Vec<_> = cache
        .serve(&origin(), &asset)
        .await
        .unwrap()
        .body
        .collect()
        .await;
    assert!(items.iter().any(Result::is_err));
    for _ in 0..100 {
        if cache.downloads_in_flight() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(blobs(&store).await.is_empty());
}

fn fs_store() -> (shelf_storage::BlobStore, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("forgeshelf-sweep-{}", uuid::Uuid::now_v7()));
    let store =
        shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Fs { root: root.clone() })
            .unwrap();
    (store, root)
}

/// Whether file modes are enforced here: not for root (CAP_DAC_OVERRIDE),
/// where the tests refusing writes through them have nothing to test.
fn modes_enforced() -> bool {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("forgeshelf-modes-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let refused = std::fs::File::create(dir.join("probe")).is_err();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    if !refused {
        eprintln!("skipped: file modes are not enforced for this user (root?)");
    }
    refused
}

async fn write(store: &shelf_storage::BlobStore, key: &str) {
    let mut writer = store.writer(key).await.unwrap();
    writer
        .write(bytes::Bytes::from_static(b"partial"))
        .await
        .unwrap();
    writer.finish().await.unwrap();
}

/// Blobs of downloads cut short by a restart: deleted by the janitor's
/// sweep, unlike the cached file and the blob of a download in flight.
#[actix_web::test]
async fn unfinished_downloads_are_swept() {
    const SLOW: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let (store, root) = fs_store();
    let cache = Arc::new(common::cache_over(
        store.clone(),
        forge.clone(),
        Arc::new(repo.clone()),
    ));
    let asset = stored(&repo, &digest).await;
    let _: Vec<_> = cache
        .serve(&origin(), &asset)
        .await
        .unwrap()
        .body
        .collect()
        .await;
    let entry = wait_for_entry(&repo, &digest).await;
    let stray = format!("packages/{}/{digest}-cut-short", &digest[..2]);
    write(&store, &stray).await;
    // Another origin's copy, slowly downloading.
    forge.serve(SLOW, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(20));
    repo.delete_cache_entry(&digest, &entry.storage_key)
        .await
        .unwrap();
    let theirs = shelf_core::release::Asset {
        download_url: SLOW.into(),
        ..asset.clone()
    };
    let other = shelf_forge::SourceOrigin::new(Default::default(), "a", "b");
    let served = cache.serve(&other, &theirs).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let removed = cache
        .sweep(Utc::now() + chrono::Duration::seconds(5))
        .await
        .unwrap();
    let body: Vec<_> = served.body.map(|c| c.unwrap()).collect().await;
    assert_eq!(body.concat(), package());
    let fresh = wait_for_entry(&repo, &digest).await;
    let left = blobs(&store).await;
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(removed, 2, "the stray and the uncommitted copy");
    assert_eq!(
        left,
        [fresh.storage_key],
        "the download in flight kept its blob"
    );
}

/// A store that does not date its blobs: nothing is swept.
#[actix_web::test]
async fn undated_blobs_are_not_swept() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let store = shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap();
    let cache = common::cache_over(
        store.clone(),
        Arc::new(common::FileForge::default()),
        Arc::new(repo.clone()),
    );
    let stray = format!("packages/{}/{digest}-cut-short", &digest[..2]);
    write(&store, &stray).await;
    let dated = store
        .list("packages/")
        .await
        .unwrap()
        .iter()
        .any(|(_, modified)| modified.is_some());
    let removed = cache
        .sweep(Utc::now() + chrono::Duration::seconds(5))
        .await
        .unwrap();
    assert_eq!(removed, u64::from(dated));
}

/// A blob written after the cut-off may be a download in flight in
/// another process sharing the store: kept.
#[actix_web::test]
async fn young_blobs_are_not_swept() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let root = std::env::temp_dir().join(format!("forgeshelf-sweep-{}", uuid::Uuid::now_v7()));
    let store =
        shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Fs { root: root.clone() })
            .unwrap();
    let cache = common::cache_over(
        store.clone(),
        Arc::new(common::FileForge::default()),
        Arc::new(repo.clone()),
    );
    let stray = format!("packages/{}/{digest}-elsewhere", &digest[..2]);
    let mut writer = store.writer(&stray).await.unwrap();
    writer
        .write(bytes::Bytes::from_static(b"partial"))
        .await
        .unwrap();
    writer.finish().await.unwrap();
    let young = cache.sweep(Utc::now() - chrono::Duration::hours(1)).await;
    let old = cache.sweep(Utc::now() + chrono::Duration::seconds(5)).await;
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(young.unwrap(), 0);
    assert_eq!(old.unwrap(), 1);
}

/// A download that cannot start fails every request waiting for it, with
/// the forge's reason.
#[actix_web::test]
async fn every_request_waiting_on_a_failed_download_fails() {
    for (served, size) in [(None, 25_000), (Some(package()[..20_000].to_vec()), 25_000)] {
        let digest = sha(&package());
        let repo = repo_with(&digest).await;
        let forge = Arc::new(common::FileForge::default());
        if let Some(bytes) = served {
            forge.serve(URL, bytes);
        }
        forge
            .open_delay
            .lock()
            .unwrap()
            .insert(URL.into(), Duration::from_millis(100));
        let cache = Arc::new(common::test_cache(&repo, forge.clone()));
        let asset = stored(&repo, &digest).await;
        assert_eq!(asset.size, size);
        let waiters: Vec<_> = (0..3)
            .map(|_| {
                let (cache, asset) = (cache.clone(), asset.clone());
                tokio::spawn(async move { cache.serve(&origin(), &asset).await.err() })
            })
            .collect();
        for waiter in waiters {
            let err = waiter.await.unwrap().expect("an error");
            assert!(
                matches!(
                    err,
                    shelf_http::cache::CacheError::Forge(shelf_forge::ForgeError::NotFound)
                        | shelf_http::cache::CacheError::Size { .. }
                ),
                "{err}"
            );
        }
        assert_eq!(forge.downloads(), 1);
        assert_eq!(cache.downloads_in_flight(), 0);
    }
}

/// A download whose task panics is forgotten: the next request starts
/// another one instead of joining it.
#[actix_web::test]
async fn a_download_whose_task_panics_is_forgotten() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    forge.broken.lock().unwrap().insert(URL.into());
    let cache = common::test_cache(&repo, forge.clone());
    let asset = stored(&repo, &digest).await;
    assert!(matches!(
        cache.serve(&origin(), &asset).await.err(),
        Some(shelf_http::cache::CacheError::Internal(_))
    ));
    assert_eq!(cache.downloads_in_flight(), 0);

    forge.broken.lock().unwrap().clear();
    let served = cache.serve(&origin(), &asset).await.unwrap();
    let body: Vec<_> = served.body.map(|c| c.unwrap()).collect().await;
    assert_eq!(body.concat(), package());
    assert_eq!(forge.downloads(), 2);
}

/// A store refusing writes only stops the caching: the client still gets
/// the file, from the spool, and nothing is recorded.
#[actix_web::test]
async fn a_store_refusing_writes_still_serves_the_file() {
    use std::os::unix::fs::PermissionsExt;
    if !modes_enforced() {
        return;
    }
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let (store, root) = fs_store();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555)).unwrap();
    let cache = common::cache_over(store, forge.clone(), Arc::new(repo.clone()));
    let app = common::app_with(repo.clone(), None, cache).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri(&pool(&digest)).to_request(),
    )
    .await;
    let status = resp.status();
    let body = test::read_body(resp).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(status, 200);
    assert_eq!(body.to_vec(), package());
    assert!(repo.find_cache_entry(&digest).await.unwrap().is_none());
}

/// A source whose verified copy the store refuses: it shares the copy
/// already cached instead of downloading the file at every request.
#[actix_web::test]
async fn a_verified_copy_the_store_refuses_still_proves_the_cached_one() {
    use std::os::unix::fs::PermissionsExt;
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    if !modes_enforced() {
        return;
    }
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    forge.serve(OTHER, package());
    let (store, root) = fs_store();
    let cache = common::cache_over(store, forge.clone(), Arc::new(repo.clone()));
    let asset = stored(&repo, &digest).await;
    let theirs = shelf_core::release::Asset {
        download_url: OTHER.into(),
        ..asset.clone()
    };
    let other = shelf_forge::SourceOrigin::new(Default::default(), "a", "b");
    let _: Vec<_> = cache
        .serve(&origin(), &asset)
        .await
        .unwrap()
        .body
        .collect()
        .await;
    wait_for_entry(&repo, &digest).await;

    let dirs: Vec<_> = walkdirs(&root);
    for dir in &dirs {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    }
    let body: Vec<_> = cache
        .serve(&other, &theirs)
        .await
        .unwrap()
        .body
        .collect()
        .await;
    let mut proven = false;
    for _ in 0..100 {
        if cache.cached_at(&other, &theirs).await.unwrap().is_some() {
            proven = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let again = cache.serve(&other, &theirs).await.map(|s| s.hit);
    for dir in &dirs {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(body.iter().all(Result::is_ok), "verified");
    assert!(proven);
    assert!(again.unwrap(), "served from the cache");
    assert_eq!(forge.downloads(), 2);
}

/// `root` and every directory below it.
fn walkdirs(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut dirs = vec![root.to_owned()];
    let mut i = 0;
    while i < dirs.len() {
        for entry in std::fs::read_dir(&dirs[i]).unwrap().flatten() {
            if entry.file_type().unwrap().is_dir() {
                dirs.push(entry.path());
            }
        }
        i += 1;
    }
    dirs
}

/// An S3 endpoint accepting connections and never answering.
async fn silent_s3_config() -> (shelf_storage::StorageConfig, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    let config = shelf_storage::StorageConfig::S3 {
        bucket: "cache".into(),
        region: Some("us-east-1".into()),
        endpoint: Some(format!("http://127.0.0.1:{port}")),
        prefix: "forgeshelf".into(),
        access_key_id: Some("key".into()),
        secret_access_key: Some("secret".into()),
    };
    (config, server)
}

async fn silent_s3() -> (shelf_storage::BlobStore, tokio::task::JoinHandle<()>) {
    let (config, server) = silent_s3_config().await;
    (shelf_storage::BlobStore::open(&config).unwrap(), server)
}

/// A silent store its circuit breaker cut off, for an hour.
async fn cut_off_s3() -> (shelf_storage::BlobStore, tokio::task::JoinHandle<()>) {
    let (config, server) = silent_s3_config().await;
    let store = shelf_storage::BlobStore::open_with(
        &config,
        Duration::from_millis(200),
        1,
        Duration::from_secs(3600),
    )
    .unwrap();
    assert!(store.size("k").await.is_err());
    assert!(store.cut_off().is_some());
    (store, server)
}

#[actix_web::test]
async fn a_miss_while_the_store_is_cut_off_asks_to_retry_later() {
    let (store, server) = cut_off_s3().await;
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let cache = common::cache_over(store, forge.clone(), Arc::new(repo.clone()));
    let app = common::app_with(repo.clone(), None, cache).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri(&pool(&digest)).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 503);
    let retry: u64 = resp
        .headers()
        .get("retry-after")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((3500..=3600).contains(&retry), "{retry}");
    assert_eq!(forge.downloads(), 0, "the forge is not asked");
    server.abort();
}

#[actix_web::test]
async fn a_built_package_while_the_store_is_cut_off_asks_to_retry_later() {
    let (store, server) = cut_off_s3().await;
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    let cache = common::cache_over(store, forge.clone(), Arc::new(repo.clone()));
    let asset = shelf_core::release::Asset {
        id: uuid::Uuid::now_v7(),
        forge_asset_id: shelf_core::recipe::built_asset_id(1, PackageFormat::Deb, "amd64", &digest),
        name: "tool_1.0-1_amd64.deb".into(),
        size: 1,
        sha256: digest.clone(),
        sha256_claimed: false,
        download_url: format!(
            "{}{}",
            shelf_core::recipe::BUILT_PREFIX,
            shelf_storage::built_key(&digest)
        ),
        content_type: None,
        format: PackageFormat::Deb,
    };
    assert!(asset.built_storage_key().is_some());
    match cache.serve(&origin(), &asset).await {
        Err(shelf_http::cache::CacheError::Storage(e)) => assert!(e.retry_after().is_some()),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("served from a store cut off"),
    }
    assert_eq!(forge.downloads(), 0);
    server.abort();
}

async fn settled(cache: &shelf_http::cache::PackageCache) {
    for _ in 0..100 {
        if cache.downloads_in_flight() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("a download is still in flight");
}

/// A store that never answers holds neither the clients nor the next
/// requests: a download that fails verification ends at once, one that
/// passes is served without being cached.
#[actix_web::test]
async fn a_silent_store_never_holds_a_download() {
    let (store, server) = silent_s3().await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    for (digest, verified) in [("f".repeat(64), false), (sha(&package()), true)] {
        let repo = repo_with(&digest).await;
        let cache = common::cache_over(store.clone(), forge.clone(), Arc::new(repo.clone()))
            .with_store_timeout(Duration::from_millis(300));
        let asset = stored(&repo, &digest).await;
        for _ in 0..2 {
            let items: Vec<_> = tokio::time::timeout(Duration::from_secs(10), async {
                match cache.serve(&origin(), &asset).await {
                    Ok(served) => served.body.collect::<Vec<_>>().await,
                    Err(e) => vec![Err(std::io::Error::other(e.to_string()))],
                }
            })
            .await
            .expect("not held by the store");
            if verified {
                let body: Vec<u8> = items.into_iter().flat_map(|c| c.unwrap()).collect();
                assert_eq!(body, package());
            } else {
                assert!(items.iter().any(Result::is_err));
            }
            settled(&cache).await;
        }
        assert!(repo.find_cache_entry(&digest).await.unwrap().is_none());
    }
    assert_eq!(forge.downloads(), 4, "each request downloads anew");
    server.abort();
}

#[actix_web::test]
async fn a_download_of_another_size_is_refused_before_any_byte() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package()[..20_000].to_vec());
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri(&pool(&digest)).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 502);
    assert_eq!(forge.downloads(), 1);
    assert!(repo.find_cache_entry(&digest).await.unwrap().is_none());
    // Not asked again for a while: 503 with Retry-After meanwhile.
    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri(&pool(&digest)).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 503);
    assert!(resp.headers().get("retry-after").is_some());
    assert_eq!(forge.downloads(), 1);
}

#[actix_web::test]
async fn head_requests_never_download() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::default()
            .method(Method::HEAD)
            .uri(&pool(&digest))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers().get("content-length").unwrap(), "25000");
    assert_eq!(forge.downloads(), 0);
}

#[actix_web::test]
async fn a_file_gone_from_the_forge_is_a_bad_gateway() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let app = common::app(repo).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri(&pool(&digest)).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 502);
}

#[actix_web::test]
async fn ranges_conditional_requests_and_validators() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;
    let etag = format!("\"{digest}\"");
    let get = |headers: &[(&str, &str)]| {
        let mut req = test::TestRequest::get().uri(&pool(&digest));
        for (k, v) in headers {
            req = req.insert_header((*k, *v));
        }
        req.to_request()
    };

    // A range on a miss: cut from the download, which still caches the file.
    let resp = test::call_service(&app, get(&[("range", "bytes=100-199")])).await;
    assert_eq!(resp.status(), 206);
    assert_eq!(
        resp.headers().get("content-range").unwrap(),
        "bytes 100-199/25000"
    );
    assert_eq!(resp.headers().get("content-length").unwrap(), "100");
    assert_eq!(test::read_body(resp).await.to_vec(), package()[100..200]);
    wait_for_entry(&repo, &digest).await;

    // A range on a hit, with Last-Modified and the ETag.
    let resp = test::call_service(&app, get(&[("range", "bytes=-10")])).await;
    assert_eq!(resp.status(), 206);
    assert_eq!(resp.headers().get("x-cache").unwrap(), "HIT");
    assert_eq!(resp.headers().get("etag").unwrap(), etag.as_str());
    assert!(resp.headers().contains_key("last-modified"));
    assert_eq!(resp.headers().get("accept-ranges").unwrap(), "bytes");
    assert_eq!(test::read_body(resp).await.to_vec(), package()[24_990..]);

    // A stale If-Range: the whole file.
    let resp = test::call_service(
        &app,
        get(&[("range", "bytes=0-9"), ("if-range", "\"other\"")]),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(test::read_body(resp).await.len(), 25_000);

    // Matching validator: nothing to send.
    let resp = test::call_service(&app, get(&[("if-none-match", etag.as_str())])).await;
    assert_eq!(resp.status(), 304);

    // Past the end.
    let resp = test::call_service(&app, get(&[("range", "bytes=30000-")])).await;
    assert_eq!(resp.status(), 416);
    assert_eq!(
        resp.headers().get("content-range").unwrap(),
        "bytes */25000"
    );
    assert_eq!(forge.downloads(), 1);
}

/// Another origin's download of the same bytes, however slow, never
/// keeps a cached file from being evicted.
#[actix_web::test]
async fn a_download_in_flight_does_not_hold_back_eviction() {
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    forge.serve(OTHER, package());
    forge
        .open_delay
        .lock()
        .unwrap()
        .insert(OTHER.into(), Duration::from_secs(3600));
    let cache = Arc::new(common::test_cache(&repo, forge.clone()));
    let asset = stored(&repo, &digest).await;
    let theirs = shelf_core::release::Asset {
        download_url: OTHER.into(),
        ..asset.clone()
    };
    let stuck = {
        let cache = cache.clone();
        tokio::spawn(async move {
            let other = shelf_forge::SourceOrigin::new(Default::default(), "a", "b");
            cache.serve(&other, &theirs).await.map(|_| ())
        })
    };
    tokio::time::sleep(Duration::from_millis(30)).await;
    let _: Vec<_> = cache
        .serve(&origin(), &asset)
        .await
        .unwrap()
        .body
        .collect()
        .await;
    wait_for_entry(&repo, &digest).await;
    for _ in 0..100 {
        if cache.downloads_in_flight() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        cache.downloads_in_flight(),
        1,
        "the other one, still opening"
    );
    let tight = shelf_core::cache::CachePolicy {
        max_bytes: Some(10_000),
        max_idle: None,
    };
    assert_eq!(cache.evict(&tight, Utc::now()).await.unwrap(), (1, 25_000));
    assert!(repo.find_cache_entry(&digest).await.unwrap().is_none());
    stuck.abort();
}

/// A store that can neither list nor delete (an S3 policy without those
/// rights): the janitor's round still evicts from the index and goes on.
#[actix_web::test]
async fn the_janitor_goes_on_when_the_store_refuses() {
    use std::os::unix::fs::PermissionsExt;
    if !modes_enforced() {
        return;
    }
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let (store, root) = fs_store();
    let cache = Arc::new(common::cache_over(
        store,
        forge.clone(),
        Arc::new(repo.clone()),
    ));
    let asset = stored(&repo, &digest).await;
    let _: Vec<_> = cache
        .serve(&origin(), &asset)
        .await
        .unwrap()
        .body
        .collect()
        .await;
    let entry = wait_for_entry(&repo, &digest).await;
    let blob_dir = root.join(std::path::Path::new(&entry.storage_key).parent().unwrap());
    for dir in [&blob_dir, &root] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    let janitor = shelf_http::janitor::Janitor::new(
        cache.clone(),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        shelf_core::cache::CachePolicy {
            max_bytes: Some(10_000),
            max_idle: None,
        },
    );
    let summary = janitor.run(Utc::now()).await;
    for dir in [&root, &blob_dir] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let left = root.join(&entry.storage_key).exists();
    let _ = std::fs::remove_dir_all(&root);
    let summary = summary.unwrap();
    // A blob the store kept still takes its room: not counted.
    assert!(left, "the store refused the delete");
    assert_eq!((summary.evicted_files, summary.orphans), (0, 0));
    assert!(repo.find_cache_entry(&digest).await.unwrap().is_none());
}

#[actix_web::test]
async fn the_janitor_evicts_least_recently_used_files_and_prunes_snapshots() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let cache = Arc::new(common::test_cache(&repo, forge.clone()));
    let asset = stored(&repo, &digest).await;
    // The source's own origin: the janitor forgets those no source watches.
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let origin = || shelf_forge::SourceOrigin::new(github.id, "o", "r");
    let _: Vec<_> = cache
        .serve(&origin(), &asset)
        .await
        .unwrap()
        .body
        .collect()
        .await;
    wait_for_entry(&repo, &digest).await;

    // Within limits: kept.
    let roomy = shelf_core::cache::CachePolicy {
        max_bytes: Some(1 << 20),
        max_idle: None,
    };
    let janitor = shelf_http::janitor::Janitor::new(
        cache.clone(),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        roomy,
    );
    assert_eq!(janitor.run(Utc::now()).await.unwrap().evicted_files, 0);

    // Over the size limit: evicted, then downloaded again on request.
    let tight = shelf_core::cache::CachePolicy {
        max_bytes: Some(10_000),
        max_idle: None,
    };
    let janitor = shelf_http::janitor::Janitor::new(
        cache.clone(),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        tight,
    );
    let summary = janitor.run(Utc::now()).await.unwrap();
    assert_eq!((summary.evicted_files, summary.evicted_bytes), (1, 25_000));
    assert!(repo.find_cache_entry(&digest).await.unwrap().is_none());
    let served = cache.serve(&origin(), &asset).await.unwrap();
    assert!(!served.hit);
    let _: Vec<_> = served.body.collect().await;
    assert_eq!(forge.downloads(), 2);
}

#[actix_web::test]
async fn an_unreadable_index_is_a_janitor_warning() {
    use shelf_core::model::{Channel, ShelfFormat};
    use shelf_core::repository::{ShelfRepository, SnapshotRepository};
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let cache = Arc::new(common::test_cache(
        &repo,
        Arc::new(common::FileForge::default()),
    ));
    let default = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    repo.publish_snapshot(shelf_core::snapshot::NewSnapshot {
        valid_until: None,
        shelf_id: default.id,
        channel: Channel::Stable,
        fingerprint: "f".into(),
        packages: 1,
        files: vec![("repodata/x-primary.xml.gz".into(), b"not gzip".to_vec())],
    })
    .await
    .unwrap();
    // A release gone from the forge: only the index could tell whether
    // its asset is still listed.
    let source = repo.list_sources().await.unwrap()[0].id;
    repo.sync_releases(source, Vec::new()).await.unwrap();
    let janitor = shelf_http::janitor::Janitor::new(
        cache,
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        Arc::new(repo.clone()),
        shelf_core::cache::CachePolicy {
            max_bytes: None,
            max_idle: None,
        },
    );
    let after_grace =
        Utc::now() + chrono::Duration::hours(shelf_http::janitor::REMOVED_GRACE_HOURS + 1);
    let summary = janitor.run(after_grace).await.unwrap();
    assert_eq!((summary.built, summary.removed_assets), (0, 0));
    stored(&repo, &digest).await;
    assert_eq!(summary.warnings.len(), 1, "{:?}", summary.warnings);
    assert!(
        summary.warnings[0].contains("repodata/x-primary.xml.gz"),
        "{}",
        summary.warnings[0]
    );
}

#[actix_web::test]
async fn statistics_show_usage_hit_rate_and_packages() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let admin =
        common::token(&common::create_user(&repo, "admin", shelf_core::model::Role::Admin).await);
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge)).await;
    let stats = || {
        test::TestRequest::get()
            .uri("/api/v1/cache")
            .insert_header(("Authorization", format!("Bearer {admin}")))
            .to_request()
    };

    let empty: serde_json::Value =
        test::read_body_json(test::call_service(&app, stats()).await).await;
    assert_eq!(empty["files"], 0);
    assert!(empty["sinceStart"]["hitRate"].is_null());
    assert_eq!(empty["maxBytes"], 1 << 30);
    assert_eq!(empty["maxIdleDays"], 90);

    // One download, then three hits.
    let body = test::read_body(
        test::call_service(
            &app,
            test::TestRequest::get().uri(&pool(&digest)).to_request(),
        )
        .await,
    )
    .await;
    assert_eq!(body.len(), 25_000);
    wait_for_entry(&repo, &digest).await;
    for _ in 0..3 {
        test::read_body(
            test::call_service(
                &app,
                test::TestRequest::get().uri(&pool(&digest)).to_request(),
            )
            .await,
        )
        .await;
    }
    let stats: serde_json::Value =
        test::read_body_json(test::call_service(&app, stats()).await).await;
    assert_eq!(
        (stats["files"].as_u64(), stats["bytes"].as_u64()),
        (Some(1), Some(25_000))
    );
    assert_eq!(stats["sinceStart"]["hits"], 3);
    assert_eq!(stats["sinceStart"]["downloads"], 1);
    assert_eq!(stats["sinceStart"]["hitRate"], 0.75);
    let pkg = &stats["packages"][0];
    assert_eq!(pkg["name"], "tool_1_amd64.deb");
    assert_eq!(pkg["source"]["owner"], "o");
    assert_eq!(pkg["hits"], 3);
}

#[actix_web::test]
async fn a_shelf_serves_only_the_files_of_its_own_sources() {
    use shelf_core::model::{ShelfFormat, Visibility};
    use shelf_core::repository::ShelfRepository;
    use shelf_core::shelf::ShelfInput;
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let source = repo.list_sources().await.unwrap()[0].id;
    // The default apt shelf leaves the source out; a team shelf has it.
    let default = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let input = |source_ids: Vec<uuid::Uuid>| ShelfInput {
        name: "x".into(),
        visibility: Visibility::Public,
        auto_include: false,
        source_ids,
    };
    repo.update_shelf(default.id, input(vec![])).await.unwrap();
    repo.create_shelf(ShelfFormat::Apt, "team", input(vec![source]))
        .await
        .unwrap();
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri(&pool(&digest)).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 404, "not a file of the default shelf");
    assert_eq!(forge.downloads(), 0);
    let team = format!(
        "/s/team/apt/pool/{}/{digest}/tool_1_amd64.deb",
        &digest[..2]
    );
    let resp = test::call_service(&app, test::TestRequest::get().uri(&team).to_request()).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(test::read_body(resp).await.to_vec(), package());
}

/// Another source `owner/name` with one .deb asset of `package()`'s size,
/// the given hash and download URL.
async fn add_source(
    repo: &SeaOrmRepository,
    owner: &str,
    name: &str,
    url: &str,
    sha256: &str,
    private: bool,
) -> shelf_core::source::Source {
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let source = repo
        .create_source(
            github.id,
            SourceInput {
                owner: owner.into(),
                repo: name.into(),
                enabled: true,
                private,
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
    repo.sync_releases(
        source.id,
        vec![ReleaseData {
            forge_release_id: "1".into(),
            tag: "v1".into(),
            name: None,
            prerelease: false,
            published_at: Utc::now(),
            assets: vec![AssetData {
                forge_asset_id: format!("{owner}-{name}"),
                name: "tool_1_amd64.deb".into(),
                size: package().len() as u64,
                sha256: sha256.to_owned(),
                sha256_claimed: false,
                download_url: url.into(),
                content_type: None,
                format: PackageFormat::Deb,
            }],
        }],
    )
    .await
    .unwrap();
    source
}

/// A shelf `slug` of apt, public, listing exactly `sources`.
async fn shelf_of(repo: &SeaOrmRepository, slug: &str, sources: Vec<uuid::Uuid>) {
    use shelf_core::model::{ShelfFormat, Visibility};
    use shelf_core::repository::ShelfRepository;
    use shelf_core::shelf::ShelfInput;
    repo.create_shelf(
        ShelfFormat::Apt,
        slug,
        ShelfInput {
            name: slug.into(),
            visibility: Visibility::Public,
            auto_include: false,
            source_ids: sources,
        },
    )
    .await
    .unwrap();
}

fn shelf_pool(slug: &str, sha256: &str) -> String {
    format!(
        "/s/{slug}/apt/pool/{}/{sha256}/tool_1_amd64.deb",
        &sha256[..2]
    )
}

/// A shelf holding a source that verified the cached file and another one
/// listing the same digest whose upstream does not give it: the file is
/// served through the first, whatever their order.
#[actix_web::test]
async fn a_shelf_prefers_the_source_that_verified_the_cached_file() {
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = common::repo().await;
    // Listed first: picked before the other one without a proof.
    let claiming = add_source(&repo, "a", "b", OTHER, &digest, false).await;
    let verified = add_source(&repo, "o", "r", URL, &digest, true).await;
    shelf_of(&repo, "verified", vec![verified.id]).await;
    shelf_of(&repo, "both", vec![claiming.id, verified.id]).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let mut forged = package();
    forged[10] ^= 0xff;
    forge.serve(OTHER, forged);
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&shelf_pool("verified", &digest))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(test::read_body(resp).await.to_vec(), package());
    wait_for_entry(&repo, &digest).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&shelf_pool("both", &digest))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers().get("X-Cache").unwrap(), "HIT");
    assert_eq!(test::read_body(resp).await.to_vec(), package());
    assert_eq!(forge.downloads(), 1);
}

/// A source whose owner and repository only changed case keeps its cached
/// file: still proven after the janitor's pruning, preferred in a shelf
/// and named in the statistics; another repository listing the same
/// digest still proves nothing.
#[actix_web::test]
async fn a_source_whose_case_changed_keeps_its_cached_files() {
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = common::repo().await;
    let admin =
        common::token(&common::create_user(&repo, "admin", shelf_core::model::Role::Admin).await);
    let claiming = add_source(&repo, "a", "b", OTHER, &digest, false).await;
    let verified = add_source(&repo, "o", "r", URL, &digest, true).await;
    shelf_of(&repo, "verified", vec![verified.id]).await;
    shelf_of(&repo, "both", vec![claiming.id, verified.id]).await;
    shelf_of(&repo, "claiming", vec![claiming.id]).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let mut forged = package();
    forged[10] ^= 0xff;
    forge.serve(OTHER, forged);
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;
    let get = |slug: &'static str| {
        let uri = shelf_pool(slug, &digest);
        let app = &app;
        async move { test::call_service(app, test::TestRequest::get().uri(&uri).to_request()).await }
    };

    let resp = get("verified").await;
    assert_eq!(test::read_body(resp).await.to_vec(), package());
    wait_for_entry(&repo, &digest).await;

    let renamed = repo
        .update_source(
            verified.id,
            SourceInput {
                owner: "O".into(),
                repo: "R".into(),
                enabled: true,
                private: true,
                rules: verified.rules.clone(),
                poll_interval_secs: verified.poll_interval_secs,
            },
        )
        .await
        .unwrap();
    assert_eq!((renamed.owner.as_str(), renamed.repo.as_str()), ("O", "R"));
    assert_eq!(repo.prune_cache_proofs().await.unwrap(), 0);

    for slug in ["verified", "both"] {
        let resp = get(slug).await;
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.headers().get("X-Cache").unwrap(), "HIT", "{slug}");
        assert_eq!(test::read_body(resp).await.to_vec(), package());
    }
    assert_eq!(forge.downloads(), 1);

    let stats: serde_json::Value = test::read_body_json(
        test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/api/v1/cache")
                .insert_header(("Authorization", format!("Bearer {admin}")))
                .to_request(),
        )
        .await,
    )
    .await;
    assert_eq!(stats["packages"][0]["source"]["owner"], "O");
    assert_eq!(stats["packages"][0]["source"]["repo"], "R");

    let resp = get("claiming").await;
    assert_ne!(resp.headers().get("X-Cache").unwrap(), "HIT");
}

/// A shelf holding only a source listing the digest of a private source's
/// cached file: the request misses, reveals nothing of the cached file,
/// and gets its bytes from that source's own upstream.
#[actix_web::test]
async fn a_shelf_never_gets_another_source_s_cached_file() {
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = common::repo().await;
    let private = add_source(&repo, "o", "r", URL, &digest, true).await;
    let claiming = add_source(&repo, "a", "b", OTHER, &digest, false).await;
    shelf_of(&repo, "private", vec![private.id]).await;
    shelf_of(&repo, "claiming", vec![claiming.id]).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&shelf_pool("private", &digest))
            .to_request(),
    )
    .await;
    assert_eq!(test::read_body(resp).await.to_vec(), package());
    wait_for_entry(&repo, &digest).await;
    // Only the other source's upstream gives the file from now on.
    forge.files.lock().unwrap().remove(URL);
    forge.serve(OTHER, package());

    let head = test::call_service(
        &app,
        test::TestRequest::default()
            .method(Method::HEAD)
            .uri(&shelf_pool("claiming", &digest))
            .to_request(),
    )
    .await;
    assert_eq!(head.status(), 200);
    assert!(head.headers().get("Last-Modified").is_none());
    assert_ne!(
        head.headers().get("X-Cache").map(|v| v.to_str().unwrap()),
        Some("HIT")
    );
    assert_eq!(forge.downloads(), 1, "HEAD downloads nothing");

    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&shelf_pool("claiming", &digest))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers().get("X-Cache").unwrap(), "MISS");
    assert!(resp.headers().get("Last-Modified").is_none());
    assert_eq!(test::read_body(resp).await.to_vec(), package());
    assert_eq!(forge.downloads(), 2, "from its own upstream");
}

/// The statistics name a cached package after a source that verified it,
/// never after a source only listing its digest.
#[actix_web::test]
async fn statistics_never_name_a_source_only_listing_the_digest() {
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = common::repo().await;
    let admin =
        common::token(&common::create_user(&repo, "admin", shelf_core::model::Role::Admin).await);
    let verified = add_source(&repo, "o", "r", URL, &digest, true).await;
    shelf_of(&repo, "verified", vec![verified.id]).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&shelf_pool("verified", &digest))
            .to_request(),
    )
    .await;
    assert_eq!(test::read_body(resp).await.to_vec(), package());
    wait_for_entry(&repo, &digest).await;
    // Listed after it: its asset is the newest of that digest.
    add_source(&repo, "a", "b", OTHER, &digest, false).await;
    let stats = || async {
        let stats: serde_json::Value = test::read_body_json(
            test::call_service(
                &app,
                test::TestRequest::get()
                    .uri("/api/v1/cache")
                    .insert_header(("Authorization", format!("Bearer {admin}")))
                    .to_request(),
            )
            .await,
        )
        .await;
        stats["packages"][0].clone()
    };

    let pkg = stats().await;
    assert_eq!(pkg["source"]["owner"], "o");
    assert_eq!(pkg["source"]["repo"], "r");
    // The only source verifying it gone: the other one is still not named.
    repo.delete_source(verified.id).await.unwrap();
    let pkg = stats().await;
    assert_eq!(pkg["sha256"], digest.as_str());
    assert!(pkg["source"].is_null(), "{pkg}");
    assert!(pkg["name"].is_null(), "{pkg}");
}

/// A newer release gone from the forge with the same file: the statistics
/// still name the live release's asset.
#[actix_web::test]
async fn statistics_name_a_live_release_s_asset() {
    let digest = sha(&package());
    let repo = common::repo().await;
    let admin =
        common::token(&common::create_user(&repo, "admin", shelf_core::model::Role::Admin).await);
    let source = add_source(&repo, "o", "r", URL, &digest, false).await;
    repo.commit_cache_entry(
        &digest,
        25_000,
        "packages/xx/x",
        &(&source).into(),
        Utc::now(),
    )
    .await
    .unwrap();
    let release = |id: &str, name: &str, published: i64| ReleaseData {
        forge_release_id: id.into(),
        tag: format!("v{id}"),
        name: None,
        prerelease: false,
        published_at: Utc::now() - chrono::Duration::days(published),
        assets: vec![AssetData {
            forge_asset_id: format!("asset-{id}"),
            name: name.into(),
            size: package().len() as u64,
            sha256: digest.clone(),
            sha256_claimed: false,
            download_url: URL.into(),
            content_type: None,
            format: PackageFormat::Deb,
        }],
    };
    let live = release("1", "tool_1_amd64.deb", 2);
    repo.sync_releases(
        source.id,
        vec![release("2", "tool_2_amd64.deb", 1), live.clone()],
    )
    .await
    .unwrap();
    repo.sync_releases(source.id, vec![live]).await.unwrap();
    let app = common::app(repo.clone()).await;
    let stats: serde_json::Value = test::read_body_json(
        test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/api/v1/cache")
                .insert_header(("Authorization", format!("Bearer {admin}")))
                .to_request(),
        )
        .await,
    )
    .await;
    assert_eq!(stats["packages"][0]["name"], "tool_1_amd64.deb", "{stats}");
}

/// The source that verified the cached file has no asset with that digest
/// in the shelf any more: the shelf's other sources still serve it.
#[actix_web::test]
async fn a_shelf_falls_back_when_the_verifying_source_lists_no_such_file() {
    const OTHER: &str = "https://gitlab.example/a/b/-/releases/v1/downloads/x.deb";
    let digest = sha(&package());
    let repo = common::repo().await;
    let verified = add_source(&repo, "o", "r", URL, &"1".repeat(64), false).await;
    let listing = add_source(&repo, "a", "b", OTHER, &digest, false).await;
    shelf_of(&repo, "both", vec![verified.id, listing.id]).await;
    repo.commit_cache_entry(
        &digest,
        25_000,
        "packages/xx/elsewhere",
        &(&verified).into(),
        Utc::now(),
    )
    .await
    .unwrap();
    let forge = Arc::new(common::FileForge::default());
    forge.serve(OTHER, package());
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;

    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&shelf_pool("both", &digest))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers().get("X-Cache").unwrap(), "MISS");
    assert_eq!(test::read_body(resp).await.to_vec(), package());
    assert_eq!(forge.downloads(), 1);
}

fn spool_root() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("forgeshelf-test-{}", uuid::Uuid::now_v7().simple()))
}

fn spool_files(root: &std::path::Path) -> usize {
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten())
        .filter(|f| f.file_name().to_string_lossy().ends_with(".part"))
        .count()
}

#[actix_web::test]
async fn downloads_past_the_limit_or_the_free_space_are_refused() {
    use shelf_http::cache::{CacheError, SpoolConfig};
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(5));
    let root = spool_root();
    let cache = common::test_cache(&repo, forge.clone()).with_spool(SpoolConfig {
        dir: root.clone(),
        max_downloads: 1,
        store_dir: None,
        min_free: 0,
        slot_wait: Duration::ZERO,
        ..Default::default()
    });
    let asset = stored(&repo, &digest).await;
    let mut other = asset.clone();
    other.sha256 = "b".repeat(64);

    let first = cache.serve(&origin(), &asset).await.unwrap();
    assert!(matches!(
        cache.serve(&origin(), &other).await,
        Err(CacheError::Busy)
    ));
    // Joining the download in flight takes no slot.
    let joined = cache.serve(&origin(), &asset).await.unwrap();
    for served in [first, joined] {
        let body: Vec<_> = served.body.map(|c| c.unwrap()).collect().await;
        assert_eq!(body.concat(), package());
    }
    wait_for_entry(&repo, &digest).await;

    let mut huge = other.clone();
    huge.size = u64::MAX / 2;
    // The finished download gives its slot back.
    let mut outcome = cache.serve(&origin(), &huge).await;
    for _ in 0..100 {
        if !matches!(outcome, Err(CacheError::Busy)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        outcome = cache.serve(&origin(), &huge).await;
    }
    assert!(matches!(outcome, Err(CacheError::NoSpace { .. })));
    assert_eq!(
        forge.downloads(),
        1,
        "refused downloads never reach the forge"
    );
    drop(cache);
    let _ = std::fs::remove_dir_all(root);
}

#[actix_web::test]
async fn a_full_download_queue_answers_service_unavailable() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(100));
    let root = spool_root();
    let cache =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            dir: root.clone(),
            max_downloads: 1,
            store_dir: None,
            min_free: 0,
            slot_wait: Duration::ZERO,
            ..Default::default()
        });
    let mut other = stored(&repo, &digest).await;
    other.sha256 = "c".repeat(64);
    let _busy = cache.serve(&origin(), &other).await;
    let app = common::app_with(repo.clone(), None, cache).await;
    let resp = test::call_service(
        &app,
        test::TestRequest::get().uri(&pool(&digest)).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 503);
    assert_eq!(resp.headers().get("retry-after").unwrap(), "30");
    drop(app);
    let _ = std::fs::remove_dir_all(root);
}

#[actix_web::test]
async fn spools_left_by_dead_processes_are_removed() {
    let root = spool_root();
    let dir = |name: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("x.part"), b"partial").unwrap();
        path
    };
    let crashed = dir("forgeshelf-spool-crashed");
    std::fs::write(crashed.join("lock"), b"").unwrap();
    let legacy = dir("forgeshelf-spool-1234-legacy");
    let live = dir("forgeshelf-spool-live");
    let lock = std::fs::File::create(live.join("lock")).unwrap();
    lock.lock().unwrap();
    let unrelated = dir("something-else");
    let staged = dir(".forgeshelf-spool-staged");
    std::fs::write(staged.join("lock"), b"").unwrap();
    let starting = dir(".forgeshelf-spool-starting");
    std::fs::write(starting.join("lock.new"), b"").unwrap();
    let crashed_starting = dir(".forgeshelf-spool-crashed-starting");
    std::fs::write(crashed_starting.join("lock.new"), b"").unwrap();
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(2 * 3600);
    std::fs::File::open(&crashed_starting)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();

    assert_eq!(shelf_http::cache::remove_stale_spools(&root), 4);
    assert!(!crashed.exists() && !legacy.exists() && !staged.exists());
    assert!(!crashed_starting.exists());
    assert!(live.exists() && unrelated.exists() && starting.exists());
    drop(lock);
    std::fs::remove_dir_all(root).unwrap();
}

#[actix_web::test]
async fn slow_clients_finish_from_the_store_and_free_the_spool() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    // Slow enough for the client's first read to get part of the file.
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(5));
    let root = spool_root();
    let cache =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            dir: root.clone(),
            max_downloads: 4,
            store_dir: None,
            min_free: 0,
            slot_wait: Duration::ZERO,
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    let served = cache.serve(&origin(), &asset).await.unwrap();
    let mut body = served.body;
    let mut got = body.next().await.unwrap().unwrap().to_vec();
    wait_for_entry(&repo, &digest).await;
    while cache.downloads_in_flight() > 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(spool_files(&root), 1, "held by the slow client");
    got.extend(body.next().await.unwrap().unwrap());
    // Removed off the workers, a moment later.
    let freed = tokio::time::timeout(Duration::from_secs(10), async {
        while spool_files(&root) > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(freed.is_ok(), "the rest comes from the store");
    while let Some(chunk) = body.next().await {
        got.extend(chunk.unwrap());
    }
    assert_eq!(got, package());

    let mut other = asset.clone();
    other.sha256 = "d".repeat(64);
    let strict =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            dir: root.clone(),
            max_downloads: 4,
            store_dir: None,
            min_free: u64::MAX / 4,
            ..Default::default()
        });
    assert!(matches!(
        strict.serve(&origin(), &other).await,
        Err(shelf_http::cache::CacheError::NoSpace { .. })
    ));
    drop((cache, strict));
    let _ = std::fs::remove_dir_all(root);
}

#[actix_web::test]
async fn requests_wait_a_little_for_a_slot_and_clients_share_them() {
    use shelf_http::cache::{CacheError, SpoolConfig};
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(5));
    let root = spool_root();
    let config = |max_downloads, max_per_client| SpoolConfig {
        dir: root.clone(),
        max_downloads,
        store_dir: None,
        min_free: 0,
        max_per_client,
        slot_wait: Duration::from_secs(10),
        ..Default::default()
    };
    let asset = stored(&repo, &digest).await;
    let other = |c: char| {
        let mut a = asset.clone();
        a.sha256 = c.to_string().repeat(64);
        a
    };

    // One slot: the second download waits for the first to end.
    let cache = common::test_cache(&repo, forge.clone()).with_spool(config(1, 4));
    let _first = cache.serve(&origin(), &asset).await.unwrap();
    assert!(cache.serve(&origin(), &other('e')).await.is_ok());

    // One download per client: the client's next one waits for it,
    // another client starts at once.
    let cache = Arc::new(common::test_cache(&repo, forge.clone()).with_spool(config(4, 1)));
    let range = 0..asset.size;
    let _a = cache
        .serve_range_for(&origin(), &other('f'), range.clone(), Some("192.0.2.1"))
        .await
        .unwrap();
    assert!(
        cache
            .serve_range_for(&origin(), &other('8'), range.clone(), Some("192.0.2.2"))
            .await
            .is_ok()
    );
    let next = {
        let (cache, asset, range) = (cache.clone(), other('7'), range.clone());
        tokio::spawn(async move {
            cache
                .serve_range_for(&origin(), &asset, range, Some("192.0.2.1"))
                .await
                .is_ok()
        })
    };
    waiters(&cache, 1).await;
    assert!(next.await.unwrap(), "served once the first download ended");
    assert_eq!(cache.download_waiters(), 0);

    // Past the wait: refused.
    let cache = common::test_cache(&repo, forge.clone()).with_spool(SpoolConfig {
        slot_wait: Duration::ZERO,
        ..config(4, 1)
    });
    let _a = cache
        .serve_range_for(&origin(), &other('9'), range.clone(), Some("192.0.2.1"))
        .await
        .unwrap();
    assert!(matches!(
        cache
            .serve_range_for(&origin(), &other('6'), range, Some("192.0.2.1"))
            .await,
        Err(CacheError::Busy)
    ));
    drop(cache);
    let _ = std::fs::remove_dir_all(root);
}

/// Waits until `count` requests wait for their client's download slot.
async fn waiters(cache: &shelf_http::cache::PackageCache, count: usize) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while cache.download_waiters() != count {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the request waits for its slot");
}

#[actix_web::test]
async fn the_spool_is_prepared_up_front_and_locked() {
    let root = spool_root();
    let forge = Arc::new(common::FileForge::default());
    let repo = common::repo().await;
    let cache = common::test_cache(&repo, forge).with_spool(shelf_http::cache::SpoolConfig {
        dir: root.clone(),
        ..Default::default()
    });
    let dir = cache.prepare_spool().unwrap();
    assert!(dir.join("lock").exists() && !dir.join("lock.new").exists());
    assert_eq!(shelf_http::cache::remove_stale_spools(&root), 0, "held");
    drop(cache);
    let _ = std::fs::remove_dir_all(&root);

    // A file where the directory should be: refused at once.
    std::fs::write(&root, b"").unwrap();
    let repo = common::repo().await;
    let cache = common::test_cache(&repo, Arc::new(common::FileForge::default())).with_spool(
        shelf_http::cache::SpoolConfig {
            dir: root.clone(),
            ..Default::default()
        },
    );
    assert!(cache.prepare_spool().is_err());
    drop(cache);
    let _ = std::fs::remove_file(root);
}

#[actix_web::test]
async fn the_per_client_limit_answers_service_unavailable_to_that_client_only() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(100));
    let root = spool_root();
    let cache =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            dir: root.clone(),
            max_downloads: 4,
            min_free: 0,
            max_per_client: 1,
            slot_wait: Duration::ZERO,
            ..Default::default()
        });
    let mut other = stored(&repo, &digest).await;
    other.sha256 = "c".repeat(64);
    let _running = cache
        .serve_range_for(&origin(), &other, 0..other.size, Some("192.0.2.1"))
        .await
        .unwrap();
    let app = common::app_with(repo.clone(), None, cache).await;
    let from = |peer: &str| {
        test::TestRequest::get()
            .uri(&pool(&digest))
            .peer_addr(peer.parse().unwrap())
            .to_request()
    };
    let resp = test::call_service(&app, from("192.0.2.1:40000")).await;
    assert_eq!(resp.status(), 503);
    assert_eq!(resp.headers().get("retry-after").unwrap(), "30");
    let resp = test::call_service(&app, from("192.0.2.2:40000")).await;
    assert_eq!(resp.status(), 200);
    drop(app);
    let _ = std::fs::remove_dir_all(root);
}

#[actix_web::test]
async fn clients_are_counted_by_ipv4_address_or_ipv6_network() {
    use shelf_http::cache::client_key;
    assert_eq!(client_key("192.0.2.1"), "192.0.2.1");
    assert_eq!(client_key("::ffff:192.0.2.1"), "192.0.2.1");
    assert_eq!(client_key("192.0.2.1:4000"), "192.0.2.1");
    assert_eq!(client_key("2001:db8:1:2:aaaa::1"), "2001:db8:1:2::/64");
    assert_eq!(
        client_key("2001:db8:1:2:ffff::9"),
        client_key("[2001:db8:1:2::7]:443")
    );
    assert_ne!(client_key("2001:db8:1:2::1"), client_key("2001:db8:1:3::1"));
    assert_eq!(client_key("unknown"), "unknown");
}

#[actix_web::test]
async fn one_ipv6_network_shares_its_download_slots() {
    use shelf_http::cache::CacheError;
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(100));
    let root = spool_root();
    let cache =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            dir: root.clone(),
            min_free: 0,
            max_per_client: 1,
            slot_wait: Duration::ZERO,
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    let other = |c: char| {
        let mut a = asset.clone();
        a.sha256 = c.to_string().repeat(64);
        a
    };
    let range = 0..asset.size;
    let _running = cache
        .serve_range_for(
            &origin(),
            &other('a'),
            range.clone(),
            Some("2001:db8:1:2::1"),
        )
        .await
        .unwrap();
    assert!(matches!(
        cache
            .serve_range_for(
                &origin(),
                &other('b'),
                range.clone(),
                Some("2001:db8:1:2::2")
            )
            .await,
        Err(CacheError::Busy)
    ));
    let _v4 = cache
        .serve_range_for(&origin(), &other('c'), range.clone(), Some("192.0.2.1"))
        .await
        .unwrap();
    assert!(matches!(
        cache
            .serve_range_for(&origin(), &other('d'), range, Some("::ffff:192.0.2.1"))
            .await,
        Err(CacheError::Busy)
    ));
    drop(cache);
    let _ = std::fs::remove_dir_all(root);
}

#[actix_web::test]
async fn a_download_trickling_bytes_is_abandoned() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(100));
    let root = spool_root();
    let cache =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            dir: root.clone(),
            min_free: 0,
            min_bytes: 10_000,
            window: Duration::from_millis(300),
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    let served = cache.serve(&origin(), &asset).await.unwrap();
    let body: Vec<_> = served.body.collect().await;
    let error = body.last().unwrap().as_ref().unwrap_err();
    assert!(error.to_string().contains("too slow"), "{error}");
    while cache.downloads_in_flight() > 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(repo.find_cache_entry(&digest).await.unwrap().is_none());
    drop(cache);
    let _ = std::fs::remove_dir_all(root);
}

#[actix_web::test]
async fn a_slow_client_goes_on_from_the_spool_when_the_cached_file_is_gone() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    // Slow enough for the client's first read to get part of the file.
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(5));
    let store = shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap();
    let cache = common::cache_over(store.clone(), forge.clone(), Arc::new(repo.clone()))
        .with_spool(shelf_http::cache::SpoolConfig {
            min_free: 0,
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    let mut body = cache.serve(&origin(), &asset).await.unwrap().body;
    let mut got = body.next().await.unwrap().unwrap().to_vec();
    let entry = wait_for_entry(&repo, &digest).await;
    while cache.downloads_in_flight() > 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // The janitor evicts the file meanwhile.
    store.delete(&entry.storage_key).await.unwrap();
    while let Some(chunk) = body.next().await {
        got.extend(chunk.unwrap());
    }
    assert_eq!(got, package());
}

#[actix_web::test]
async fn a_download_past_its_deadline_is_abandoned() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(100));
    let root = spool_root();
    let cache =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            dir: root.clone(),
            min_free: 0,
            min_bytes: 1,
            window: Duration::from_secs(10),
            max_time: Duration::from_millis(300),
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    let served = cache.serve(&origin(), &asset).await.unwrap();
    let body: Vec<_> = served.body.collect().await;
    let error = body.last().unwrap().as_ref().unwrap_err();
    assert!(error.to_string().contains("too long"), "{error}");
    drop(cache);
    let _ = std::fs::remove_dir_all(root);
}

#[actix_web::test]
async fn a_request_dropped_while_waiting_for_its_slot_leaves_no_client_behind() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    // The first download lasts long enough for the second request to
    // wait behind it.
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(50));
    let root = spool_root();
    let cache = Arc::new(common::test_cache(&repo, forge.clone()).with_spool(
        shelf_http::cache::SpoolConfig {
            dir: root.clone(),
            min_free: 0,
            max_per_client: 1,
            slot_wait: Duration::from_secs(30),
            ..Default::default()
        },
    ));
    let asset = stored(&repo, &digest).await;
    let other = |c: char| {
        let mut a = asset.clone();
        a.sha256 = c.to_string().repeat(64);
        a
    };
    let range = 0..asset.size;
    let running = cache
        .serve_range_for(&origin(), &other('a'), range.clone(), Some("192.0.2.1"))
        .await
        .unwrap();
    let waiting = {
        let (cache, asset, range) = (cache.clone(), other('b'), range.clone());
        tokio::spawn(async move {
            let _ = cache
                .serve_range_for(&origin(), &asset, range, Some("192.0.2.1"))
                .await;
        })
    };
    waiters(&cache, 1).await;
    assert_eq!(forge.downloads(), 1, "waiting behind the first download");
    assert_eq!(cache.download_clients(), 1);
    // The second client gives up while it waits.
    waiting.abort();
    let _ = waiting.await;
    assert_eq!(cache.download_waiters(), 0);
    drop(running);
    let done = tokio::time::timeout(Duration::from_secs(30), async {
        while cache.downloads_in_flight() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(done.is_ok(), "the first download ends");
    assert_eq!(forge.downloads(), 1, "the second never downloaded");
    assert_eq!(cache.download_clients(), 0, "no client left behind");
    let _ = std::fs::remove_dir_all(root);
}

#[actix_web::test]
async fn a_forge_slow_to_start_the_download_runs_out_of_time() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    forge
        .open_delay
        .lock()
        .unwrap()
        .insert(URL.into(), Duration::from_secs(30));
    let root = spool_root();
    let cache =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            dir: root.clone(),
            min_free: 0,
            max_time: Duration::from_millis(200),
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    let started = std::time::Instant::now();
    assert!(matches!(
        cache.serve(&origin(), &asset).await,
        Err(shelf_http::cache::CacheError::Timeout)
    ));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(cache.downloads_in_flight(), 0);
    drop(cache);
    let _ = std::fs::remove_dir_all(root);
}

/// Removals of partial blobs from a store that stopped answering are
/// bounded: past twice the download slots, the blobs are left to the sweep.
#[actix_web::test]
async fn removals_waiting_on_a_silent_store_are_bounded() {
    let (store, server) = silent_s3().await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let digest = "f".repeat(64);
    let repo = repo_with(&digest).await;
    let cache = common::cache_over(store, forge.clone(), Arc::new(repo.clone()))
        .with_store_timeout(Duration::from_millis(300))
        .with_spool(shelf_http::cache::SpoolConfig {
            max_downloads: 1,
            min_free: 0,
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    // Each download fails verification: its blob is removed in the
    // background, from a store that never answers.
    for _ in 0..3 {
        if let Ok(served) = cache.serve(&origin(), &asset).await {
            let _: Vec<_> = served.body.collect().await;
        }
        settled(&cache).await;
    }
    assert_eq!(forge.downloads(), 3);
    assert_eq!(cache.cleanups_in_flight(), 2, "two slots, then the sweep");
    server.abort();
}

/// The end of a blob gets its own store timeout, even past the time the
/// download was allowed: a file arriving just in time is still stored.
#[actix_web::test]
async fn completing_the_blob_gets_its_own_time_past_the_download_s() {
    let (store, server) = silent_s3().await;
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let cache = common::cache_over(store, forge.clone(), Arc::new(repo.clone()))
        .with_store_timeout(Duration::from_secs(3))
        .with_spool(shelf_http::cache::SpoolConfig {
            min_free: 0,
            max_time: Duration::from_millis(500),
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    let started = std::time::Instant::now();
    let served = cache.serve(&origin(), &asset).await.unwrap();
    let body: Vec<u8> =
        tokio::time::timeout(Duration::from_secs(20), served.body.collect::<Vec<_>>())
            .await
            .expect("the download ends")
            .into_iter()
            .flat_map(|c| c.unwrap())
            .collect();
    // The last byte waits for the end of the blob: the store's 3 seconds,
    // not the half second the download had.
    assert_eq!(body, package());
    assert!(started.elapsed() >= Duration::from_millis(2500));
    settled(&cache).await;
    server.abort();
}

/// A file announced larger than its pace can bring by the download's end
/// is given up after two windows that show it (here the gap is under
/// fourfold, so the first is forgiven), not at the end: a hostile host
/// announcing most of the disk holds its reservation two windows at most.
#[actix_web::test]
async fn a_pace_too_slow_for_the_announced_size_is_given_up_early() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    // 1000 bytes every 100 ms: 2000 a window, above the floor.
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(100));
    let root = spool_root();
    let cache =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            dir: root.clone(),
            min_free: 0,
            min_bytes: 1000,
            window: Duration::from_millis(200),
            max_time: Duration::from_secs(2),
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    let started = std::time::Instant::now();
    let served = cache.serve(&origin(), &asset).await.unwrap();
    let body: Vec<_> = served.body.collect().await;
    let error = body.last().unwrap().as_ref().unwrap_err();
    assert!(error.to_string().contains("finish in time"), "{error}");
    assert!(
        started.elapsed() < Duration::from_millis(1800),
        "before its end"
    );
    settled(&cache).await;
    drop(cache);
    let _ = std::fs::remove_dir_all(root);
}

/// A host dripping its headers sends no body to judge a pace on: the
/// opening gets one window, not the whole time a download of its
/// announced size may take.
#[actix_web::test]
async fn an_opening_that_drags_is_given_up_after_a_window() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    forge
        .open_delay
        .lock()
        .unwrap()
        .insert(URL.into(), Duration::from_secs(30));
    let cache =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            min_free: 0,
            window: Duration::from_millis(300),
            max_time: Duration::from_secs(20),
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    let started = std::time::Instant::now();
    assert!(matches!(
        cache.serve(&origin(), &asset).await,
        Err(shelf_http::cache::CacheError::Timeout)
    ));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "one window, not the deadline"
    );
    settled(&cache).await;
    // The origin is not asked again for a while.
    assert!(matches!(
        cache.serve(&origin(), &asset).await,
        Err(shelf_http::cache::CacheError::Backoff(_))
    ));
    assert_eq!(forge.downloads(), 1);
}

/// A file the forge does not have is a forge error, not a hostile host:
/// the next request asks again.
#[actix_web::test]
async fn a_forge_error_sets_no_backoff() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    let cache = common::test_cache(&repo, forge.clone());
    let asset = stored(&repo, &digest).await;
    for downloads in [1, 2] {
        assert!(matches!(
            cache.serve(&origin(), &asset).await,
            Err(shelf_http::cache::CacheError::Forge(_))
        ));
        assert_eq!(forge.downloads(), downloads);
        settled(&cache).await;
    }
}

/// A download given up for its pace is not tried again from the same
/// origin for a while: the next requests neither reserve room nor reach
/// the host, and are told when to come back.
#[actix_web::test]
async fn a_download_given_up_for_its_pace_is_not_retried_at_once() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(100));
    let cache =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            min_free: 0,
            min_bytes: 10_000,
            window: Duration::from_millis(300),
            backoff: Duration::from_millis(1500),
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    let served = cache.serve(&origin(), &asset).await.unwrap();
    let body: Vec<_> = served.body.collect().await;
    assert!(body.last().unwrap().is_err(), "too slow");
    settled(&cache).await;
    match cache.serve(&origin(), &asset).await {
        Err(shelf_http::cache::CacheError::Backoff(secs)) => assert!((1..=2).contains(&secs)),
        other => panic!("{:?}", other.err()),
    }
    assert_eq!(forge.downloads(), 1, "the host is not asked again");
    // Past the backoff, tried again.
    tokio::time::sleep(Duration::from_millis(1600)).await;
    *forge.chunk_delay.lock().unwrap() = None;
    let served = cache.serve(&origin(), &asset).await.unwrap();
    let body: Vec<u8> = served
        .body
        .map(|c| c.unwrap())
        .collect::<Vec<_>>()
        .await
        .concat();
    assert_eq!(body, package());
    assert_eq!(forge.downloads(), 2);
}

/// One origin starts a bounded number of downloads at once, whatever its
/// files; another origin, and joining a download in flight, are not held.
#[actix_web::test]
async fn one_origin_starts_a_bounded_number_of_downloads() {
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    *forge.chunk_delay.lock().unwrap() = Some(Duration::from_millis(100));
    let cache =
        common::test_cache(&repo, forge.clone()).with_spool(shelf_http::cache::SpoolConfig {
            min_free: 0,
            max_per_origin: 1,
            slot_wait: Duration::ZERO,
            ..Default::default()
        });
    let asset = stored(&repo, &digest).await;
    let other = |c: char| {
        let mut a = asset.clone();
        a.sha256 = c.to_string().repeat(64);
        a
    };
    let _running = cache.serve(&origin(), &asset).await.unwrap();
    assert!(matches!(
        cache.serve(&origin(), &other('b')).await,
        Err(shelf_http::cache::CacheError::Busy)
    ));
    assert!(
        cache.serve(&origin(), &asset).await.is_ok(),
        "joining is free"
    );
    let elsewhere = shelf_forge::SourceOrigin::new(Default::default(), "o", "elsewhere");
    assert!(cache.serve(&elsewhere, &other('c')).await.is_ok());
    // Refused by its origin, a client's request gives its slot back.
    assert!(matches!(
        cache
            .serve_range_for(&origin(), &other('d'), 0..asset.size, Some("192.0.2.1"))
            .await,
        Err(shelf_http::cache::CacheError::Busy)
    ));
    assert_eq!(cache.download_clients(), 0);
    let done = tokio::time::timeout(Duration::from_secs(30), async {
        while cache.downloads_in_flight() > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(done.is_ok(), "the downloads end");
}

#[actix_web::test]
async fn the_pool_serves_only_what_the_shelf_selects_or_still_lists() {
    use shelf_core::model::{Channel, ShelfFormat};
    use shelf_core::repository::{ShelfRepository, SnapshotRepository};
    let digest = sha(&package());
    let repo = repo_with(&digest).await;
    let source = repo.list_sources().await.unwrap()[0].clone();
    let forge = Arc::new(common::FileForge::default());
    forge.serve(URL, package());
    let app = common::app_with(repo.clone(), None, common::test_cache(&repo, forge.clone())).await;
    let get = || test::TestRequest::get().uri(&pool(&digest)).to_request();
    let input = |enabled: bool, exclude: Option<&str>, prereleases: bool| SourceInput {
        owner: "o".into(),
        repo: "r".into(),
        enabled,
        private: false,
        rules: SelectionRules {
            formats: vec![PackageFormat::Deb],
            architectures: vec![],
            include_pattern: None,
            exclude_pattern: exclude.map(str::to_owned),
            keep_releases: None,
            include_prereleases: prereleases,
        },
        poll_interval_secs: 3600,
    };

    // Left out by the source's rules: not served, nothing downloaded.
    for (enabled, exclude) in [(false, None), (true, Some("amd64"))] {
        repo.update_source(source.id, input(enabled, exclude, false))
            .await
            .unwrap();
        let resp = test::call_service(&app, get()).await;
        assert_eq!(resp.status(), 404, "enabled {enabled}, exclude {exclude:?}");
    }
    assert_eq!(forge.downloads(), 0);

    // A prerelease, in neither channel until the source takes them.
    repo.update_source(source.id, input(true, None, false))
        .await
        .unwrap();
    let mut release = repo.list_releases(source.id).await.unwrap()[0].clone();
    release.prerelease = true;
    repo.sync_releases(
        source.id,
        vec![ReleaseData {
            forge_release_id: release.forge_release_id.clone(),
            tag: release.tag.clone(),
            name: None,
            prerelease: true,
            published_at: release.published_at,
            assets: vec![AssetData {
                forge_asset_id: "a".into(),
                name: "tool_1_amd64.deb".into(),
                size: package().len() as u64,
                sha256: digest.clone(),
                sha256_claimed: false,
                download_url: URL.into(),
                content_type: None,
                format: PackageFormat::Deb,
            }],
        }],
    )
    .await
    .unwrap();
    let resp = test::call_service(&app, get()).await;
    assert_eq!(resp.status(), 404, "a prerelease the source does not take");
    repo.update_source(source.id, input(true, None, true))
        .await
        .unwrap();
    let resp = test::call_service(&app, get()).await;
    assert_eq!(resp.status(), 200, "taken in the prerelease channel");
    test::read_body(resp).await;

    // No longer selected, but listed by a snapshot of the shelf: served.
    repo.update_source(source.id, input(false, None, true))
        .await
        .unwrap();
    let resp = test::call_service(&app, get()).await;
    assert_eq!(resp.status(), 404);
    let default = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    repo.publish_snapshot(shelf_core::snapshot::NewSnapshot {
        valid_until: None,
        shelf_id: default.id,
        channel: Channel::Stable,
        fingerprint: "f".into(),
        packages: 1,
        files: vec![(
            "dists/stable/main/binary-amd64/Packages".into(),
            format!("Package: tool\nFilename: x\nSize: 1\nSHA256: {digest}\n").into_bytes(),
        )],
    })
    .await
    .unwrap();
    let resp = test::call_service(&app, get()).await;
    assert_eq!(resp.status(), 200, "still listed");
    assert_eq!(test::read_body(resp).await.to_vec(), package());
}
