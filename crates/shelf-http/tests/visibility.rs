//! The one-time check of the sources created before private sources.

mod common;

use std::sync::Arc;

use sea_orm::{ActiveModelTrait, ActiveValue::Set, EntityTrait};
use shelf_core::model::{ForgeKind, PackageFormat};
use shelf_core::repository::{ForgeRepository, SourceRepository};
use shelf_core::source::{SelectionRules, SourceInput};
use shelf_forge::{ForgeError, ForgeSet, RepoRef, RepoSummary};
use shelf_persistence::SeaOrmRepository;
use shelf_persistence::entity::source;
use uuid::Uuid;

fn input(name: &str, private: bool) -> SourceInput {
    SourceInput {
        owner: "acme".into(),
        repo: name.into(),
        enabled: true,
        private,
        rules: SelectionRules {
            formats: vec![PackageFormat::Deb],
            architectures: vec![],
            include_pattern: None,
            exclude_pattern: None,
            keep_releases: None,
            include_prereleases: false,
        },
        poll_interval_secs: 3600,
    }
}

/// A source as an upgrade leaves it: public, never checked.
async fn old_source(repo: &SeaOrmRepository, name: &str, private: bool) -> Uuid {
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let id = repo
        .create_source(github.id, input(name, private))
        .await
        .unwrap()
        .id;
    let mut row: source::ActiveModel = source::Entity::find_by_id(id)
        .one(repo.connection())
        .await
        .unwrap()
        .unwrap()
        .into();
    row.visibility_checked = Set(false);
    row.update(repo.connection()).await.unwrap();
    id
}

/// Answers from its list, and fails for `down`.
struct Visibility(Vec<RepoSummary>);

#[async_trait::async_trait]
impl shelf_forge::Forge for Visibility {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Github
    }

    async fn list_releases(
        &self,
        _: &RepoRef,
        _: Option<&str>,
        _: usize,
    ) -> Result<shelf_forge::ReleaseList, ForgeError> {
        Err(ForgeError::NotFound)
    }

    fn range_reader(
        &self,
        origin: &shelf_forge::SourceOrigin,
        url: &str,
    ) -> Box<dyn shelf_core::range::RangeReader> {
        common::FileForge::default().range_reader(origin, url)
    }

    async fn download(
        &self,
        _: &shelf_forge::SourceOrigin,
        _: &str,
    ) -> Result<shelf_forge::Download, ForgeError> {
        Err(ForgeError::NotFound)
    }

    async fn is_private(&self, repo: &RepoRef) -> Result<Option<bool>, ForgeError> {
        if repo.repo == "down" {
            return Err(ForgeError::Network("unreachable".into()));
        }
        Ok(self
            .0
            .iter()
            .find(|r| r.repo == repo.repo)
            .map(|r| r.private))
    }
}

fn known(name: &str, private: bool) -> RepoSummary {
    RepoSummary {
        owner: "acme".into(),
        repo: name.into(),
        description: None,
        stars: 0,
        private,
    }
}

#[actix_web::test]
async fn existing_sources_become_private_unless_reported_public_once() {
    let repo = common::repo().await;
    let open = old_source(&repo, "open", false).await;
    let secret = old_source(&repo, "secret", false).await;
    let unknown = old_source(&repo, "unknown", false).await;
    let down = old_source(&repo, "down", false).await;
    let chosen = old_source(&repo, "chosen", true).await;
    let github = repo.find_forge(ForgeKind::Github).await.unwrap().id;
    let forges = ForgeSet::single(
        github,
        "GitHub",
        Arc::new(Visibility(vec![
            known("open", false),
            known("secret", true),
            known("chosen", false),
        ])),
    );
    let private = |id: Uuid| {
        let repo = repo.clone();
        async move { repo.find_source(id).await.unwrap().unwrap().private }
    };

    let switched = shelf_http::visibility::check_existing_sources(&repo, &forges)
        .await
        .unwrap();
    assert_eq!(switched, 3);
    assert!(!private(open).await);
    assert!(private(secret).await);
    assert!(private(unknown).await, "the forge cannot tell");
    assert!(private(down).await, "the forge cannot be asked");
    assert!(private(chosen).await, "never made public");

    // Done once: a later choice stays.
    repo.set_source_private(secret, false).await.unwrap();
    assert_eq!(
        shelf_http::visibility::check_existing_sources(&repo, &forges)
            .await
            .unwrap(),
        0
    );
    assert!(!private(secret).await);
    assert!(
        repo.sources_with_unchecked_visibility()
            .await
            .unwrap()
            .is_empty()
    );
}

/// The check answers after a maintainer decided: a source made public, or
/// pointed elsewhere, keeps that choice; one whose rules alone changed
/// still gets the answer.
#[actix_web::test]
async fn the_check_never_undoes_a_choice_made_meanwhile() {
    use shelf_persistence::PrivacySwitch;
    let repo = common::repo().await;
    let public = old_source(&repo, "public", true).await;
    let moved = old_source(&repo, "moving", false).await;
    let edited = old_source(&repo, "edited", false).await;
    let decide = |expected, private| Some(PrivacySwitch { expected, private });
    repo.update_source_with_privacy(public, input("public", false), decide(true, false), None)
        .await
        .unwrap();
    repo.update_source_with_privacy(moved, input("moved", false), decide(false, false), None)
        .await
        .unwrap();
    let mut rules = input("edited", false);
    rules.enabled = false;
    repo.update_source_with_privacy(edited, rules, decide(false, false), None)
        .await
        .unwrap();

    for id in [public, moved, edited] {
        repo.record_visibility_check(id, true).await.unwrap();
    }
    let private = |id: Uuid| {
        let repo = repo.clone();
        async move { repo.find_source(id).await.unwrap().unwrap().private }
    };
    assert!(!private(public).await);
    assert!(!private(moved).await);
    assert!(private(edited).await);

    // Moved without a decision: checked again.
    repo.update_source(moved, input("elsewhere", false))
        .await
        .unwrap();
    repo.record_visibility_check(moved, true).await.unwrap();
    assert!(private(moved).await);
}

#[actix_web::test]
async fn new_sources_need_no_check() {
    let repo = common::repo().await;
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    old_source(&repo, "old", false).await;
    repo.create_source(
        github.id,
        SourceInput {
            owner: "acme".into(),
            repo: "new".into(),
            enabled: true,
            private: false,
            rules: SelectionRules {
                formats: vec![PackageFormat::Deb],
                architectures: vec![],
                include_pattern: None,
                exclude_pattern: None,
                keep_releases: None,
                include_prereleases: false,
            },
            poll_interval_secs: 3600,
        },
    )
    .await
    .unwrap();
    let unchecked = repo.sources_with_unchecked_visibility().await.unwrap();
    assert_eq!(unchecked.len(), 1);
    assert_eq!(unchecked[0].repo, "old");
}

#[actix_web::test]
async fn a_source_whose_forge_is_gone_becomes_private() {
    let repo = common::repo().await;
    let id = old_source(&repo, "open", false).await;
    let forges = ForgeSet::single(
        Uuid::now_v7(),
        "elsewhere",
        Arc::new(Visibility(vec![known("open", false)])),
    );
    assert_eq!(
        shelf_http::visibility::check_existing_sources(&repo, &forges)
            .await
            .unwrap(),
        1
    );
    assert!(repo.find_source(id).await.unwrap().unwrap().private);
}

#[actix_web::test]
async fn sources_made_private_leave_the_shared_shelves_before_serving() {
    use shelf_core::model::{ShelfFormat, Visibility as Shown};
    use shelf_core::repository::ShelfRepository;

    let repo = common::repo().await;
    let secret = old_source(&repo, "secret", false).await;
    let listed = repo
        .create_shelf(
            ShelfFormat::Apt,
            "team",
            shelf_core::shelf::ShelfInput {
                name: "Team".into(),
                visibility: Shown::Public,
                auto_include: false,
                source_ids: vec![secret],
            },
        )
        .await
        .unwrap();
    let publisher = shelf_sync::Publisher::new(Arc::new(repo.clone()), common::test_key().signer)
        .with_jar_signer(common::test_key().jar);
    publisher.publish_all(chrono::Utc::now()).await.unwrap();
    let own = || async {
        repo.list_shelves()
            .await
            .unwrap()
            .into_iter()
            .filter(|s| s.source_id == Some(secret))
            .count()
    };
    assert_eq!(own().await, 1, "its /gh/ apt shelf");
    let github = repo.find_forge(ForgeKind::Github).await.unwrap().id;
    let forges = ForgeSet::single(
        github,
        "GitHub",
        Arc::new(Visibility(vec![known("secret", true)])),
    );

    let switched =
        shelf_http::visibility::check_existing_sources_and_publish(&repo, &forges, &publisher)
            .await
            .unwrap();
    assert_eq!(switched, 1);
    assert_eq!(own().await, 0, "gone before the server starts");
    // Listed by hand on a public shelf: kept there, and reported.
    let still = shelf_http::visibility::public_shelves_listing(&repo, secret)
        .await
        .unwrap();
    assert_eq!(
        still.iter().map(|s| s.id).collect::<Vec<_>>(),
        vec![listed.id]
    );
}
