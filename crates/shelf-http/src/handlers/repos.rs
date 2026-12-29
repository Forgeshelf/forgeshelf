//! The package repositories clients use: `/apt/…`, `/rpm/{channel}/…`, and
//! the same under `/s/{shelf}/` for any shelf (`/apt` and `/rpm` serve the
//! `default` shelf).
//!
//! Metadata comes from the current snapshot of the channel. Content-addressed
//! paths (`by-hash`, `repodata/<sha256>-…`) are also served from its recent
//! snapshots, so a client holding an older `InRelease` or `repomd.xml` never
//! fails midway.
//! Package files come from the lazy binary cache.

use actix_web::http::header::{self, HeaderValue};
use actix_web::{HttpMessage, HttpRequest, HttpResponse, web};
use shelf_core::access::Object;
use shelf_core::cache::CacheOrigin;
use shelf_core::model::{Channel, GrantLevel, PackageFormat, ShelfFormat};
use shelf_core::release::Asset;
use shelf_core::repository::{
    CacheRepository, EnvironmentRepository, ReleaseRepository, ShelfRepository,
    SigningKeyRepository, SnapshotRepository, SourceRepository,
};
use shelf_core::shelf::Shelf;
use shelf_core::source::Source;
use shelf_forge::SourceOrigin;
use shelf_persistence::SeaOrmRepository;

use crate::cache::{CacheError, PackageCache};
use crate::handlers::error::ApiError;
use crate::icons::{IconCache, IconError};
use crate::rbac::Rbac;
use crate::signing::InstanceKey;

/// Clients retry after this when a channel is not published yet.
const RETRY_AFTER_SECS: u32 = 60;
const BUSY_RETRY_AFTER_SECS: u32 = 30;
/// Mutable entry points (`InRelease`, `repomd.xml`…): short client cache.
const MUTABLE_MAX_AGE: u32 = 60;

pub struct RepoContext {
    pub repo: web::Data<SeaOrmRepository>,
    pub rbac: web::Data<Rbac>,
    pub key: web::Data<InstanceKey>,
    pub cache: web::Data<PackageCache>,
    pub icons: web::Data<IconCache>,
}

/// `GET|HEAD /apt/{tail}`
pub async fn apt(
    req: HttpRequest,
    tail: web::Path<String>,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
    cache: web::Data<PackageCache>,
    icons: web::Data<IconCache>,
) -> Result<HttpResponse, ApiError> {
    let ctx = RepoContext {
        repo,
        rbac,
        key,
        cache,
        icons,
    };
    serve(&req, &ctx, ShelfFormat::Apt, "default", &tail).await
}

/// `GET|HEAD /rpm/{tail}`
pub async fn rpm(
    req: HttpRequest,
    tail: web::Path<String>,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
    cache: web::Data<PackageCache>,
    icons: web::Data<IconCache>,
) -> Result<HttpResponse, ApiError> {
    let ctx = RepoContext {
        repo,
        rbac,
        key,
        cache,
        icons,
    };
    serve(&req, &ctx, ShelfFormat::Rpm, "default", &tail).await
}

/// `GET|HEAD /fdroid/{tail}`: `repo/…` (stable) and `prerelease/repo/…`.
pub async fn fdroid(
    req: HttpRequest,
    tail: web::Path<String>,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
    cache: web::Data<PackageCache>,
    icons: web::Data<IconCache>,
) -> Result<HttpResponse, ApiError> {
    let ctx = RepoContext {
        repo,
        rbac,
        key,
        cache,
        icons,
    };
    serve(&req, &ctx, ShelfFormat::Fdroid, "default", &tail).await
}

/// `/appimage/…`: the default AppImage shelf.
#[allow(clippy::too_many_arguments)]
pub async fn appimage(
    req: HttpRequest,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
    cache: web::Data<PackageCache>,
    icons: web::Data<IconCache>,
    tail: web::Path<String>,
) -> Result<HttpResponse, ApiError> {
    let ctx = RepoContext {
        repo,
        rbac,
        key,
        cache,
        icons,
    };
    serve(&req, &ctx, ShelfFormat::AppImage, "default", &tail).await
}

/// `/arch/…`: the default pacman shelf.
#[allow(clippy::too_many_arguments)]
pub async fn arch(
    req: HttpRequest,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
    cache: web::Data<PackageCache>,
    icons: web::Data<IconCache>,
    tail: web::Path<String>,
) -> Result<HttpResponse, ApiError> {
    let ctx = RepoContext {
        repo,
        rbac,
        key,
        cache,
        icons,
    };
    serve(&req, &ctx, ShelfFormat::Arch, "default", &tail).await
}

/// `/alpine/…`: the default Alpine shelf.
#[allow(clippy::too_many_arguments)]
pub async fn alpine(
    req: HttpRequest,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
    cache: web::Data<PackageCache>,
    icons: web::Data<IconCache>,
    tail: web::Path<String>,
) -> Result<HttpResponse, ApiError> {
    let ctx = RepoContext {
        repo,
        rbac,
        key,
        cache,
        icons,
    };
    serve(&req, &ctx, ShelfFormat::Alpine, "default", &tail).await
}

/// `GET|HEAD /gh/{owner}/{repo}/{apt|rpm|fdroid}/{tail}`: the shelf
/// managed for one GitHub source.
pub async fn source_shelf(
    req: HttpRequest,
    path: web::Path<(String, String, String, String)>,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
    cache: web::Data<PackageCache>,
    icons: web::Data<IconCache>,
) -> Result<HttpResponse, ApiError> {
    let (owner, name, format, tail) = path.into_inner();
    let format = match format.as_str() {
        "apt" => ShelfFormat::Apt,
        "rpm" => ShelfFormat::Rpm,
        "fdroid" => ShelfFormat::Fdroid,
        "alpine" => ShelfFormat::Alpine,
        "arch" => ShelfFormat::Arch,
        "appimage" => ShelfFormat::AppImage,
        _ => return Err(not_found()),
    };
    // Per-source shelves exist for GitHub sources only.
    let github = repo.forge_id(shelf_core::model::ForgeKind::Github).await?;
    let source = repo
        .list_sources()
        .await?
        .into_iter()
        .find(|s| {
            s.forge_id == github
                && s.owner.eq_ignore_ascii_case(&owner)
                && s.repo.eq_ignore_ascii_case(&name)
        })
        .ok_or_else(not_found)?;
    let shelf = repo
        .list_shelves()
        .await?
        .into_iter()
        .find(|s| s.source_id == Some(source.id) && s.format == format)
        .ok_or_else(not_found)?;
    let ctx = RepoContext {
        repo,
        rbac,
        key,
        cache,
        icons,
    };
    serve(&req, &ctx, format, &shelf.slug, &tail).await
}

/// `GET|HEAD /s/{shelf}/{apt|rpm|fdroid}/{tail}`
pub async fn shelf(
    req: HttpRequest,
    path: web::Path<(String, String, String)>,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
    cache: web::Data<PackageCache>,
    icons: web::Data<IconCache>,
) -> Result<HttpResponse, ApiError> {
    let (slug, format, tail) = path.into_inner();
    let format = match format.as_str() {
        "apt" => ShelfFormat::Apt,
        "rpm" => ShelfFormat::Rpm,
        "fdroid" => ShelfFormat::Fdroid,
        "alpine" => ShelfFormat::Alpine,
        "arch" => ShelfFormat::Arch,
        "appimage" => ShelfFormat::AppImage,
        _ => return Err(not_found()),
    };
    let ctx = RepoContext {
        repo,
        rbac,
        key,
        cache,
        icons,
    };
    serve(&req, &ctx, format, &slug, &tail).await
}

fn not_found() -> ApiError {
    ApiError::not_found("not found")
}

async fn serve(
    req: &HttpRequest,
    ctx: &RepoContext,
    format: ShelfFormat,
    slug: &str,
    tail: &str,
) -> Result<HttpResponse, ApiError> {
    let shelf = ctx
        .repo
        .find_shelf(format, slug)
        .await?
        .ok_or_else(not_found)?;
    // The public key is public even for a private shelf: dnf fetches its
    // `gpgkey` without the repository credentials.
    if tail == "public.key" {
        // The shelf's own key when it signs with one.
        let own = match shelf.format {
            ShelfFormat::Fdroid => None,
            _ => ctx
                .repo
                .shelf_signing_key(shelf.id)
                .await?
                .map(|k| k.public_key),
        };
        return Ok(HttpResponse::Ok()
            .content_type("application/pgp-keys")
            .body(own.unwrap_or_else(|| ctx.key.signer.public_key_armored())));
    }
    // Alpine clients keep the key as /etc/apk/keys/<name>.rsa.pub.
    if format == ShelfFormat::Alpine && tail.ends_with(".rsa.pub") && !tail.contains('/') {
        let own = ctx
            .repo
            .shelf_signing_key(shelf.id)
            .await?
            .map(|k| k.public_key);
        return Ok(HttpResponse::Ok()
            .content_type("application/x-pem-file")
            .body(own.unwrap_or_else(|| ctx.key.jar.public_key_pem())));
    }
    authorize(req, ctx, &shelf).await?;
    let (channel, path) = match format {
        // dists/<channel>/… and pool/… share the shelf root.
        ShelfFormat::Apt => {
            if let Some(rest) = tail.strip_prefix("pool/") {
                return pool(req, ctx, &shelf, rest).await;
            }
            let rest = tail.strip_prefix("dists/").ok_or_else(not_found)?;
            let (channel, _) = rest.split_once('/').ok_or_else(not_found)?;
            (channel, tail)
        }
        // <channel>/repodata/… and <channel>/pool/…
        ShelfFormat::Rpm => {
            let (channel, rest) = tail.split_once('/').ok_or_else(not_found)?;
            if let Some(rest) = rest.strip_prefix("pool/") {
                return pool(req, ctx, &shelf, rest).await;
            }
            (channel, rest)
        }
        // repo/… for stable, prerelease/repo/… (F-Droid wants a path
        // ending in /repo); pool/ and icons/ below it.
        ShelfFormat::Fdroid => {
            let (channel, rest) = match tail.strip_prefix("repo/") {
                Some(rest) => ("stable", rest),
                None => {
                    let (channel, rest) = tail.split_once("/repo/").ok_or_else(not_found)?;
                    (channel, rest)
                }
            };
            if let Some(rest) = rest.strip_prefix("pool/") {
                return pool(req, ctx, &shelf, rest).await;
            }
            if let Some(name) = rest.strip_prefix("icons/") {
                return icon(ctx, &shelf, name).await;
            }
            // <sha256>_<file name>.apk at the repository root.
            if let Some((sha, name)) = rest.split_once('_')
                && is_sha256(sha)
                && !name.contains('/')
                && name.ends_with(".apk")
            {
                let pooled = format!("{}/{sha}/{name}", &sha[..2]);
                return pool(req, ctx, &shelf, &pooled).await;
            }
            (channel, rest)
        }
        // <channel>/<arch>/APKINDEX.tar.gz and <channel>/<arch>/<name>-<version>.apk
        ShelfFormat::Alpine => tail.split_once('/').ok_or_else(not_found)?,
        // <channel>/index.json, <channel>/<sha256>_<file> and
        // <channel>/latest/<name>-<arch>.AppImage
        ShelfFormat::AppImage => {
            let (channel, rest) = tail.split_once('/').ok_or_else(not_found)?;
            if let Some((sha, name)) = rest.split_once('_')
                && is_sha256(sha)
                && !name.contains('/')
                && name.to_ascii_lowercase().ends_with(".appimage")
            {
                let pooled = format!("{}/{sha}/{name}", &sha[..2]);
                return pool(req, ctx, &shelf, &pooled).await;
            }
            (channel, rest)
        }
        // <channel>/<arch>/forgeshelf.db(.sig) and <channel>/<arch>/<sha256>_<file>
        ShelfFormat::Arch => {
            let (channel, rest) = tail.split_once('/').ok_or_else(not_found)?;
            if let Some((_, file)) = rest.split_once('/')
                && let Some((sha, name)) = file.split_once('_')
                && is_sha256(sha)
                && (name.ends_with(".pkg.tar.zst") || name.ends_with(".pkg.tar.xz"))
            {
                let pooled = format!("{}/{sha}/{name}", &sha[..2]);
                return pool(req, ctx, &shelf, &pooled).await;
            }
            (channel, rest)
        }
    };
    // A channel, or else an environment of the shelf.
    let (files, signed_at, environment) = match channel.parse::<Channel>() {
        Ok(channel) => {
            let Some(snapshot) = ctx.repo.current_snapshot(shelf.id, channel).await? else {
                return Ok(not_ready());
            };
            (snapshot.files, snapshot.signed_at, Err(channel))
        }
        Err(_) => {
            let env = ctx
                .repo
                .find_environment_by_name(shelf.id, channel)
                .await?
                .ok_or_else(not_found)?;
            let Some(version) = ctx.repo.environment_versions(env.id, 1).await?.pop() else {
                return Ok(not_ready());
            };
            (version.files, version.signed_at, Ok(env.id))
        }
    };
    // The stable address of the newest AppImage: latest.json names it.
    if format == ShelfFormat::AppImage && path.starts_with("latest/") {
        let map_sha = files.get("latest.json").ok_or_else(not_found)?;
        let map = ctx.repo.blob(map_sha).await?.ok_or_else(not_found)?;
        let map: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&map).map_err(|e| ApiError::Internal(e.to_string()))?;
        let target = map.get(path).ok_or_else(not_found)?;
        let (sha, name) = target.split_once('_').ok_or_else(not_found)?;
        if !is_sha256(sha) {
            return Err(not_found());
        }
        return pool(req, ctx, &shelf, &format!("{}/{sha}/{name}", &sha[..2])).await;
    }
    // apk asks for <name>-<version>.apk: the architecture's map names it.
    if format == ShelfFormat::Alpine && path.ends_with(".apk") {
        let (arch, file) = path.rsplit_once('/').ok_or_else(not_found)?;
        let map_sha = files
            .get(&format!("{arch}/packages.json"))
            .ok_or_else(not_found)?;
        let map = ctx.repo.blob(map_sha).await?.ok_or_else(not_found)?;
        let map: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&map).map_err(|e| ApiError::Internal(e.to_string()))?;
        let sha = map
            .get(file)
            .filter(|s| is_sha256(s))
            .ok_or_else(not_found)?;
        return pool(req, ctx, &shelf, &format!("{}/{sha}/{file}", &sha[..2])).await;
    }
    let (sha, immutable) = match files.get(path) {
        Some(sha) => (sha.clone(), content_addressed(format, path).is_some()),
        None => {
            // An older index of this very channel may still point there.
            let sha = content_addressed(format, path).ok_or_else(not_found)?;
            let recent = shelf_core::snapshot::KEPT_SNAPSHOTS;
            let listed = match environment {
                Err(channel) => {
                    ctx.repo
                        .recently_published(shelf.id, channel, sha, recent)
                        .await?
                }
                Ok(env) => {
                    ctx.repo
                        .environment_recently_listed(env, sha, recent)
                        .await?
                }
            };
            if !listed {
                return Err(not_found());
            }
            (sha.to_owned(), true)
        }
    };
    let served = Served {
        path,
        sha: &sha,
        immutable,
        modified: signed_at.into(),
    };
    // Conditional requests are answered from the manifest alone, without
    // reading the blob.
    if let Some(resp) = served.not_modified(req) {
        return Ok(resp);
    }
    let bytes = ctx.repo.blob(&sha).await?.ok_or_else(not_found)?;
    Ok(served.response(bytes))
}

/// `icons/<apk sha256>.png`: the launcher icon of an APK, extracted on
/// its first request.
async fn icon(ctx: &RepoContext, shelf: &Shelf, name: &str) -> Result<HttpResponse, ApiError> {
    let sha = name.strip_suffix(".png").ok_or_else(not_found)?;
    if !is_sha256(sha) {
        return Err(not_found());
    }
    // Read from the chosen source's own file and remembered per source:
    // the usual order, never a source chosen for having verified the APK.
    let (asset, source) = shelf_asset(ctx, shelf, PackageFormat::Apk, sha, false)
        .await?
        .ok_or_else(not_found)?;
    match ctx.icons.icon(&source, &asset).await {
        Ok(Some(icon)) => Ok(HttpResponse::Ok()
            .content_type(icon.content_type)
            .insert_header((header::CACHE_CONTROL, "public, max-age=31536000, immutable"))
            .body(icon.bytes)),
        Ok(None) | Err(IconError::NotIndexed) => Err(not_found()),
        Err(IconError::Busy(secs)) => Err(ApiError::Busy(
            "icon extraction busy, retry later".into(),
            secs,
        )),
        Err(IconError::Format(e @ shelf_formats::FormatError::Range(_))) => {
            Err(ApiError::BadGateway(e.to_string()))
        }
        Err(e) => Err(ApiError::Internal(e.to_string())),
    }
}

fn busy() -> HttpResponse {
    HttpResponse::ServiceUnavailable()
        .insert_header((header::RETRY_AFTER, BUSY_RETRY_AFTER_SECS.to_string()))
        .content_type("text/plain; charset=utf-8")
        .body("too many downloads in progress, retry shortly\n")
}

fn not_ready() -> HttpResponse {
    HttpResponse::ServiceUnavailable()
        .insert_header((header::RETRY_AFTER, RETRY_AFTER_SECS.to_string()))
        .content_type("text/plain; charset=utf-8")
        .body("this repository is being prepared, retry shortly\n")
}

/// Public shelves are open to anyone; private ones need a read token as
/// the HTTP Basic password.
async fn authorize(req: &HttpRequest, ctx: &RepoContext, shelf: &Shelf) -> Result<(), ApiError> {
    let subject = crate::tokens::repository_subject(req, &**ctx.repo).await?;
    for object in [Object::Shelf(shelf.id), Object::Instance] {
        if ctx.rbac.allows(subject, object, GrantLevel::Read).await {
            return Ok(());
        }
    }
    Err(ApiError::unauthorized_basic("authentication required"))
}

/// The SHA-256 a content-addressed path is named after, if it is one:
/// `…/by-hash/SHA256/<sha256>` or `repodata/<sha256>-<name>`.
fn content_addressed(format: ShelfFormat, path: &str) -> Option<&str> {
    let candidate = if let Some((_, hash)) = path.rsplit_once("/by-hash/SHA256/") {
        hash
    } else if format == ShelfFormat::Fdroid {
        path.strip_suffix("-index-v2.json")?
    } else {
        let name = path.strip_prefix("repodata/")?;
        name.split_once('-')?.0
    };
    is_sha256(candidate).then_some(candidate)
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The file `sha` as a source the shelf aggregates publishes it, with that
/// source: a shelf's readers never reach files of other shelves by their
/// hash, and the file is fetched as that source's, never as another's.
/// Only a file the current indexes of the shelf list, or that a source's
/// rules select now (enabled, format, channel and prereleases, patterns,
/// kept releases), or else that an older snapshot or environment version
/// of the shelf still lists, is served. Each step is cached: legitimate
/// requests stop at the first.
async fn shelf_asset(
    ctx: &RepoContext,
    shelf: &Shelf,
    format: PackageFormat,
    sha: &str,
    prefer_proven: bool,
) -> Result<Option<(Asset, Source)>, ApiError> {
    let Some(digest) = digest(sha) else {
        return Ok(None);
    };
    let holders: std::collections::HashSet<_> = ctx
        .repo
        .asset_origins(&[sha.to_owned()])
        .await?
        .into_iter()
        .map(|o| o.source_id)
        .collect();
    let sources: Vec<Source> = shelf_core::shelf::shelf_sources(shelf, &**ctx.repo, &**ctx.repo)
        .await?
        .into_iter()
        .filter(|s| holders.contains(&s.id))
        .collect();
    if sources.is_empty() {
        return Ok(None);
    }
    let (listed, memoised) = listed_now(ctx, shelf, &digest, false).await?;
    let sources = if listed {
        sources
    } else {
        let mut selecting = Vec::new();
        for source in sources.iter() {
            if selected(ctx, source, format).await?.contains(&digest) {
                selecting.push(source.id);
            }
        }
        if !selecting.is_empty() {
            sources
                .into_iter()
                .filter(|s| selecting.contains(&s.id))
                .collect()
        } else if (memoised && listed_now(ctx, shelf, &digest, true).await?.0)
            || listed_kept(ctx, shelf, &digest).await?
        {
            sources
        } else {
            return Ok(None);
        }
    };
    let ids: Vec<_> = sources.iter().map(|s| s.id).collect();
    // With `prefer_proven`, a source that verified the cached file first:
    // another one listing the same digest may not give that file.
    let mut proven = Vec::new();
    if prefer_proven {
        let proofs: std::collections::HashSet<CacheOrigin> = ctx
            .repo
            .list_cache_proofs(&[sha.to_owned()])
            .await?
            .into_iter()
            .map(|(_, origin)| origin)
            .collect();
        proven = sources
            .iter()
            .filter(|s| proofs.contains(&CacheOrigin::from(*s)))
            .map(|s| s.id)
            .collect();
    }
    let mut found = None;
    if !proven.is_empty() {
        found = ctx.repo.find_asset_by_sha256(format, sha, &proven).await?;
    }
    if found.is_none() {
        found = ctx.repo.find_asset_by_sha256(format, sha, &ids).await?;
    }
    let Some((asset, source_id)) = found else {
        return Ok(None);
    };
    Ok(sources
        .into_iter()
        .find(|s| s.id == source_id)
        .map(|source| (asset, source)))
}

type Digest = [u8; 32];

fn digest(hex: &str) -> Option<Digest> {
    let mut out = [0; 32];
    if hex.len() != 64 {
        return None;
    }
    for (byte, pair) in out.iter_mut().zip(hex.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

/// Package digests each index lists, by the index's blob digest (a blob
/// never changes); the oldest index goes first when full.
#[derive(Default)]
struct ListedCache {
    lists: std::collections::HashMap<Digest, std::sync::Arc<std::collections::HashSet<Digest>>>,
    order: std::collections::VecDeque<Digest>,
    hashes: usize,
}

/// Indexes, and package digests over all of them, [`LISTED`] holds.
const LISTED_INDEXES: usize = 4096;
const LISTED_HASHES: usize = 1 << 20;

static LISTED: std::sync::LazyLock<std::sync::Mutex<ListedCache>> =
    std::sync::LazyLock::new(Default::default);

/// How long the scan of a shelf's older indexes, and a source's selected
/// digests, are reused.
const MEMO_TTL: std::time::Duration = std::time::Duration::from_secs(30);

type Memo<K, V> =
    std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<K, (std::time::Instant, V)>>>;

/// Index files of every snapshot and environment version of a shelf.
static KEPT: Memo<uuid::Uuid, std::sync::Arc<Vec<(String, String)>>> =
    std::sync::LazyLock::new(Default::default);

/// Index files of the current snapshots and environment versions of a
/// shelf.
static CURRENT: Memo<uuid::Uuid, std::sync::Arc<Vec<(String, String)>>> =
    std::sync::LazyLock::new(Default::default);

/// Digests no snapshot or environment version of a shelf listed.
static UNLISTED: Memo<(uuid::Uuid, Digest), ()> = std::sync::LazyLock::new(Default::default);

/// Digests a source selects in a format, with the source's `updated_at`.
static SELECTED: Memo<(uuid::Uuid, String), Selection> = std::sync::LazyLock::new(Default::default);

/// The source's `updated_at` and its recipe's, then the digests.
type Selection = (
    (
        chrono::DateTime<chrono::Utc>,
        Option<chrono::DateTime<chrono::Utc>>,
    ),
    std::sync::Arc<std::collections::HashSet<Digest>>,
);

/// Memo entries kept, by kind: they start over when full.
const MEMO_ENTRIES: usize = 4096;

fn memo_get<K: std::hash::Hash + Eq, V: Clone>(memo: &Memo<K, V>, key: &K) -> Option<V> {
    memo.lock()
        .expect("memo lock")
        .get(key)
        .filter(|(at, _)| at.elapsed() < MEMO_TTL)
        .map(|(_, v)| v.clone())
}

fn memo_put<K: std::hash::Hash + Eq, V>(memo: &Memo<K, V>, key: K, value: V) {
    let mut memo = memo.lock().expect("memo lock");
    if memo.len() >= MEMO_ENTRIES {
        memo.retain(|_, (at, _)| at.elapsed() < MEMO_TTL);
        if memo.len() >= MEMO_ENTRIES {
            memo.clear();
        }
    }
    memo.insert(key, (std::time::Instant::now(), value));
}

/// Whether the index at `path`, blob `blob`, lists `sha`.
async fn index_lists(
    ctx: &RepoContext,
    path: &str,
    blob: &str,
    sha: &Digest,
) -> Result<bool, ApiError> {
    let Some(key) = digest(blob) else {
        return Ok(false);
    };
    let known = LISTED.lock().expect("listed lock").lists.get(&key).cloned();
    if let Some(list) = known {
        return Ok(list.contains(sha));
    }
    let Some(hashes) = ctx
        .repo
        .blob(blob)
        .await?
        .and_then(|bytes| shelf_formats::listed_hashes(path, &bytes))
    else {
        log::warn!("index {path} (blob {blob}) cannot be read");
        return Ok(false);
    };
    let list: std::collections::HashSet<Digest> = hashes.iter().filter_map(|h| digest(h)).collect();
    let found = list.contains(sha);
    let mut cache = LISTED.lock().expect("listed lock");
    if !cache.lists.contains_key(&key) {
        cache.hashes += list.len();
        cache.lists.insert(key, std::sync::Arc::new(list));
        cache.order.push_back(key);
        while cache.lists.len() > LISTED_INDEXES || cache.hashes > LISTED_HASHES {
            let Some(oldest) = cache.order.pop_front() else {
                break;
            };
            if let Some(gone) = cache.lists.remove(&oldest) {
                cache.hashes -= gone.len();
            }
        }
    }
    Ok(found)
}

fn index_files(files: &std::collections::BTreeMap<String, String>) -> Vec<(String, String)> {
    let suffixes = shelf_formats::index_suffixes();
    files
        .iter()
        .filter(|(path, _)| suffixes.iter().any(|s| path.ends_with(s.as_str())))
        .map(|(path, blob)| (path.clone(), blob.clone()))
        .collect()
}

/// Whether the current snapshot of a channel, or the current version of
/// an environment, of the shelf lists `sha`.
/// Their list is memoised unless `fresh`; the answer says whether the
/// memoised list was used, which a publication since may have outdated.
async fn listed_now(
    ctx: &RepoContext,
    shelf: &Shelf,
    sha: &Digest,
    fresh: bool,
) -> Result<(bool, bool), ApiError> {
    let memoised = if fresh {
        None
    } else {
        memo_get(&CURRENT, &shelf.id)
    };
    let from_memo = memoised.is_some();
    let indexes = match memoised {
        Some(indexes) => indexes,
        None => {
            let mut indexes = Vec::new();
            for channel in Channel::ALL.iter().copied() {
                if let Some(snapshot) = ctx.repo.current_snapshot(shelf.id, channel).await? {
                    indexes.extend(index_files(&snapshot.files));
                }
            }
            for env in ctx.repo.list_environments(shelf.id).await? {
                if let Some(version) = ctx.repo.environment_versions(env.id, 1).await?.pop() {
                    indexes.extend(index_files(&version.files));
                }
            }
            let indexes = std::sync::Arc::new(indexes);
            memo_put(&CURRENT, shelf.id, std::sync::Arc::clone(&indexes));
            indexes
        }
    };
    for (path, blob) in indexes.iter() {
        if index_lists(ctx, path, blob, sha).await? {
            return Ok((true, from_memo));
        }
    }
    Ok((false, from_memo))
}

/// Whether an older snapshot or environment version of the shelf lists
/// `sha`: a file its rules no longer select stays served while a client
/// may hold an index naming it.
/// A digest none lists is remembered as such for a while, so that
/// requests for it do not read indexes again and again.
async fn listed_kept(ctx: &RepoContext, shelf: &Shelf, sha: &Digest) -> Result<bool, ApiError> {
    if memo_get(&UNLISTED, &(shelf.id, *sha)).is_some() {
        return Ok(false);
    }
    let indexes = match memo_get(&KEPT, &shelf.id) {
        Some(indexes) => indexes,
        None => {
            let suffixes = shelf_formats::index_suffixes();
            let suffixes: Vec<&str> = suffixes.iter().map(String::as_str).collect();
            let indexes =
                std::sync::Arc::new(ctx.repo.listed_files(Some(shelf.id), &suffixes).await?);
            memo_put(&KEPT, shelf.id, std::sync::Arc::clone(&indexes));
            indexes
        }
    };
    for (path, blob) in indexes.iter() {
        if index_lists(ctx, path, blob, sha).await? {
            return Ok(true);
        }
    }
    memo_put(&UNLISTED, (shelf.id, *sha), ());
    Ok(false)
}

/// The digests `source` selects in `format`, in either channel.
async fn selected(
    ctx: &RepoContext,
    source: &Source,
    format: PackageFormat,
) -> Result<std::sync::Arc<std::collections::HashSet<Digest>>, ApiError> {
    use shelf_core::repository::RecipeRepository;
    let key = (source.id, format.as_str().to_owned());
    // A recipe change (its built packages) leaves the source as it was;
    // its date alone, as a stored recipe may no longer parse.
    let recipe = ctx.repo.recipe_updated_at(source.id).await?;
    let version = (source.updated_at, recipe);
    if let Some((seen, digests)) = memo_get(&SELECTED, &key)
        && seen == version
    {
        return Ok(digests);
    }
    let releases = ctx.repo.list_releases(source.id).await?;
    let digests: std::collections::HashSet<Digest> = Channel::ALL
        .iter()
        .flat_map(|channel| shelf_core::shelf::select(source, &releases, format, *channel))
        .filter_map(|s| digest(&s.asset.sha256))
        .collect();
    let digests = std::sync::Arc::new(digests);
    memo_put(&SELECTED, key, (version, std::sync::Arc::clone(&digests)));
    Ok(digests)
}

/// `pool/<xx>/<sha256>/<file name>`: the package file, from the binary
/// cache (downloaded from the forge on its first request).
async fn pool(
    req: &HttpRequest,
    ctx: &RepoContext,
    shelf: &Shelf,
    rest: &str,
) -> Result<HttpResponse, ApiError> {
    let format = shelf.format;
    let mut parts = rest.splitn(3, '/');
    let (Some(prefix), Some(sha), Some(_name)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(not_found());
    };
    if !is_sha256(sha) || prefix.len() != 2 || !sha.starts_with(prefix) {
        return Err(not_found());
    }
    // Authorized for this shelf: serve only the files of its sources.
    let (asset, source) = shelf_asset(ctx, shelf, format.package_format(), sha, true)
        .await?
        .ok_or_else(not_found)?;
    let origin = SourceOrigin::from(&source);
    let etag = format!("\"{sha}\"");
    let cached_at = ctx
        .cache
        .cached_at(&origin, &asset)
        .await
        .map_err(cache_error)?;
    let headers = |resp: &mut actix_web::HttpResponseBuilder| {
        resp.insert_header((header::CONTENT_TYPE, package_content_type(format)))
            .insert_header((header::ETAG, etag.clone()))
            .insert_header((header::ACCEPT_RANGES, "bytes"))
            .insert_header((header::CACHE_CONTROL, "public, max-age=31536000, immutable"));
        if let Some(at) = cached_at {
            resp.insert_header(header::LastModified(std::time::SystemTime::from(at).into()));
        }
    };

    // The file never changes: a matching ETag is all a client needs.
    if if_none_match(req, &etag) {
        let mut resp = HttpResponse::NotModified();
        headers(&mut resp);
        return Ok(resp.finish());
    }
    let range = match requested_range(req, &etag, asset.size) {
        RangeRequest::Whole => None,
        RangeRequest::Part(range) => Some(range),
        RangeRequest::Unsatisfiable => {
            return Ok(HttpResponse::RangeNotSatisfiable()
                .insert_header((header::CONTENT_RANGE, format!("bytes */{}", asset.size)))
                .finish());
        }
    };
    // HEAD tells the size without downloading anything.
    if req.method() == actix_web::http::Method::HEAD {
        let mut resp = HttpResponse::Ok();
        headers(&mut resp);
        return Ok(resp.no_chunking(asset.size).finish());
    }
    let client = req
        .app_data::<web::Data<crate::auth::AuthSettings>>()
        .map(|s| crate::handlers::auth::client_address(req, s.trust_proxy));
    let served = match ctx
        .cache
        .serve_range_for(
            &origin,
            &asset,
            range.clone().unwrap_or(0..asset.size),
            client.as_deref(),
        )
        .await
    {
        Err(e @ (CacheError::Busy | CacheError::NoSpace { .. })) => {
            log::warn!("refusing a download: {e}");
            return Ok(busy());
        }
        Err(CacheError::Backoff(secs)) => {
            return Err(ApiError::Busy(
                "this file failed lately, retry later".into(),
                secs,
            ));
        }
        other => other.map_err(cache_error)?,
    };
    let mut resp = match range {
        Some(r) => {
            let mut resp = HttpResponse::PartialContent();
            resp.insert_header((
                header::CONTENT_RANGE,
                format!("bytes {}-{}/{}", r.start, r.end - 1, asset.size),
            ));
            resp
        }
        None => HttpResponse::Ok(),
    };
    headers(&mut resp);
    resp.insert_header(("X-Cache", if served.hit { "HIT" } else { "MISS" }));
    let length = served.range.end - served.range.start;
    Ok(resp.no_chunking(length).streaming(served.body))
}

fn cache_error(e: CacheError) -> ApiError {
    match e {
        CacheError::Storage(e) if e.retry_after().is_some() => {
            let secs = e.retry_after().unwrap_or(1);
            ApiError::Busy(e.to_string(), secs)
        }
        CacheError::Forge(shelf_forge::ForgeError::NotFound) => {
            ApiError::BadGateway("the forge no longer has this file".into())
        }
        CacheError::Forge(e) => {
            ApiError::BadGateway(format!("the forge could not provide the file: {e}"))
        }
        e @ (CacheError::Size { .. } | CacheError::Open(_) | CacheError::Timeout) => {
            ApiError::BadGateway(e.to_string())
        }
        other => ApiError::Internal(other.to_string()),
    }
}

fn if_none_match(req: &HttpRequest, etag: &str) -> bool {
    req.headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"))
}

#[derive(Debug, PartialEq, Eq)]
enum RangeRequest {
    Whole,
    Part(std::ops::Range<u64>),
    Unsatisfiable,
}

/// One byte range (`bytes=a-b`, `bytes=a-`, `bytes=-n`) within `size`. Several
/// ranges, another unit, a malformed header or an `If-Range` that does not
/// match: the whole file, as RFC 9110 allows.
fn requested_range(req: &HttpRequest, etag: &str, size: u64) -> RangeRequest {
    let Some(value) = req
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
    else {
        return RangeRequest::Whole;
    };
    if let Some(if_range) = req
        .headers()
        .get(header::IF_RANGE)
        .and_then(|v| v.to_str().ok())
        && if_range.trim() != etag
    {
        return RangeRequest::Whole;
    }
    parse_range(value, size)
}

fn parse_range(value: &str, size: u64) -> RangeRequest {
    let Some(spec) = value.trim().strip_prefix("bytes=") else {
        return RangeRequest::Whole;
    };
    if spec.contains(',') {
        return RangeRequest::Whole;
    }
    let Some((start, end)) = spec.trim().split_once('-') else {
        return RangeRequest::Whole;
    };
    let parse = |s: &str| s.trim().parse::<u64>().ok();
    let range = match (start.trim().is_empty(), end.trim().is_empty()) {
        // bytes=-n: the last n bytes.
        (true, false) => match parse(end) {
            Some(0) | None => return RangeRequest::Unsatisfiable,
            Some(n) => size.saturating_sub(n)..size,
        },
        (false, true) => match parse(start) {
            Some(a) => a..size,
            None => return RangeRequest::Whole,
        },
        (false, false) => match (parse(start), parse(end)) {
            (Some(a), Some(b)) if a <= b => a..(b + 1).min(size),
            _ => return RangeRequest::Whole,
        },
        (true, true) => return RangeRequest::Whole,
    };
    if range.start >= size || range.is_empty() {
        RangeRequest::Unsatisfiable
    } else {
        RangeRequest::Part(range)
    }
}

fn package_content_type(format: ShelfFormat) -> &'static str {
    match format {
        ShelfFormat::Apt => "application/vnd.debian.binary-package",
        ShelfFormat::Rpm => "application/x-rpm",
        ShelfFormat::Fdroid => "application/vnd.android.package-archive",
        ShelfFormat::Alpine | ShelfFormat::Arch => "application/octet-stream",
        ShelfFormat::AppImage => "application/vnd.appimage",
    }
}

fn content_type(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name.ends_with(".gz") {
        "application/gzip"
    } else if name.ends_with(".xml") {
        "application/xml"
    } else if name.ends_with(".asc") || name == "Release.gpg" {
        "application/pgp-signature"
    } else if name.ends_with(".jar") {
        "application/java-archive"
    } else if name.ends_with(".json") {
        "application/json"
    } else {
        "text/plain; charset=utf-8"
    }
}

/// An index fetched apart from its detached signature (`repomd.xml` and
/// `repomd.xml.asc`, `Release` and `Release.gpg`, a pacman `.db` and its
/// `.sig`): revalidated on every use, so a cache never pairs one with the
/// other of another publication.
fn signed_apart(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    matches!(
        name,
        "Release" | "Release.gpg" | "repomd.xml" | "repomd.xml.asc"
    ) || name.ends_with(".db")
        || name.ends_with(".db.sig")
}

/// HTTP dates have a one-second resolution: compare at that precision.
fn whole_seconds(t: std::time::SystemTime) -> std::time::SystemTime {
    let secs = t
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)
}

/// A file about to be served, and what its caching headers say.
struct Served<'a> {
    path: &'a str,
    sha: &'a str,
    immutable: bool,
    /// When the snapshot serving it was published (`Last-Modified`).
    modified: std::time::SystemTime,
}

impl Served<'_> {
    fn etag(&self) -> String {
        format!("\"{}\"", self.sha)
    }

    fn headers(&self, resp: &mut actix_web::HttpResponseBuilder) {
        let cache = if self.immutable {
            "public, max-age=31536000, immutable".to_owned()
        } else if signed_apart(self.path) {
            "no-cache".to_owned()
        } else {
            format!("public, max-age={MUTABLE_MAX_AGE}")
        };
        resp.insert_header((header::ETAG, self.etag()))
            .insert_header((header::CACHE_CONTROL, cache))
            .insert_header(header::LastModified(self.modified.into()));
    }

    /// `304` when the client's copy is current: by ETag, else (apt) by date.
    fn not_modified(&self, req: &HttpRequest) -> Option<HttpResponse> {
        let etag = self.etag();
        let current = match req.headers().get(header::IF_NONE_MATCH) {
            Some(v) => v
                .to_str()
                .ok()
                .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*")),
            None => req
                .get_header::<header::IfModifiedSince>()
                .is_some_and(|since| {
                    whole_seconds(self.modified) <= std::time::SystemTime::from(since.0)
                }),
        };
        current.then(|| {
            let mut resp = HttpResponse::NotModified();
            self.headers(&mut resp);
            resp.finish()
        })
    }

    fn response(&self, bytes: Vec<u8>) -> HttpResponse {
        let mut resp = HttpResponse::Ok();
        self.headers(&mut resp);
        resp.insert_header((
            header::CONTENT_TYPE,
            HeaderValue::from_static(content_type(self.path)),
        ))
        .body(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_cut_off_asks_to_retry_later() {
        let e = CacheError::Storage(shelf_storage::StorageError::Unavailable(
            std::time::Duration::from_millis(1500),
        ));
        assert!(matches!(cache_error(e), ApiError::Busy(_, 2)));
    }

    #[test]
    fn content_addressed_paths_name_their_hash() {
        let h = "a".repeat(64);
        assert_eq!(
            content_addressed(
                ShelfFormat::Apt,
                &format!("dists/stable/main/binary-amd64/by-hash/SHA256/{h}")
            ),
            Some(h.as_str())
        );
        assert_eq!(
            content_addressed(ShelfFormat::Rpm, &format!("repodata/{h}-primary.xml.gz")),
            Some(h.as_str())
        );
        assert_eq!(
            content_addressed(ShelfFormat::Fdroid, &format!("{h}-index-v2.json")),
            Some(h.as_str())
        );
        assert_eq!(
            content_addressed(ShelfFormat::Fdroid, "index-v2.json"),
            None
        );
        assert_eq!(
            content_addressed(ShelfFormat::Apt, &format!("{h}-index-v2.json")),
            None
        );
        assert_eq!(
            content_addressed(ShelfFormat::Fdroid, &format!("x/{h}-index-v2.json")),
            None
        );
        assert_eq!(
            content_addressed(ShelfFormat::Rpm, "repodata/repomd.xml"),
            None
        );
        assert_eq!(
            content_addressed(ShelfFormat::Apt, "dists/stable/by-hash/SHA256/../InRelease"),
            None
        );
        assert_eq!(
            content_addressed(ShelfFormat::Rpm, &format!("repodata/{}-x", "A".repeat(64))),
            None
        );
    }

    #[test]
    fn indexes_signed_apart_are_revalidated() {
        let cache = |path: &str| {
            let served = Served {
                path,
                sha: "s",
                immutable: false,
                modified: std::time::SystemTime::now(),
            };
            let mut b = HttpResponse::Ok();
            served.headers(&mut b);
            b.finish()
                .headers()
                .get("cache-control")
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        };
        for path in [
            "repodata/repomd.xml",
            "repodata/repomd.xml.asc",
            "dists/stable/Release",
            "dists/stable/Release.gpg",
            "x86_64/forgeshelf.db",
            "x86_64/forgeshelf.db.sig",
        ] {
            assert_eq!(cache(path), "no-cache", "{path}");
        }
        for path in [
            "dists/stable/InRelease",
            "entry.jar",
            "x86_64/APKINDEX.tar.gz",
        ] {
            assert_eq!(
                cache(path),
                format!("public, max-age={MUTABLE_MAX_AGE}"),
                "{path}"
            );
        }
    }

    #[test]
    fn last_modified_round_trips_through_if_modified_since() {
        use actix_web::test::TestRequest;
        let modified = std::time::SystemTime::now();
        let served = Served {
            path: "x",
            sha: "s",
            immutable: false,
            modified,
        };
        let mut b = HttpResponse::Ok();
        served.headers(&mut b);
        let resp = b.finish();
        let lm = resp
            .headers()
            .get("last-modified")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let req = TestRequest::default()
            .insert_header(("if-modified-since", lm.as_str()))
            .to_http_request();
        assert!(served.not_modified(&req).is_some());
    }

    #[test]
    fn byte_ranges_are_parsed_like_rfc_9110() {
        use RangeRequest::*;
        assert_eq!(parse_range("bytes=0-99", 1000), Part(0..100));
        assert_eq!(parse_range("bytes=900-", 1000), Part(900..1000));
        assert_eq!(parse_range("bytes=-100", 1000), Part(900..1000));
        assert_eq!(parse_range("bytes=-5000", 1000), Part(0..1000));
        assert_eq!(parse_range("bytes=990-2000", 1000), Part(990..1000));
        assert_eq!(parse_range("bytes=1000-", 1000), Unsatisfiable);
        assert_eq!(parse_range("bytes=-0", 1000), Unsatisfiable);
        assert_eq!(parse_range("bytes=0-1,5-6", 1000), Whole);
        assert_eq!(parse_range("items=0-1", 1000), Whole);
        assert_eq!(parse_range("bytes=9-1", 1000), Whole);
    }

    #[test]
    fn content_types_follow_the_file_kind() {
        assert_eq!(
            content_type("dists/stable/Release.gpg"),
            "application/pgp-signature"
        );
        assert_eq!(
            content_type("repodata/repomd.xml.asc"),
            "application/pgp-signature"
        );
        assert_eq!(content_type("repodata/repomd.xml"), "application/xml");
        assert_eq!(
            content_type("dists/stable/main/binary-amd64/Packages.gz"),
            "application/gzip"
        );
        assert_eq!(
            content_type("dists/stable/InRelease"),
            "text/plain; charset=utf-8"
        );
    }
}
