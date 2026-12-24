//! Binary cache statistics: usage against its limits, hit rate since the
//! start, and the cached packages by number of hits. A package is named
//! after a source that verified it, never after one only claiming its
//! digest.

use std::collections::{HashMap, HashSet};

use actix_web::web;
use chrono::{DateTime, Utc};
use serde::Serialize;
use shelf_core::access::Object;
use shelf_core::cache::{CacheOrigin, CachePolicy};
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
    /// File name, when an asset of a source that verified these bytes
    /// still points at them.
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
    let sources = repo.list_sources().await?;
    let proven: HashSet<(String, Uuid)> = {
        let by_origin: HashMap<CacheOrigin, Uuid> = sources
            .iter()
            .map(|s| {
                let origin = CacheOrigin {
                    forge_id: s.forge_id,
                    owner: s.owner.clone(),
                    repo: s.repo.clone(),
                };
                (origin, s.id)
            })
            .collect();
        repo.list_cache_proofs(&shas)
            .await?
            .into_iter()
            .filter_map(|(sha, origin)| by_origin.get(&origin).map(|id| (sha, *id)))
            .collect()
    };
    // Oldest first: the newest asset of a hash wins.
    let mut origins: HashMap<String, (String, Uuid)> = HashMap::new();
    for o in repo.asset_origins(&shas).await? {
        if proven.contains(&(o.sha256.clone(), o.source_id)) {
            origins.insert(o.sha256, (o.name, o.source_id));
        }
    }
    let sources: HashMap<Uuid, (String, String)> = sources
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
