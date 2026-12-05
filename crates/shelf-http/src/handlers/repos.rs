//! The package repositories clients use: `/apt/…`, `/rpm/{channel}/…`, and
//! the same under `/s/{shelf}/` for any shelf (`/apt` and `/rpm` serve the
//! `default` shelf).
//!
//! Metadata comes from the current snapshot of the channel. Content-addressed
//! paths (`by-hash`, `repodata/<sha256>-…`) are also served from its recent
//! snapshots, so a client holding an older `InRelease` or `repomd.xml` never
//! fails midway.
//! Package files redirect to the forge until the binary cache takes over.

use actix_web::http::header::{self, HeaderValue};
use actix_web::{HttpRequest, HttpResponse, web};
use shelf_core::access::Object;
use shelf_core::model::{Channel, GrantLevel, ShelfFormat};
use shelf_core::repository::{ReleaseRepository, ShelfRepository, SnapshotRepository};
use shelf_core::shelf::Shelf;
use shelf_persistence::SeaOrmRepository;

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
}

/// `GET|HEAD /apt/{tail}`
pub async fn apt(
    req: HttpRequest,
    tail: web::Path<String>,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
) -> Result<HttpResponse, ApiError> {
    let ctx = RepoContext { repo, rbac, key };
    serve(&req, &ctx, ShelfFormat::Apt, "default", &tail).await
}

/// `GET|HEAD /rpm/{tail}`
pub async fn rpm(
    req: HttpRequest,
    tail: web::Path<String>,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
) -> Result<HttpResponse, ApiError> {
    let ctx = RepoContext { repo, rbac, key };
    serve(&req, &ctx, ShelfFormat::Rpm, "default", &tail).await
}

/// `GET|HEAD /s/{shelf}/{apt|rpm}/{tail}`
pub async fn shelf(
    req: HttpRequest,
    path: web::Path<(String, String, String)>,
    repo: web::Data<SeaOrmRepository>,
    rbac: web::Data<Rbac>,
    key: web::Data<InstanceKey>,
) -> Result<HttpResponse, ApiError> {
    let (slug, format, tail) = path.into_inner();
    let format = match format.as_str() {
        "apt" => ShelfFormat::Apt,
        "rpm" => ShelfFormat::Rpm,
        _ => return Err(not_found()),
    };
    let ctx = RepoContext { repo, rbac, key };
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
                return pool(ctx, format, rest).await;
            }
            let rest = tail.strip_prefix("dists/").ok_or_else(not_found)?;
            let (channel, _) = rest.split_once('/').ok_or_else(not_found)?;
            (channel, tail)
        }
        // <channel>/repodata/… and <channel>/pool/…
        ShelfFormat::Rpm => {
            let (channel, rest) = tail.split_once('/').ok_or_else(not_found)?;
            if let Some(rest) = rest.strip_prefix("pool/") {
                return pool(ctx, format, rest).await;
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
    let bytes = ctx.repo.blob(&sha).await?.ok_or_else(not_found)?;
    Ok(file_response(req, path, &sha, immutable, bytes))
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

/// `pool/<xx>/<sha256>/<file name>`: the package file, from the forge for
/// now (lazy cache in phase 4).
async fn pool(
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
    Ok(HttpResponse::Found()
        .insert_header((header::LOCATION, asset.download_url))
        .finish())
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

fn file_response(
    req: &HttpRequest,
    path: &str,
    sha: &str,
    immutable: bool,
    bytes: Vec<u8>,
) -> HttpResponse {
    let etag = format!("\"{sha}\"");
    let cache = if immutable {
        "public, max-age=31536000, immutable".to_owned()
    } else {
        format!("public, max-age={MUTABLE_MAX_AGE}")
    };
    let not_modified = req
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag || t.trim() == "*"));
    let mut resp = if not_modified {
        HttpResponse::NotModified()
    } else {
        HttpResponse::Ok()
    };
    resp.insert_header((header::ETAG, etag))
        .insert_header((header::CACHE_CONTROL, cache));
    if not_modified {
        return resp.finish();
    }
    resp.insert_header((
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(path)),
    ))
    .body(bytes)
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
