//! Shelves: the published repositories, their sources and contents.

use actix_web::{HttpResponse, web};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use shelf_core::access::Object;
use shelf_core::model::{Channel, GrantLevel, ShelfFormat, Visibility};
use shelf_core::repository::{
    ShelfRepository, SigningKeyRepository, SnapshotRepository, SourceRepository,
};
use shelf_core::shelf::{
    Shelf, ShelfContent, ShelfInput, shelf_content, shelf_sources, valid_slug,
};
use shelf_core::snapshot::Snapshot;
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::handlers::error::ApiError;
use crate::handlers::tokens;
use crate::rbac::Rbac;
use shelf_sync::Publisher;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfSourceView {
    id: Uuid,
    forge_id: Uuid,
    owner: String,
    repo: String,
    enabled: bool,
}

/// What clients are served now.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedView {
    published_at: DateTime<Utc>,
    packages: usize,
}

/// Packages of a channel, what keeps it from being published, and the
/// snapshot clients currently get.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelView {
    packages: usize,
    /// Headers not indexed yet: the channel is published once they are.
    pending: usize,
    /// Selected files that are not valid packages, left out.
    invalid: usize,
    published: Option<PublishedView>,
}

impl ChannelView {
    fn new(c: &ShelfContent, snapshot: Option<Snapshot>) -> Self {
        Self {
            packages: c.packages.len(),
            pending: c.pending,
            invalid: c.invalid,
            published: snapshot.map(|s| PublishedView {
                published_at: s.published_at,
                packages: s.packages,
            }),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelsView {
    stable: ChannelView,
    prerelease: ChannelView,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnKeyView {
    /// OpenPGP fingerprint, or SHA-256 of the F-Droid certificate.
    fingerprint: String,
    algorithm: String,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfView {
    id: Uuid,
    format: &'static str,
    package_format: &'static str,
    slug: String,
    name: String,
    visibility: &'static str,
    auto_include: bool,
    /// Set for the shelf managed for one source (`/gh/{owner}/{repo}`).
    source_id: Option<Uuid>,
    /// Its own signing key, when it does not use the instance's.
    own_key: Option<OwnKeyView>,
    sources: Vec<ShelfSourceView>,
    channels: ChannelsView,
}

async fn view(repo: &SeaOrmRepository, shelf: Shelf) -> Result<ShelfView, ApiError> {
    let versions = shelf_formats::parser_versions();
    let sources = shelf_sources(&shelf, repo, repo).await?;
    let content = |channel| shelf_content(&shelf, channel, &versions, repo, repo, repo, repo);
    let stable = content(Channel::Stable).await?;
    let prerelease = content(Channel::Prerelease).await?;
    let current_stable = repo.current_snapshot(shelf.id, Channel::Stable).await?;
    let current_prerelease = repo.current_snapshot(shelf.id, Channel::Prerelease).await?;
    Ok(ShelfView {
        id: shelf.id,
        format: shelf.format.as_str(),
        package_format: shelf.format.package_format().as_str(),
        slug: shelf.slug.clone(),
        name: shelf.name.clone(),
        visibility: shelf.visibility.as_str(),
        auto_include: shelf.auto_include,
        source_id: shelf.source_id,
        own_key: repo.shelf_signing_key(shelf.id).await?.map(|k| OwnKeyView {
            fingerprint: k.fingerprint,
            algorithm: k.algorithm,
            created_at: k.created_at,
        }),
        sources: sources
            .into_iter()
            .map(|s| ShelfSourceView {
                id: s.id,
                forge_id: s.forge_id,
                owner: s.owner,
                repo: s.repo,
                enabled: s.enabled,
            })
            .collect(),
        channels: ChannelsView {
            stable: ChannelView::new(&stable, current_stable),
            prerelease: ChannelView::new(&prerelease, current_prerelease),
        },
    })
}

/// `GET /api/v1/shelves`: the shelves the caller reads, with their sources
/// and, per channel, how many packages they publish and wait for. The
/// readers of a source also see the shelves managed for it.
pub async fn list(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
) -> Result<web::Json<Vec<ShelfView>>, ApiError> {
    let mut views = Vec::new();
    for shelf in repo.list_shelves().await? {
        let mut objects = vec![Object::Shelf(shelf.id), Object::Instance];
        objects.extend(shelf.source_id.map(Object::Source));
        if auth.can(&rbac, &objects, GrantLevel::Read).await {
            views.push(view(&repo, shelf).await?);
        }
    }
    Ok(web::Json(views))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VisibilityRequest {
    visibility: String,
}

/// `PUT /api/v1/shelves/{id}/visibility`: `public` (anonymous clients) or
/// `private` (read tokens only). Needs `admin` on the shelf or instance,
/// and `maintain` on the instance to make public a shelf listing private
/// sources.
pub async fn set_visibility(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
    body: web::Json<VisibilityRequest>,
) -> Result<web::Json<ShelfView>, ApiError> {
    let id = id.into_inner();
    auth.require(
        &rbac,
        &[Object::Shelf(id), Object::Instance],
        GrantLevel::Admin,
    )
    .await?;
    let visibility: Visibility = body
        .visibility
        .parse()
        .map_err(|_| ApiError::bad_request("visibility must be public or private"))?;
    let existing = repo
        .list_shelves()
        .await?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| ApiError::not_found("shelf not found"))?;
    let sources = repo.shelf_source_ids(id).await?;
    let published = if existing.visibility == Visibility::Public {
        sources.clone()
    } else {
        Vec::new()
    };
    require_private_sources_publishable(&auth, &rbac, &repo, visibility, &sources, &published)
        .await?;
    let shelf = repo.set_shelf_visibility(id, visibility).await?;
    log::info!(
        "shelf {id} made {} by {}",
        visibility.as_str(),
        auth.actor()
    );
    crate::handlers::tokens::reload(&rbac, &repo).await?;
    Ok(web::Json(view(&repo, shelf).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShelfRequest {
    /// Creation only: `apt`, `rpm` or `fdroid`.
    format: Option<String>,
    /// Creation only.
    slug: Option<String>,
    name: String,
    visibility: String,
    auto_include: bool,
    #[serde(default)]
    source_ids: Vec<Uuid>,
}

async fn input(repo: &SeaOrmRepository, body: &ShelfRequest) -> Result<ShelfInput, ApiError> {
    let name = body.name.trim().to_owned();
    if !(1..=100).contains(&name.chars().count()) {
        return Err(ApiError::bad_request("name must be 1 to 100 characters"));
    }
    let visibility: Visibility = body
        .visibility
        .parse()
        .map_err(|_| ApiError::bad_request("visibility must be public or private"))?;
    if !body.auto_include && body.source_ids.is_empty() {
        return Err(ApiError::bad_request(
            "choose sources, or include every source of the format",
        ));
    }
    for id in &body.source_ids {
        if repo.find_source(*id).await?.is_none() {
            return Err(ApiError::bad_request(format!("unknown source {id}")));
        }
    }
    Ok(ShelfInput {
        name,
        visibility,
        auto_include: body.auto_include,
        // An automatic shelf lists no source.
        source_ids: if body.auto_include {
            Vec::new()
        } else {
            body.source_ids.clone()
        },
    })
}

/// Publishing a private source anonymously takes what creating a public
/// source takes: `maintain` on the instance. `published` are the sources
/// the shelf already serves to anonymous clients.
async fn require_private_sources_publishable(
    auth: &AuthUser,
    rbac: &Rbac,
    repo: &SeaOrmRepository,
    visibility: Visibility,
    sources: &[Uuid],
    published: &[Uuid],
) -> Result<(), ApiError> {
    if visibility != Visibility::Public {
        return Ok(());
    }
    for id in sources.iter().filter(|s| !published.contains(s)) {
        if repo.find_source(*id).await?.is_some_and(|s| s.private) {
            return auth
                .require(rbac, &[Object::Instance], GrantLevel::Maintain)
                .await;
        }
    }
    Ok(())
}

async fn publish_now(publisher: &Publisher<SeaOrmRepository>, shelf: &Shelf) {
    for channel in Channel::ALL.iter().copied() {
        if let Err(e) = publisher.publish(shelf, channel, Utc::now()).await {
            log::warn!("publishing {} {} failed: {e}", shelf.slug, channel.as_str());
        }
    }
}

/// `POST /api/v1/shelves`: 201; instance administrators. Published at once
/// (or as soon as its packages are indexed).
pub async fn create(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    publisher: web::Data<Publisher<SeaOrmRepository>>,
    body: web::Json<ShelfRequest>,
) -> Result<HttpResponse, ApiError> {
    auth.require(&rbac, &[Object::Instance], GrantLevel::Admin)
        .await?;
    let body = body.into_inner();
    let format: ShelfFormat = body
        .format
        .as_deref()
        .unwrap_or_default()
        .parse()
        .map_err(|_| ApiError::bad_request("format must be apt, rpm or fdroid"))?;
    let slug = body.slug.as_deref().unwrap_or_default().trim().to_owned();
    if !valid_slug(&slug) {
        return Err(ApiError::bad_request(
            "slug must be 1 to 32 lowercase letters, digits or dashes, starting with a letter and not with gh-",
        ));
    }
    let input = input(&repo, &body).await?;
    require_private_sources_publishable(
        &auth,
        &rbac,
        &repo,
        input.visibility,
        &input.source_ids,
        &[],
    )
    .await?;
    let shelf = repo.create_shelf(format, &slug, input).await?;
    log::info!("shelf {} created by {}", shelf.id, auth.actor());
    tokens::reload(&rbac, &repo).await?;
    publish_now(&publisher, &shelf).await;
    Ok(HttpResponse::Created().json(view(&repo, shelf).await?))
}

/// `PUT /api/v1/shelves/{id}`: name, visibility and sources; `admin` on the
/// shelf or the instance, and read on each source added (on the instance to
/// include every source).
pub async fn update(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    publisher: web::Data<Publisher<SeaOrmRepository>>,
    id: web::Path<Uuid>,
    body: web::Json<ShelfRequest>,
) -> Result<web::Json<ShelfView>, ApiError> {
    let id = id.into_inner();
    auth.require(
        &rbac,
        &[Object::Shelf(id), Object::Instance],
        GrantLevel::Admin,
    )
    .await?;
    let body = body.into_inner();
    if body.format.is_some() || body.slug.is_some() {
        return Err(ApiError::bad_request(
            "format and slug cannot change: clients' addresses contain them",
        ));
    }
    let existing = repo
        .list_shelves()
        .await?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| ApiError::not_found("shelf not found"))?;
    let input = if existing.source_id.is_some() {
        // Managed for its source: only the visibility is the user's.
        ShelfInput {
            name: existing.name.clone(),
            visibility: body
                .visibility
                .parse()
                .map_err(|_| ApiError::bad_request("visibility must be public or private"))?,
            auto_include: false,
            source_ids: repo.shelf_source_ids(id).await?,
        }
    } else {
        let input = input(&repo, &body).await?;
        // A shelf administrator publishes only sources they can read: every
        // one for a shelf including them all, else each source added.
        if input.auto_include && !existing.auto_include {
            auth.require(&rbac, &[Object::Instance], GrantLevel::Read)
                .await?;
        }
        let current = repo.shelf_source_ids(id).await?;
        for source in input.source_ids.iter().filter(|s| !current.contains(s)) {
            auth.require(
                &rbac,
                &[Object::Source(*source), Object::Instance],
                GrantLevel::Read,
            )
            .await?;
        }
        input
    };
    let published = if existing.visibility == Visibility::Public {
        repo.shelf_source_ids(id).await?
    } else {
        Vec::new()
    };
    require_private_sources_publishable(
        &auth,
        &rbac,
        &repo,
        input.visibility,
        &input.source_ids,
        &published,
    )
    .await?;
    let shelf = repo.update_shelf(id, input).await?;
    log::info!("shelf {id} updated by {}", auth.actor());
    tokens::reload(&rbac, &repo).await?;
    publish_now(&publisher, &shelf).await;
    Ok(web::Json(view(&repo, shelf).await?))
}

/// `DELETE /api/v1/shelves/{id}`: 204; instance administrators. The
/// `default` shelves stay.
pub async fn delete(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, ApiError> {
    auth.require(&rbac, &[Object::Instance], GrantLevel::Admin)
        .await?;
    let id = id.into_inner();
    let shelf = repo
        .list_shelves()
        .await?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| ApiError::not_found("shelf not found"))?;
    if shelf.slug == "default" {
        return Err(ApiError::bad_request(
            "the default shelves serve /apt, /rpm and /fdroid: they cannot be deleted",
        ));
    }
    if shelf.source_id.is_some() {
        return Err(ApiError::bad_request(
            "this shelf follows its source: it goes with the source, or with FORGESHELF_SOURCE_SHELVES=0",
        ));
    }
    repo.delete_shelf(id).await?;
    log::info!("shelf {id} deleted by {}", auth.actor());
    tokens::reload(&rbac, &repo).await?;
    Ok(HttpResponse::NoContent().finish())
}

async fn shelf_by_id(repo: &SeaOrmRepository, id: Uuid) -> Result<Shelf, ApiError> {
    repo.list_shelves()
        .await?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| ApiError::not_found("shelf not found"))
}

/// `POST /api/v1/shelves/{id}/signing-key`: the shelf signs with a key of
/// its own from now on (OpenPGP for apt and rpm, RSA for F-Droid); its
/// channels are published again. Clients must import the new key.
pub async fn create_signing_key(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    publisher: web::Data<Publisher<SeaOrmRepository>>,
    instance: web::Data<crate::signing::InstanceKey>,
    id: web::Path<Uuid>,
) -> Result<web::Json<ShelfView>, ApiError> {
    let id = id.into_inner();
    auth.require(
        &rbac,
        &[Object::Shelf(id), Object::Instance],
        GrantLevel::Admin,
    )
    .await?;
    let shelf = shelf_by_id(&repo, id).await?;
    let passphrase = instance.passphrase.clone();
    let (format, slug) = (shelf.format, shelf.slug.clone());
    // Key generation takes a moment (RSA): off the request threads.
    let (kind, key) = web::block(move || -> Result<_, String> {
        let pass = passphrase.as_deref();
        if matches!(format, ShelfFormat::Fdroid | ShelfFormat::Alpine) {
            let jar = shelf_signing::jar::JarSigner::generate(&format!(
                "Forgeshelf {slug} {} repository",
                format.as_str()
            ))
            .map_err(|e| e.to_string())?;
            Ok((
                "jar",
                shelf_core::signing::NewSigningKey {
                    fingerprint: jar.fingerprint(),
                    algorithm: jar.algorithm(),
                    // Alpine clients want the bare public key, F-Droid
                    // ones the certificate.
                    public_key: if format == ShelfFormat::Alpine {
                        jar.public_key_pem()
                    } else {
                        jar.certificate_pem()
                    },
                    secret_key: jar.export(pass).map_err(|e| e.to_string())?,
                    created_at: None,
                },
            ))
        } else {
            let signer = shelf_signing::Signer::generate(&format!(
                "Forgeshelf {slug} repository signing key"
            ))
            .map_err(|e| e.to_string())?;
            Ok((
                "openpgp",
                shelf_core::signing::NewSigningKey {
                    fingerprint: signer.fingerprint(),
                    algorithm: signer.algorithm(),
                    public_key: signer.public_key_armored(),
                    secret_key: signer.export_secret(pass).map_err(|e| e.to_string())?,
                    created_at: None,
                },
            ))
        }
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .map_err(ApiError::Internal)?;
    repo.save_shelf_signing_key(id, kind, key).await?;
    log::info!("signing key of shelf {id} created by {}", auth.actor());
    publish_now(&publisher, &shelf).await;
    Ok(web::Json(view(&repo, shelf).await?))
}

/// `DELETE /api/v1/shelves/{id}/signing-key`: back to the instance key;
/// its channels are published again.
pub async fn delete_signing_key(
    auth: AuthUser,
    rbac: web::Data<Rbac>,
    repo: web::Data<SeaOrmRepository>,
    publisher: web::Data<Publisher<SeaOrmRepository>>,
    id: web::Path<Uuid>,
) -> Result<web::Json<ShelfView>, ApiError> {
    let id = id.into_inner();
    auth.require(
        &rbac,
        &[Object::Shelf(id), Object::Instance],
        GrantLevel::Admin,
    )
    .await?;
    let shelf = shelf_by_id(&repo, id).await?;
    repo.delete_shelf_signing_key(id).await?;
    log::info!("signing key of shelf {id} deleted by {}", auth.actor());
    publish_now(&publisher, &shelf).await;
    Ok(web::Json(view(&repo, shelf).await?))
}
