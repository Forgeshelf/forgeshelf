#![allow(dead_code)]

use std::sync::Arc;

use actix_web::dev::{Service, ServiceResponse};
use actix_web::{App, test, web};
use shelf_core::model::Role;
use shelf_core::repository::UserRepository;
use shelf_core::user::{NewUser, User};
use shelf_http::auth::{AuthSettings, hash_password};
use shelf_http::rbac::Rbac;
use shelf_http::signing::InstanceKey;
use shelf_http::worker::PollTrigger;
use shelf_persistence::{SeaOrmRepository, connect, run_migrations};

pub const JWT_SECRET: &str = "0123456789abcdef0123456789abcdef";
pub const PASSWORD: &str = "correct horse battery staple";

pub async fn repo() -> SeaOrmRepository {
    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    SeaOrmRepository::new(conn)
}

pub async fn create_user(repo: &SeaOrmRepository, username: &str, role: Role) -> User {
    repo.create_user(NewUser {
        username: username.into(),
        display_name: username.into(),
        password_hash: hash_password(PASSWORD).unwrap(),
        role,
    })
    .await
    .unwrap()
}

/// The full application over `repo`, as `main` wires it, without the
/// polling worker.
pub async fn app(
    repo: SeaOrmRepository,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {
    app_with_trigger(repo, None).await
}

/// Same, with a poll trigger (the worker side is the test's receiver).
pub async fn app_with_trigger(
    repo: SeaOrmRepository,
    trigger: Option<PollTrigger>,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {
    let forge = Arc::new(FileForge::default());
    let cache = test_cache(&repo, forge.clone());
    app_full(repo, trigger, cache, forge).await
}

/// The application with a given binary cache.
pub async fn app_with(
    repo: SeaOrmRepository,
    trigger: Option<PollTrigger>,
    cache: shelf_http::cache::PackageCache,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {
    app_full(repo, trigger, cache, Arc::new(FileForge::default())).await
}

/// The application with a given binary cache and forge.
pub async fn app_full(
    repo: SeaOrmRepository,
    trigger: Option<PollTrigger>,
    cache: shelf_http::cache::PackageCache,
    forge: Arc<FileForge>,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {
    let hub = shelf_http::task_hub::TaskHub::new(Arc::new(repo.clone()));
    build(repo, trigger, cache, forge, hub).await
}

/// The application with recipes open to the maintainers of each source
/// (`FORGESHELF_RECIPES=maintainers`).
pub async fn app_with_maintainer_recipes(
    repo: SeaOrmRepository,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {
    let forge = Arc::new(FileForge::default());
    let cache = test_cache(&repo, forge.clone());
    let hub = shelf_http::task_hub::TaskHub::new(Arc::new(repo.clone()));
    build_with(
        repo,
        None,
        cache,
        forge,
        hub,
        shelf_http::handlers::recipes::RecipeAccess { maintainers: true },
        None,
    )
    .await
}

/// The application with a task hub the test drives.
pub async fn app_with_hub(
    repo: SeaOrmRepository,
    hub: shelf_http::task_hub::TaskHub,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {
    let forge = Arc::new(FileForge::default());
    let cache = test_cache(&repo, forge.clone());
    build(repo, None, cache, forge, hub).await
}

async fn build(
    repo: SeaOrmRepository,
    trigger: Option<PollTrigger>,
    cache: shelf_http::cache::PackageCache,
    forge: Arc<FileForge>,
    hub: shelf_http::task_hub::TaskHub,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {
    build_with(repo, trigger, cache, forge, hub, Default::default(), None).await
}

/// The application with a package builder (and its store behind `cache`).
pub async fn app_with_builder(
    repo: SeaOrmRepository,
    cache: shelf_http::cache::PackageCache,
    forge: Arc<FileForge>,
    builder: Arc<shelf_sync::Builder>,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {
    let hub = shelf_http::task_hub::TaskHub::new(Arc::new(repo.clone()));
    build_with(
        repo,
        None,
        cache,
        forge,
        hub,
        Default::default(),
        Some(builder),
    )
    .await
}

async fn build_with(
    repo: SeaOrmRepository,
    trigger: Option<PollTrigger>,
    cache: shelf_http::cache::PackageCache,
    forge: Arc<FileForge>,
    hub: shelf_http::task_hub::TaskHub,
    recipes: shelf_http::handlers::recipes::RecipeAccess,
    builder: Option<Arc<shelf_sync::Builder>>,
) -> impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error> {
    let rbac = Rbac::bootstrap(&repo).await.unwrap();
    // Every forge of the database, GitHub first, served by the test forge.
    let forges = {
        use shelf_core::repository::ForgeRepository;
        let mut known = repo.list_forges().await.unwrap();
        known.sort_by_key(|f| f.kind != shelf_core::model::ForgeKind::Github);
        let entries = known
            .into_iter()
            .map(|f| shelf_forge::ForgeEntry {
                id: f.id,
                name: f.name,
                client: forge.clone() as Arc<dyn shelf_forge::Forge>,
            })
            .collect();
        shelf_forge::ForgeSet::new(entries).unwrap()
    };
    // The server always has a builder: without one of the test's, one
    // over a store of its own (nothing is built there).
    let builder = builder.unwrap_or_else(|| {
        Arc::new(shelf_sync::Builder::new(
            Arc::new(repo.clone()),
            forge.clone(),
            Arc::new(
                shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap(),
            ),
        ))
    });
    let repo_notify = repo.clone();
    let repo_publish = repo.clone();
    let icons = shelf_http::icons::IconCache::new(
        shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap(),
        forge.clone(),
        Arc::new(repo.clone()),
    );
    test::init_service(
        App::new()
            .app_data(web::Data::new(repo))
            .app_data(web::Data::from(Arc::new(rbac)))
            .app_data(web::Data::new(AuthSettings::new(JWT_SECRET, 1).unwrap()))
            .app_data(web::Data::new(test_key()))
            .app_data(web::Data::new(cache))
            .app_data(web::Data::new(hub))
            .app_data(web::Data::new(recipes))
            .app_data(web::Data::new(
                shelf_sync::Publisher::new(Arc::new(repo_publish), test_key().signer)
                    .with_jar_signer(test_key().jar),
            ))
            .app_data(web::Data::new(shelf_http::metrics::HttpMetrics::default()))
            .app_data(web::Data::new(icons))
            .app_data(web::Data::new(
                shelf_http::notify::Notifier::with_egress(
                    Arc::new(repo_notify),
                    None,
                    &shelf_http::notify::Egress {
                        allowed_hosts: vec!["127.0.0.1".into()],
                        proxy: None,
                    },
                )
                .unwrap(),
            ))
            .app_data(web::Data::new(shelf_core::cache::CachePolicy {
                max_bytes: Some(1 << 30),
                max_idle: Some(chrono::Duration::days(90)),
            }))
            .app_data(web::Data::new(forges))
            .app_data(web::Data::from(forge as Arc<dyn shelf_forge::Forge>))
            .app_data(web::Data::new(
                shelf_http::throttle::LoginThrottle::default(),
            ))
            .configure(|cfg| {
                if let Some(trigger) = trigger {
                    cfg.app_data(web::Data::new(trigger));
                }
                cfg.app_data(web::Data::from(builder));
            })
            .configure(shelf_http::configure),
    )
    .await
}

/// A session token for `user`, as the login endpoint would issue it.
pub fn token(user: &User) -> String {
    AuthSettings::new(JWT_SECRET, 1)
        .unwrap()
        .issue(user.id)
        .unwrap()
        .0
}

/// One key per test binary: generating is cheap, but keep tests fast.
pub fn test_key() -> InstanceKey {
    static SIGNER: std::sync::OnceLock<shelf_signing::Signer> = std::sync::OnceLock::new();
    static JAR: std::sync::OnceLock<shelf_signing::jar::JarSigner> = std::sync::OnceLock::new();
    InstanceKey {
        signer: SIGNER
            .get_or_init(|| shelf_signing::Signer::generate("test <test@example.test>").unwrap())
            .clone(),
        created_at: chrono::Utc::now(),
        jar: JAR
            .get_or_init(|| shelf_signing::jar::JarSigner::generate("test").unwrap())
            .clone(),
        jar_created_at: chrono::Utc::now(),
        passphrase: None,
    }
}

/// A binary cache over `store`, without the production floor of free
/// space: the temporary directory of a test machine may be a small tmpfs.
pub fn cache_over(
    store: shelf_storage::BlobStore,
    forge: Arc<dyn shelf_forge::Forge>,
    index: Arc<dyn shelf_core::repository::CacheRepository>,
) -> shelf_http::cache::PackageCache {
    shelf_http::cache::PackageCache::new(store, forge, index).with_spool(
        shelf_http::cache::SpoolConfig {
            min_free: 0,
            ..Default::default()
        },
    )
}

/// A binary cache over an in-memory store and `forge`.
pub fn test_cache(
    repo: &SeaOrmRepository,
    forge: Arc<FileForge>,
) -> shelf_http::cache::PackageCache {
    let store = shelf_storage::BlobStore::open(&shelf_storage::StorageConfig::Memory).unwrap();
    shelf_http::cache::PackageCache::new(store, forge, Arc::new(repo.clone())).with_spool(
        shelf_http::cache::SpoolConfig {
            min_free: 0,
            ..Default::default()
        },
    )
}

/// A forge serving files from memory, counting downloads.
#[derive(Default)]
pub struct FileForge {
    pub files: std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>,
    pub downloads: std::sync::atomic::AtomicUsize,
    /// Range readers handed out (package headers, icons).
    pub range_reads: std::sync::atomic::AtomicUsize,
    /// Pause before each ranged read: a slow forge.
    pub range_delay: std::sync::Mutex<Option<std::time::Duration>>,
    /// Ranged reads all fail: the forge refuses them.
    pub range_refused: std::sync::atomic::AtomicBool,
    /// Pause between chunks: a slow download, for concurrent requests.
    pub chunk_delay: std::sync::Mutex<Option<std::time::Duration>>,
    /// URLs whose download panics: a bug in a forge client.
    pub broken: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Pause before the answer of each URL: a forge slow to answer.
    pub open_delay: std::sync::Mutex<std::collections::HashMap<String, std::time::Duration>>,
    /// Releases of every repository, newest first; None: not found.
    pub releases: std::sync::Mutex<Option<Vec<shelf_forge::ForgeRelease>>>,
    /// Search results.
    pub repos: std::sync::Mutex<Vec<shelf_forge::RepoSummary>>,
}

impl FileForge {
    pub fn serve(&self, url: &str, bytes: Vec<u8>) {
        self.files.lock().unwrap().insert(url.to_owned(), bytes);
    }

    pub fn downloads(&self) -> usize {
        self.downloads.load(std::sync::atomic::Ordering::SeqCst)
    }
}

use futures_util::StreamExt as _;

#[async_trait::async_trait]
impl shelf_forge::Forge for FileForge {
    fn kind(&self) -> shelf_core::model::ForgeKind {
        shelf_core::model::ForgeKind::Github
    }

    async fn list_releases(
        &self,
        _: &shelf_forge::RepoRef,
        _: Option<&str>,
        _: usize,
    ) -> Result<shelf_forge::ReleaseList, shelf_forge::ForgeError> {
        let releases = self
            .releases
            .lock()
            .unwrap()
            .clone()
            .ok_or(shelf_forge::ForgeError::NotFound)?;
        Ok(shelf_forge::ReleaseList {
            releases: shelf_forge::Changed::Modified {
                value: releases,
                etag: None,
            },
            rate_limit: None,
        })
    }

    /// From the search results; unknown otherwise.
    async fn is_private(
        &self,
        repo: &shelf_forge::RepoRef,
    ) -> Result<Option<bool>, shelf_forge::ForgeError> {
        Ok(self
            .repos
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.owner == repo.owner && r.repo == repo.repo)
            .map(|r| r.private))
    }

    async fn search_repositories(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<shelf_forge::RepoSummary>, shelf_forge::ForgeError> {
        Ok(self
            .repos
            .lock()
            .unwrap()
            .iter()
            .filter(|r| format!("{}/{}", r.owner, r.repo).contains(query))
            .take(limit)
            .cloned()
            .collect())
    }

    fn range_reader(
        &self,
        _: &shelf_forge::SourceOrigin,
        url: &str,
    ) -> Box<dyn shelf_core::range::RangeReader> {
        self.range_reads
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let bytes = self
            .files
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .unwrap_or_default();
        if self.range_refused.load(std::sync::atomic::Ordering::SeqCst) {
            return Box::new(RefusedReader {
                delay: *self.range_delay.lock().unwrap(),
            });
        }
        match *self.range_delay.lock().unwrap() {
            Some(delay) => Box::new(SlowReader { bytes, delay }),
            None => Box::new(bytes),
        }
    }

    async fn download(
        &self,
        _: &shelf_forge::SourceOrigin,
        url: &str,
    ) -> Result<shelf_forge::Download, shelf_forge::ForgeError> {
        self.downloads
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let broken = self.broken.lock().unwrap().contains(url);
        assert!(!broken, "forge bug");
        let pause = self.open_delay.lock().unwrap().get(url).copied();
        if let Some(pause) = pause {
            tokio::time::sleep(pause).await;
        }
        let bytes = self
            .files
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .ok_or(shelf_forge::ForgeError::NotFound)?;
        // In small chunks, like a network body.
        let chunks: Vec<Result<bytes::Bytes, shelf_forge::ForgeError>> = bytes
            .chunks(1000)
            .map(|c| Ok(bytes::Bytes::copy_from_slice(c)))
            .collect();
        let delay = *self.chunk_delay.lock().unwrap();
        let body = futures_util::stream::iter(chunks).then(move |chunk| async move {
            if let Some(delay) = delay {
                tokio::time::sleep(delay).await;
            }
            chunk
        });
        Ok(shelf_forge::Download {
            content_length: Some(bytes.len() as u64),
            body: Box::pin(body),
        })
    }
}

/// A file served by ranges, each after a pause.
pub struct SlowReader {
    bytes: Vec<u8>,
    delay: std::time::Duration,
}

#[async_trait::async_trait]
impl shelf_core::range::RangeReader for SlowReader {
    async fn read_at(
        &self,
        offset: u64,
        len: u64,
    ) -> Result<Vec<u8>, shelf_core::range::RangeError> {
        tokio::time::sleep(self.delay).await;
        shelf_core::range::RangeReader::read_at(self.bytes.as_slice(), offset, len).await
    }
}

/// A file the forge refuses to give (401, 403, 404).
pub struct RefusedReader {
    delay: Option<std::time::Duration>,
}

#[async_trait::async_trait]
impl shelf_core::range::RangeReader for RefusedReader {
    async fn read_at(&self, _: u64, _: u64) -> Result<Vec<u8>, shelf_core::range::RangeError> {
        if let Some(delay) = self.delay {
            tokio::time::sleep(delay).await;
        }
        Err(shelf_core::range::RangeError::NotFound)
    }
}
