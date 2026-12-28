//! Sources created before private sources existed were all public: each is
//! checked once against its forge, and becomes private unless the forge
//! reports its repository public.

use futures_util::StreamExt;
use shelf_core::model::{Channel, Visibility};
use shelf_core::repository::{Result, ShelfRepository};
use shelf_core::shelf::Shelf;
use shelf_core::source::Source;
use shelf_forge::{ForgeSet, RepoRef};
use shelf_persistence::{RepublishMark, SeaOrmRepository};
use shelf_sync::{ChannelOutcome, PublishOutcome, Publisher};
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
/// sources deleted (every start, in case one stopped half way), and every
/// shelf published again while sources made private may still be listed.
pub async fn check_existing_sources_and_publish(
    repo: &SeaOrmRepository,
    forges: &ForgeSet,
    publisher: &Publisher<SeaOrmRepository>,
) -> std::result::Result<usize, shelf_sync::PublishError> {
    let switched = check_existing_sources(repo, forges).await?;
    publisher.sync_source_shelves().await?;
    publish_for_private_sources(repo, publisher, "before serving", false).await;
    Ok(switched)
}

/// Publishes every shelf when sources made private may still be listed by
/// an index (always with `force`), and clears that once every public
/// shelf is published.
pub async fn publish_for_private_sources(
    repo: &SeaOrmRepository,
    publisher: &Publisher<SeaOrmRepository>,
    when: &str,
    force: bool,
) {
    let (pending, unknown) = match repo.sources_pending_republish().await {
        Ok(pending) => (pending, false),
        Err(e) => {
            // Publish all the same; the marks stay for a later round.
            log::error!("looking for sources made private: {e}");
            (Vec::new(), true)
        }
    };
    if pending.is_empty() && !force && !unknown {
        return;
    }
    log::info!("publishing all shelves {when}");
    let started = std::time::Instant::now();
    match publisher.publish_all(chrono::Utc::now()).await {
        Ok(outcomes) => {
            log::info!("shelves published in {:.1?}", started.elapsed());
            for (shelf, channel, outcome) in &outcomes {
                if let Err(e) = outcome {
                    log::error!(
                        "publishing {} {} {} failed, its previous index stays served: {e}",
                        shelf.format.as_str(),
                        shelf.slug,
                        channel.as_str()
                    );
                }
            }
            settle_private_sources(repo, &pending, &outcomes).await;
        }
        Err(e) => log::error!(
            "publishing all shelves {when} failed: {e}; sources made private stay listed by the indexes published before until a complete publication"
        ),
    }
}

/// When each shelf channel was last warned about: at most once an hour.
static WARNED: std::sync::Mutex<
    Option<std::collections::HashMap<(Uuid, Channel), std::time::Instant>>,
> = std::sync::Mutex::new(None);
const WARN_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);

fn warn_due(shelf: Uuid, channel: Channel) -> bool {
    let mut warned = WARNED.lock().unwrap_or_else(|e| e.into_inner());
    let warned = warned.get_or_insert_with(Default::default);
    let now = std::time::Instant::now();
    match warned.get(&(shelf, channel)) {
        Some(at) if now.duration_since(*at) < WARN_EVERY => false,
        _ => {
            warned.insert((shelf, channel), now);
            true
        }
    }
}

/// After a publication round that started once `pending` were read:
/// clears them if every public shelf was published, else says which public
/// indexes still list them. Returns whether it was complete.
pub async fn settle_private_sources(
    repo: &SeaOrmRepository,
    pending: &[RepublishMark],
    outcomes: &[ChannelOutcome],
) -> bool {
    let mut complete = true;
    for (shelf, channel, outcome) in outcomes {
        if shelf.visibility != Visibility::Public {
            continue;
        }
        match outcome {
            Ok(PublishOutcome::Waiting {
                pending: headers, ..
            }) => {
                if !pending.is_empty() && warn_due(shelf.id, *channel) {
                    log::warn!(
                        "{} {} {} waits for {headers} package headers: its index may still list sources made private until its next complete publication (their files are refused)",
                        shelf.format.as_str(),
                        shelf.slug,
                        channel.as_str()
                    );
                }
                complete = false;
            }
            Err(_) => complete = false,
            Ok(_) => {}
        }
    }
    if complete && !pending.is_empty() {
        match repo.clear_republish_pending(pending).await {
            Ok(()) => log::info!("indexes published without the sources made private"),
            Err(e) => log::error!("recording the publication of private sources: {e}"),
        }
    }
    complete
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
