//! Blob store on memory and on the local disk (S3: `task test:storage:s3`).

use bytes::Bytes;
use shelf_storage::{BlobStore, StorageConfig, package_key};

async fn roundtrip(store: &BlobStore) {
    let key = package_key(&"ab".repeat(32));
    assert_eq!(store.size(&key).await.unwrap(), None);

    let mut w = store.writer(&key).await.unwrap();
    for chunk in [&b"hello "[..], b"package ", b"world"] {
        w.write(Bytes::copy_from_slice(chunk)).await.unwrap();
    }
    assert_eq!(w.finish().await.unwrap(), 19);

    assert_eq!(store.size(&key).await.unwrap(), Some(19));
    assert_eq!(store.read_all(&key).await.unwrap(), b"hello package world");
    // A range, as for an HTTP Range request.
    let mut part = Vec::new();
    let mut stream = std::pin::pin!(store.read(&key, 6..13).await.unwrap());
    use futures_util::StreamExt;
    while let Some(chunk) = stream.next().await {
        part.extend_from_slice(&chunk.unwrap());
    }
    assert_eq!(part, b"package");

    store.delete(&key).await.unwrap();
    assert_eq!(store.size(&key).await.unwrap(), None);
    // Deleting twice is fine.
    store.delete(&key).await.unwrap();
}

#[tokio::test]
async fn memory_store_roundtrip() {
    roundtrip(&BlobStore::open(&StorageConfig::Memory).unwrap()).await;
}

#[tokio::test]
async fn disk_store_roundtrip() {
    let dir = std::env::temp_dir().join(format!("forgeshelf-store-{}", uuid::Uuid::now_v7()));
    let store = BlobStore::open(&StorageConfig::Fs { root: dir.clone() }).unwrap();
    assert!(store.describe().starts_with("fs:"));
    roundtrip(&store).await;
    // The blob is a plain file under the root.
    let mut w = store.writer(&package_key(&"cd".repeat(32))).await.unwrap();
    w.write(Bytes::from_static(b"x")).await.unwrap();
    w.finish().await.unwrap();
    assert!(dir.join("packages/cd").join("cd".repeat(32)).exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn package_keys_spread_over_prefixes() {
    assert_eq!(package_key("abcdef"), "packages/ab/abcdef");
}

#[test]
fn descriptions_never_show_credentials() {
    let config = StorageConfig::S3 {
        bucket: "cache".into(),
        region: Some("eu-west-3".into()),
        endpoint: Some("http://minio:9000".into()),
        prefix: "forgeshelf".into(),
        access_key_id: Some("AKIA".into()),
        secret_access_key: Some("s3cret".into()),
    };
    let text = format!("{config:?} {}", config.describe());
    assert!(text.contains("s3://cache/forgeshelf"));
    assert!(!text.contains("s3cret") && !text.contains("AKIA"));
}

/// S3-compatible storage, against the MinIO of `task test:storage:s3`.
#[tokio::test]
#[ignore = "needs an S3 endpoint (task test:storage:s3)"]
async fn s3_store_roundtrip() {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k}"));
    let store = BlobStore::open(&StorageConfig::S3 {
        bucket: env("FORGESHELF_TEST_S3_BUCKET"),
        region: Some("us-east-1".into()),
        endpoint: Some(env("FORGESHELF_TEST_S3_ENDPOINT")),
        prefix: "forgeshelf-test".into(),
        access_key_id: Some(env("FORGESHELF_TEST_S3_KEY")),
        secret_access_key: Some(env("FORGESHELF_TEST_S3_SECRET")),
    })
    .unwrap();
    roundtrip(&store).await;
}
