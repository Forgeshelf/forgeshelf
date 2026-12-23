//! `GET /api/v1/assets/{sha256}/icon`: the launcher icon of an APK.

use actix_web::{HttpResponse, http::header, web};
use shelf_core::access::Object;
use shelf_core::model::{GrantLevel, PackageFormat};
use shelf_core::repository::{ReleaseRepository, SourceRepository};
use shelf_persistence::SeaOrmRepository;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::icons::{IconCache, IconError};
use crate::rbac::Rbac;

pub async fn get(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    icons: web::Data<IconCache>,
    sha256: web::Path<String>,
) -> Result<HttpResponse, ApiError> {
    auth.require(&rbac, &[Object::Instance], GrantLevel::Read)
        .await?;
    let sha256 = sha256.into_inner();
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ApiError::not_found("no such package"));
    }
    let sources = repo.list_sources().await?;
    let ids: Vec<_> = sources.iter().map(|s| s.id).collect();
    let (asset, source) = repo
        .find_asset_by_sha256(PackageFormat::Apk, &sha256.to_ascii_lowercase(), &ids)
        .await?
        .and_then(|(asset, id)| Some((asset, sources.into_iter().find(|s| s.id == id)?)))
        .ok_or_else(|| ApiError::not_found("no such Android package"))?;
    match icons.icon(&source, &asset).await {
        Ok(Some(icon)) => Ok(HttpResponse::Ok()
            .content_type(icon.content_type)
            // Content-addressed: the icon of these bytes never changes.
            .insert_header((
                header::CACHE_CONTROL,
                "private, max-age=31536000, immutable",
            ))
            .body(icon.bytes)),
        Ok(None) => Err(ApiError::not_found("this package has no bitmap icon")),
        Err(IconError::NotIndexed) => Err(ApiError::not_found("package not indexed yet")),
        Err(IconError::Busy) => Ok(HttpResponse::ServiceUnavailable()
            .insert_header((header::RETRY_AFTER, "30"))
            .json(serde_json::json!({ "error": "icon extraction busy, retry later" }))),
        Err(IconError::Format(e @ shelf_formats::FormatError::Range(_))) => Err(
            ApiError::BadGateway(format!("reading the package failed: {e}")),
        ),
        Err(e) => Err(ApiError::Internal(e.to_string())),
    }
}
