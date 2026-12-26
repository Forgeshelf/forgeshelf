//! The web interface served by the server itself, when `FORGESHELF_WEB_DIR`
//! is set (native packages). The container images serve it with Caddy
//! instead (`docker/Caddyfile`): both send the same security headers.

use std::path::{Path, PathBuf};

use actix_files::{Files, NamedFile};
use actix_web::body::MessageBody;
use actix_web::dev::{ServiceRequest, ServiceResponse, fn_service};
use actix_web::http::StatusCode;
use actix_web::http::header::{CACHE_CONTROL, HeaderValue};
use actix_web::middleware::{DefaultHeaders, Next, from_fn};
use actix_web::{Error, HttpResponse, web};

/// Same policy as `docker/Caddyfile`.
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; \
     style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; \
     connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; \
     frame-ancestors 'none'";

/// Same as `docker/Caddyfile`. Browsers ignore it over plain HTTP.
pub const STRICT_TRANSPORT_SECURITY: &str = "max-age=31536000";

/// Same as `docker/Caddyfile`: the interface uses none of these.
pub const PERMISSIONS_POLICY: &str = "accelerometer=(), camera=(), geolocation=(), \
     gyroscope=(), magnetometer=(), microphone=(), payment=(), usb=()";

/// Security headers added to every response, as Caddy does in the images.
/// `hsts`: also `Strict-Transport-Security`, unless the TLS proxy sends it.
pub fn security_headers(hsts: bool) -> DefaultHeaders {
    let headers = DefaultHeaders::new()
        .add(("Content-Security-Policy", CONTENT_SECURITY_POLICY))
        .add(("X-Content-Type-Options", "nosniff"))
        .add(("X-Frame-Options", "DENY"))
        .add(("Referrer-Policy", "strict-origin-when-cross-origin"))
        .add(("Permissions-Policy", PERMISSIONS_POLICY));
    if hsts {
        headers.add(("Strict-Transport-Security", STRICT_TRANSPORT_SECURITY))
    } else {
        headers
    }
}

/// Check that `dir` holds a built interface, before the server starts.
pub fn check_dir(dir: &Path) -> Result<(), String> {
    if dir.join("index.html").is_file() {
        Ok(())
    } else {
        Err(format!(
            "FORGESHELF_WEB_DIR: no index.html in {}",
            dir.display()
        ))
    }
}

/// Where the build puts its files, named after their content.
const ASSETS: &str = "/assets/";

/// Built files are cached for good; everything else, `index.html` first,
/// is checked on every load, so an upgrade is picked up at once.
async fn cache_control(
    req: ServiceRequest,
    next: Next<impl MessageBody>,
) -> Result<ServiceResponse<impl MessageBody>, Error> {
    let asset = req.path().starts_with(ASSETS);
    let mut res = next.call(req).await?;
    let status = res.status();
    let value = if asset && (status.is_success() || status == StatusCode::NOT_MODIFIED) {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(value));
    Ok(res)
}

/// Serve the files of `dir`. Register it after every other route: paths
/// that match no file get `index.html`, so the interface's own routes
/// (`/sources`, `/repositories`…) load on a refresh. A missing built file
/// is a 404: `index.html` in its place would be taken for a script.
pub fn configure(cfg: &mut web::ServiceConfig, dir: &Path) {
    let index: PathBuf = dir.join("index.html");
    cfg.service(
        web::scope("").wrap(from_fn(cache_control)).service(
            Files::new("/", dir)
                .index_file("index.html")
                .default_handler(fn_service(move |req: ServiceRequest| {
                    let index = index.clone();
                    async move {
                        let (req, _) = req.into_parts();
                        let res = if req.path().starts_with(ASSETS) {
                            HttpResponse::NotFound().finish()
                        } else {
                            NamedFile::open(&index)?.into_response(&req)
                        };
                        Ok::<_, Error>(ServiceResponse::new(req, res))
                    }
                })),
        ),
    );
}
