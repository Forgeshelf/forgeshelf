//! Sources created before private sources existed were all public: each is
//! checked once against its forge, and becomes private unless the forge
//! reports its repository public.

use futures_util::StreamExt;
use shelf_core::model::Visibility;
use shelf_core::repository::{Result, ShelfRepository};
use shelf_core::shelf::Shelf;
use shelf_core::source::Source;
use shelf_forge::{ForgeSet, RepoRef};
use shelf_persistence::SeaOrmRepository;
use uuid::Uuid;

/// Forge requests in flight at once: an unreachable forge with many sources
/// must not keep the server from starting for long.
const CONCURRENCY: usize = 4;

/// Why `source` must become private; `None` when it may stay public.
async fn reason(source: &Source, forges: &ForgeSet) -> Option<String> {
    if source.private {
        return None;
    }
    let Some(forge) = forges.get(source.forge_id) else {
        return Some("its forge is no longer configured".to_owned());
    };
    match forge
        .client
        .is_private(&RepoRef::new(&source.owner, &source.repo))
        .await
    {
        Ok(Some(false)) => None,
        Ok(Some(true)) => Some("the forge reports the repository private".to_owned()),
        Ok(None) => Some("the forge cannot tell whether it is public".to_owned()),
        Err(e) => Some(format!("the forge could not be asked ({e})")),
    }
}

/// Checks the sources never checked; returns how many became private.
pub async fn check_existing_sources(repo: &SeaOrmRepository, forges: &ForgeSet) -> Result<usize> {
    let sources = repo.sources_with_unchecked_visibility().await?;
    if sources.is_empty() {
        return Ok(0);
    }
    log::info!(
        "checking {} source(s) created before private sources against their forge",
        sources.len()
    );
    let answers: Vec<(Source, Option<String>)> = futures_util::stream::iter(sources)
        .map(|source| async move {
            let reason = reason(&source, forges).await;
            (source, reason)
        })
        .buffer_unordered(CONCURRENCY)
        .collect()
        .await;
    let mut switched = 0;
    for (source, reason) in answers {
        if let Some(reason) = &reason {
            log::warn!(
                "source {}/{} is now private: {reason}; set it public again if its packages may be published to every shelf",
                source.owner,
                source.repo
            );
            warn_public_shelves_listing(repo, &source).await?;
            switched += 1;
        }
        repo.record_visibility_check(source.id, reason.is_some())
            .await?;
    }
    Ok(switched)
}

/// Before clients are served: the check, the `/gh/` shelves of private
/// sources deleted (every start, in case one stopped half way), and when
/// sources became private, every shelf published again.
pub async fn check_existing_sources_and_publish(
    repo: &SeaOrmRepository,
    forges: &ForgeSet,
    publisher: &shelf_sync::Publisher<SeaOrmRepository>,
) -> std::result::Result<usize, shelf_sync::PublishError> {
    let switched = check_existing_sources(repo, forges).await?;
    publisher.sync_source_shelves().await?;
    if switched > 0 {
        log::info!("publishing all shelves before serving");
        let started = std::time::Instant::now();
        for (shelf, channel, outcome) in publisher.publish_all(chrono::Utc::now()).await? {
            if let Err(e) = outcome {
                log::error!(
                    "publishing {} {} {} failed, its previous index stays served: {e}",
                    shelf.format.as_str(),
                    shelf.slug,
                    channel.as_str()
                );
            }
        }
        log::info!("shelves published in {:.1?}", started.elapsed());
    }
    Ok(switched)
}

/// The public shelves that list `source` by hand (not the ones gathering
/// every source, nor its own `/gh/` ones): they keep publishing it to
/// anonymous clients even once it is private.
pub async fn public_shelves_listing(repo: &SeaOrmRepository, source: Uuid) -> Result<Vec<Shelf>> {
    let mut out = Vec::new();
    for shelf in repo.list_shelves().await? {
        if shelf.visibility == Visibility::Public
            && !shelf.auto_include
            && shelf.source_id.is_none()
            && repo.shelf_source_ids(shelf.id).await?.contains(&source)
        {
            out.push(shelf);
        }
    }
    Ok(out)
}

/// Warns about each public shelf that still lists `source`, now private.
pub async fn warn_public_shelves_listing(repo: &SeaOrmRepository, source: &Source) -> Result<()> {
    for shelf in public_shelves_listing(repo, source.id).await? {
        log::warn!(
            "source {}/{} is private but the public shelf {} ({}) lists it: anonymous clients still get its packages there; make the shelf private or remove the source from it",
            source.owner,
            source.repo,
            shelf.slug,
            shelf.format.as_str()
        );
    }
    Ok(())
}
