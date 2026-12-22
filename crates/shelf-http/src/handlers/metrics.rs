//! `GET /metrics` (Prometheus) and `GET /ready` (readiness probe). Neither
//! goes through the web front: scrape the backend directly.

use std::fmt::Write as _;

use actix_web::{HttpRequest, HttpResponse, web};
use serde::Serialize;
use sha2::{Digest, Sha256};
use shelf_core::model::{Channel, Visibility};
use shelf_core::repository::{
    CacheRepository, ShelfRepository, SnapshotRepository, SourceRepository,
};
use shelf_persistence::SeaOrmRepository;

use crate::cache::PackageCache;
use crate::handlers::error::ApiError;
use crate::metrics::{HttpMetrics, escape, help, sample};
use crate::task_hub::TaskHub;

/// `FORGESHELF_METRICS_TOKEN`: the Bearer token `/metrics` asks for.
#[derive(Clone, Default)]
pub struct MetricsAccess {
    pub token: Option<String>,
}

fn bearer_matches(req: &HttpRequest, token: &str) -> bool {
    let Some(given) = req
        .headers()
        .get(actix_web::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, given)| given)
    else {
        return false;
    };
    // Digests: the comparison time says nothing about the token.
    Sha256::digest(given.trim().as_bytes()) == Sha256::digest(token.as_bytes())
}

/// `GET /metrics`: with a token configured, 401 without it, and every
/// shelf; otherwise open, and the public shelves only, since slugs name
/// private shelves and the repositories of `/gh/` shelves.
pub async fn get(
    req: HttpRequest,
    access: Option<web::Data<MetricsAccess>>,
    repo: web::Data<SeaOrmRepository>,
    http: web::Data<HttpMetrics>,
    cache: web::Data<PackageCache>,
    hub: web::Data<TaskHub>,
) -> Result<HttpResponse, ApiError> {
    let token = access.as_ref().and_then(|a| a.token.as_deref());
    if let Some(token) = token
        && !bearer_matches(&req, token)
    {
        return Ok(HttpResponse::Unauthorized()
            .insert_header(("WWW-Authenticate", "Bearer realm=\"forgeshelf metrics\""))
            .finish());
    }
    let every_shelf = token.is_some();
    let mut out = String::new();
    help(
        &mut out,
        "forgeshelf_build_info",
        "gauge",
        "Version of the running server.",
    );
    let _ = writeln!(
        out,
        "forgeshelf_build_info{{version=\"{}\"}} 1",
        env!("CARGO_PKG_VERSION")
    );
    http.render(&mut out);

    let c = cache.counters();
    sample(
        &mut out,
        "forgeshelf_cache_hits_total",
        "counter",
        "Package requests served from the cache.",
        c.hits,
    );
    sample(
        &mut out,
        "forgeshelf_cache_downloads_total",
        "counter",
        "Package downloads from the forges.",
        c.downloads,
    );
    sample(
        &mut out,
        "forgeshelf_cache_joined_total",
        "counter",
        "Package requests that joined a download in flight.",
        c.joined,
    );
    sample(
        &mut out,
        "forgeshelf_cache_downloads_in_flight",
        "gauge",
        "Package downloads in progress.",
        cache.downloads_in_flight(),
    );
    let entries = repo.list_cache_entries().await?;
    sample(
        &mut out,
        "forgeshelf_cache_files",
        "gauge",
        "Package files in the cache.",
        entries.len(),
    );
    sample(
        &mut out,
        "forgeshelf_cache_bytes",
        "gauge",
        "Size of the package files in the cache.",
        entries.iter().map(|e| e.size).sum::<u64>(),
    );

    let sources = repo.list_sources().await?;
    sample(
        &mut out,
        "forgeshelf_sources",
        "gauge",
        "Watched repositories.",
        sources.len(),
    );
    sample(
        &mut out,
        "forgeshelf_sources_failing",
        "gauge",
        "Enabled sources whose last poll failed.",
        sources
            .iter()
            .filter(|s| s.enabled && s.last_error.is_some())
            .count(),
    );

    sample(
        &mut out,
        "forgeshelf_tasks_running",
        "gauge",
        "Background tasks running.",
        hub.running().len(),
    );
    help(
        &mut out,
        "forgeshelf_tasks_total",
        "counter",
        "Background tasks finished, by kind and status.",
    );
    for ((kind, status), count) in hub.finished_counts() {
        let _ = writeln!(
            out,
            "forgeshelf_tasks_total{{kind=\"{}\",status=\"{status}\"}} {count}",
            escape(&kind)
        );
    }

    help(
        &mut out,
        "forgeshelf_published_packages",
        "gauge",
        "Packages in the current snapshot of each shelf channel (public shelves only without a metrics token).",
    );
    let mut published_at = String::new();
    for shelf in repo.list_shelves().await? {
        if !every_shelf && shelf.visibility != Visibility::Public {
            continue;
        }
        for channel in Channel::ALL.iter().copied() {
            if let Some(s) = repo.current_snapshot(shelf.id, channel).await? {
                let labels = format!(
                    "format=\"{}\",shelf=\"{}\",channel=\"{}\"",
                    shelf.format.as_str(),
                    escape(&shelf.slug),
                    channel.as_str()
                );
                let _ = writeln!(
                    out,
                    "forgeshelf_published_packages{{{labels}}} {}",
                    s.packages
                );
                let _ = writeln!(
                    published_at,
                    "forgeshelf_published_timestamp_seconds{{{labels}}} {}",
                    s.published_at.timestamp()
                );
            }
        }
    }
    help(
        &mut out,
        "forgeshelf_published_timestamp_seconds",
        "gauge",
        "When the current snapshot of each shelf channel was published.",
    );
    out.push_str(&published_at);

    Ok(HttpResponse::Ok()
        .content_type("text/plain; version=0.0.4; charset=utf-8")
        .body(out))
}

#[derive(Serialize)]
struct Readiness {
    ready: bool,
    database: &'static str,
    storage: &'static str,
}

/// `GET /ready`: 200 once the database and the cache storage answer, 503
/// otherwise (a load balancer then sends no traffic).
pub async fn ready(
    repo: web::Data<SeaOrmRepository>,
    cache: web::Data<PackageCache>,
) -> HttpResponse {
    let database = repo.connection().ping().await.is_ok();
    let storage = match cache.storage_ready().await {
        Ok(()) => true,
        Err(e) => {
            log::warn!("readiness: cache storage: {e}");
            false
        }
    };
    let body = Readiness {
        ready: database && storage,
        database: if database { "up" } else { "down" },
        storage: if storage { "up" } else { "down" },
    };
    if body.ready {
        HttpResponse::Ok().json(body)
    } else {
        HttpResponse::ServiceUnavailable().json(body)
    }
}
