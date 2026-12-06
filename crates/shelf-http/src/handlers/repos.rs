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
use shelf_core::model::{Channel, GrantLevel, ShelfFormat};
use shelf_core::repository::{ReleaseRepository, ShelfRepository, SnapshotRepository};
use shelf_core::shelf::Shelf;
use shelf_persistence::SeaOrmRepository;

use crate::cache::{CacheError, PackageCache};
use crate::handlers::error::ApiError;
use crate::rbac::Rbac;
use crate::signing::InstanceKey;

/// Clients retry after this when a channel is not published yet.
const RETRY_AFTER_SECS: u32 = 60;
/// Snapshots of a channel whose content-addressed files stay reachable after
/// a switch, for clients still holding an older index.
const RECENT_SNAPSHOTS: u64 = 20;
/// Mutable entry points (`InRelease`, `repomd.xml`…): short client cache.
const MUTABLE_MAX_AGE: u32 = 60;

pub struct RepoContext {
    pub repo: web::Data<SeaOrmRepository>,
    pub rbac: web::Data<Rbac>,
    pub key: web::Data<InstanceKey>,
    pub cache: web::Data<PackageCache>,
}

/// `GET|HEAD /apt/{tail}`
pub async fn apt(
    req: HttpRequest,
    tail: web::Path<String>,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
    cache: web::Data<PackageCache>,
) -> Result<HttpResponse, ApiError> {
    let ctx = RepoContext {
        repo,
        rbac,
        key,
        cache,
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
) -> Result<HttpResponse, ApiError> {
    let ctx = RepoContext {
        repo,
        rbac,
        key,
        cache,
    };
    serve(&req, &ctx, ShelfFormat::Rpm, "default", &tail).await
}

/// `GET|HEAD /s/{shelf}/{apt|rpm}/{tail}`
pub async fn shelf(
    req: HttpRequest,
    path: web::Path<(String, String, String)>,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
    cache: web::Data<PackageCache>,
) -> Result<HttpResponse, ApiError> {
    let (slug, format, tail) = path.into_inner();
    let format = match format.as_str() {
        "apt" => ShelfFormat::Apt,
        "rpm" => ShelfFormat::Rpm,
        _ => return Err(not_found()),
    };
    let ctx = RepoContext {
        repo,
        rbac,
        key,
        cache,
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
        return Ok(HttpResponse::Ok()
            .content_type("application/pgp-keys")
            .body(ctx.key.signer.public_key_armored()));
    }
    authorize(req, ctx, &shelf).await?;
    let (channel, path) = match format {
        // dists/<channel>/… and pool/… share the shelf root.
        ShelfFormat::Apt => {
            if let Some(rest) = tail.strip_prefix("pool/") {
                return pool(req, ctx, format, rest).await;
            }
            let rest = tail.strip_prefix("dists/").ok_or_else(not_found)?;
            let (channel, _) = rest.split_once('/').ok_or_else(not_found)?;
            (channel, tail)
        }
        // <channel>/repodata/… and <channel>/pool/…
        ShelfFormat::Rpm => {
            let (channel, rest) = tail.split_once('/').ok_or_else(not_found)?;
            if let Some(rest) = rest.strip_prefix("pool/") {
                return pool(req, ctx, format, rest).await;
            }
            (channel, rest)
        }
        ShelfFormat::Fdroid => return Err(not_found()),
    };
    let channel: Channel = channel.parse().map_err(|_| not_found())?;

    let Some(snapshot) = ctx.repo.current_snapshot(shelf.id, channel).await? else {
        return Ok(HttpResponse::ServiceUnavailable()
            .insert_header((header::RETRY_AFTER, RETRY_AFTER_SECS.to_string()))
            .content_type("text/plain; charset=utf-8")
            .body("this repository is being prepared, retry shortly\n"));
    };
    let (sha, immutable) = match snapshot.files.get(path) {
        Some(sha) => (sha.clone(), content_addressed(path).is_some()),
        None => {
            // An older index of this very channel may still point there.
            let sha = content_addressed(path).ok_or_else(not_found)?;
            if !ctx
                .repo
                .recently_published(shelf.id, channel, sha, RECENT_SNAPSHOTS)
                .await?
            {
                return Err(not_found());
            }
            (sha.to_owned(), true)
        }
    };
    let served = Served {
        path,
        sha: &sha,
        immutable,
        modified: snapshot.published_at.into(),
    };
    // Conditional requests are answered from the manifest alone, without
    // reading the blob.
    if let Some(resp) = served.not_modified(req) {
        return Ok(resp);
    }
    let bytes = ctx.repo.blob(&sha).await?.ok_or_else(not_found)?;
    Ok(served.response(bytes))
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
fn content_addressed(path: &str) -> Option<&str> {
    let candidate = if let Some((_, hash)) = path.rsplit_once("/by-hash/SHA256/") {
        hash
    } else {
        let name = path.strip_prefix("repodata/")?;
        name.split_once('-')?.0
    };
    is_sha256(candidate).then_some(candidate)
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `pool/<xx>/<sha256>/<file name>`: the package file, from the binary
/// cache (downloaded from the forge on its first request).
async fn pool(
    req: &HttpRequest,
    ctx: &RepoContext,
    format: ShelfFormat,
    rest: &str,
) -> Result<HttpResponse, ApiError> {
    let mut parts = rest.splitn(3, '/');
    let (Some(prefix), Some(sha), Some(_name)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(not_found());
    };
    if !is_sha256(sha) || prefix.len() != 2 || !sha.starts_with(prefix) {
        return Err(not_found());
    }
    let asset = ctx
        .repo
        .find_asset_by_sha256(format.package_format(), sha)
        .await?
        .ok_or_else(not_found)?;
    let mut resp = HttpResponse::Ok();
    resp.insert_header((header::CONTENT_TYPE, package_content_type(format)))
        .insert_header((header::ETAG, format!("\"{sha}\"")))
        .insert_header((header::CACHE_CONTROL, "public, max-age=31536000, immutable"));
    // HEAD tells the size without downloading anything.
    if req.method() == actix_web::http::Method::HEAD {
        return Ok(resp.no_chunking(asset.size).finish());
    }
    let served = ctx.cache.serve(&asset).await.map_err(|e| match e {
        CacheError::Forge(shelf_forge::ForgeError::NotFound) => {
            ApiError::BadGateway("the forge no longer has this file".into())
        }
        CacheError::Forge(e) => {
            ApiError::BadGateway(format!("the forge could not provide the file: {e}"))
        }
        other => ApiError::Internal(other.to_string()),
    })?;
    resp.insert_header(("X-Cache", if served.hit { "HIT" } else { "MISS" }));
    Ok(resp.no_chunking(served.size).streaming(served.body))
}

fn package_content_type(format: ShelfFormat) -> &'static str {
    match format {
        ShelfFormat::Apt => "application/vnd.debian.binary-package",
        ShelfFormat::Rpm => "application/x-rpm",
        ShelfFormat::Fdroid => "application/vnd.android.package-archive",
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
    } else {
        "text/plain; charset=utf-8"
    }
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
    fn content_addressed_paths_name_their_hash() {
        let h = "a".repeat(64);
        assert_eq!(
            content_addressed(&format!(
                "dists/stable/main/binary-amd64/by-hash/SHA256/{h}"
            )),
            Some(h.as_str())
        );
        assert_eq!(
            content_addressed(&format!("repodata/{h}-primary.xml.gz")),
            Some(h.as_str())
        );
        assert_eq!(content_addressed("repodata/repomd.xml"), None);
        assert_eq!(
            content_addressed("dists/stable/by-hash/SHA256/../InRelease"),
            None
        );
        assert_eq!(
            content_addressed(&format!("repodata/{}-x", "A".repeat(64))),
            None
        );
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
