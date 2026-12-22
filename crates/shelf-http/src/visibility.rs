//! Sources created before private sources existed were all public: each is
//! checked once against its forge, and becomes private unless the forge
//! reports its repository public.

use shelf_forge::{ForgeSet, RepoRef};
use shelf_persistence::SeaOrmRepository;

/// Checks the sources never checked; returns how many became private.
pub async fn check_existing_sources(
    repo: &SeaOrmRepository,
    forges: &ForgeSet,
) -> shelf_core::repository::Result<usize> {
    let mut switched = 0;
    for source in repo.sources_with_unchecked_visibility().await? {
        let name = format!("{}/{}", source.owner, source.repo);
        let reason = if source.private {
            None
        } else {
            match forges.get(source.forge_id) {
                None => Some("its forge is no longer configured".to_owned()),
                Some(forge) => match forge
                    .client
                    .is_private(&RepoRef::new(&source.owner, &source.repo))
                    .await
                {
                    Ok(Some(false)) => None,
                    Ok(Some(true)) => Some("the forge reports the repository private".to_owned()),
                    Ok(None) => Some("the forge cannot tell whether it is public".to_owned()),
                    Err(e) => Some(format!("the forge could not be asked ({e})")),
                },
            }
        };
        if let Some(reason) = &reason {
            log::warn!(
                "source {name} is now private: {reason}; set it public again if its packages may be published to every shelf"
            );
            switched += 1;
        }
        repo.record_visibility_check(source.id, reason.is_some())
            .await?;
    }
    Ok(switched)
}
