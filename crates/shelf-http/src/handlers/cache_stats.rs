//! Binary cache statistics: usage against its limits, hit rate since the
//! start, and the cached packages by number of hits.

use std::collections::HashMap;

use actix_web::web;
use chrono::{DateTime, Utc};
use serde::Serialize;
use shelf_core::access::Object;
use shelf_core::cache::CachePolicy;
use shelf_core::model::GrantLevel;
use shelf_core::repository::{CacheRepository, ReleaseRepository, SourceRepository};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::cache::PackageCache;
use crate::handlers::error::ApiError;
use crate::rbac::Rbac;

/// Packages listed, most requested first.
const TOP: usize = 100;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceRef {
    id: Uuid,
    owner: String,
    repo: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedPackage {
    sha256: String,
    /// File name, when an asset still points at these bytes.
    name: Option<String>,
    source: Option<SourceRef>,
    size: u64,
    /// Requests served from the cache.
    hits: u64,
    cached_at: DateTime<Utc>,
    last_access_at: DateTime<Utc>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counters {
    hits: u64,
    downloads: u64,
    joined: u64,
    /// Share of requests served from the cache; null before any request.
    hit_rate: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheStats {
    files: u64,
    bytes: u64,
    max_bytes: Option<u64>,
    max_idle_days: Option<i64>,
    downloads_in_flight: usize,
    /// Since the server started.
    since_start: Counters,
    packages: Vec<CachedPackage>,
}

/// `GET /api/v1/cache`
pub async fn get(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    cache: web::Data<PackageCache>,
    policy: web::Data<CachePolicy>,
) -> Result<web::Json<CacheStats>, ApiError> {
    auth.require(&rbac, &[Object::Instance], GrantLevel::Read)
        .await?;
    let mut entries = repo.list_cache_entries().await?;
    let (files, bytes) = (entries.len() as u64, entries.iter().map(|e| e.size).sum());
    entries.sort_by(|a, b| {
        b.hit_count
            .cmp(&a.hit_count)
            .then(b.last_access_at.cmp(&a.last_access_at))
    });
    entries.truncate(TOP);

    let shas: Vec<String> = entries.iter().map(|e| e.sha256.clone()).collect();
    let origins: HashMap<String, (String, Uuid)> = repo
        .asset_origins(&shas)
        .await?
        .into_iter()
        .map(|o| (o.sha256, (o.name, o.source_id)))
        .collect();
    let sources: HashMap<Uuid, (String, String)> = repo
        .list_sources()
        .await?
        .into_iter()
        .map(|s| (s.id, (s.owner, s.repo)))
        .collect();

    let c = cache.counters();
    let requests = c.hits + c.downloads + c.joined;
    Ok(web::Json(CacheStats {
        files,
        bytes,
        max_bytes: policy.max_bytes,
        max_idle_days: policy.max_idle.map(|d| d.num_days()),
        downloads_in_flight: cache.downloads_in_flight(),
        since_start: Counters {
            hits: c.hits,
            downloads: c.downloads,
            joined: c.joined,
            #[allow(clippy::cast_precision_loss)]
            hit_rate: (requests > 0).then(|| c.hits as f64 / requests as f64),
        },
        packages: entries
            .into_iter()
            .map(|e| {
                let origin = origins.get(&e.sha256);
                CachedPackage {
                    name: origin.map(|(name, _)| name.clone()),
                    source: origin.and_then(|(_, id)| {
                        sources.get(id).map(|(owner, repo)| SourceRef {
                            id: *id,
                            owner: owner.clone(),
                            repo: repo.clone(),
                        })
                    }),
                    sha256: e.sha256,
                    size: e.size,
                    hits: e.hit_count,
                    cached_at: e.created_at,
                    last_access_at: e.last_access_at,
                }
            })
            .collect(),
    }))
}
