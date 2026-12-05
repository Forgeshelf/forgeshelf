//! Publisher against a real (in-memory SQLite) repository.

use std::sync::Arc;

use chrono::Utc;
use shelf_core::model::{Channel, ForgeKind, PackageFormat, ShelfFormat};
use shelf_core::package::{PackageSummary, ParsedMeta};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    ForgeRepository, PackageMetaRepository, ReleaseRepository, ShelfRepository, SnapshotRepository,
    SourceRepository,
};
use shelf_core::source::{SelectionRules, SourceInput};
use shelf_formats::deb::DebControl;
use shelf_persistence::{SeaOrmRepository, connect, run_migrations};
use shelf_signing::Signer;
use shelf_sync::{PublishOutcome, Publisher};
use uuid::Uuid;

async fn repo() -> SeaOrmRepository {
    let conn = connect("sqlite::memory:").await.unwrap();
    run_migrations(&conn).await.unwrap();
    SeaOrmRepository::new(conn)
}

async fn source(repo: &SeaOrmRepository) -> Uuid {
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    repo.create_source(
        github.id,
        SourceInput {
            owner: "cli".into(),
            repo: "cli".into(),
            enabled: true,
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
    .unwrap()
    .id
}

fn release(tag: &str, sha: char) -> ReleaseData {
    ReleaseData {
        forge_release_id: tag.into(),
        tag: tag.into(),
        name: None,
        prerelease: false,
        published_at: Utc::now(),
        assets: vec![AssetData {
            forge_asset_id: tag.into(),
            name: format!("gh_{tag}_amd64.deb"),
            size: 1000,
            sha256: sha.to_string().repeat(64),
            download_url: String::new(),
            content_type: None,
            format: PackageFormat::Deb,
        }],
    }
}

async fn index(repo: &SeaOrmRepository, sha: char, version: &str) {
    let control = DebControl::parse(&format!(
        "Package: gh\nVersion: {version}\nArchitecture: amd64\nDescription: GitHub CLI\n"
    ))
    .unwrap();
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Deb, &sha.to_string().repeat(64))
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: "gh".into(),
                version: version.into(),
                arch: "amd64".into(),
            },
            data: serde_json::to_string(&control).unwrap(),
        },
    )
    .await
    .unwrap();
}

fn text(repo_files: &std::collections::BTreeMap<String, String>, path: &str) -> String {
    repo_files
        .get(path)
        .unwrap_or_else(|| panic!("{path}"))
        .clone()
}

#[tokio::test]
async fn channels_are_published_once_complete_and_only_when_changed() {
    let repo = Arc::new(repo().await);
    let src = source(&repo).await;
    repo.sync_releases(src, vec![release("v1", 'a')])
        .await
        .unwrap();
    let signer = Signer::generate("test <t@example.test>").unwrap();
    let publisher = Publisher::new(repo.clone(), signer);
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();

    // The header is not indexed yet: nothing is published.
    assert_eq!(
        publisher
            .publish(&apt, Channel::Stable, Utc::now())
            .await
            .unwrap(),
        PublishOutcome::Waiting { pending: 1 }
    );
    assert!(
        repo.current_snapshot(apt.id, Channel::Stable)
            .await
            .unwrap()
            .is_none()
    );

    index(&repo, 'a', "1.0").await;
    assert_eq!(
        publisher
            .publish(&apt, Channel::Stable, Utc::now())
            .await
            .unwrap(),
        PublishOutcome::Published { packages: 1 }
    );
    let first = repo
        .current_snapshot(apt.id, Channel::Stable)
        .await
        .unwrap()
        .unwrap();
    let packages = String::from_utf8(
        repo.blob(&text(
            &first.files,
            "dists/stable/main/binary-amd64/Packages",
        ))
        .await
        .unwrap()
        .unwrap(),
    )
    .unwrap();
    assert!(packages.contains("Package: gh\nVersion: 1.0\n"));
    assert!(packages.contains(&format!(
        "Filename: pool/aa/{}/gh_v1_amd64.deb\n",
        "a".repeat(64)
    )));
    assert!(first.files.contains_key("dists/stable/InRelease"));

    // Nothing changed: no new snapshot.
    assert_eq!(
        publisher
            .publish(&apt, Channel::Stable, Utc::now())
            .await
            .unwrap(),
        PublishOutcome::Unchanged
    );

    // A new release waits for its header, then replaces the snapshot.
    repo.sync_releases(src, vec![release("v2", 'b'), release("v1", 'a')])
        .await
        .unwrap();
    assert_eq!(
        publisher
            .publish(&apt, Channel::Stable, Utc::now())
            .await
            .unwrap(),
        PublishOutcome::Waiting { pending: 1 }
    );
    assert_eq!(
        repo.current_snapshot(apt.id, Channel::Stable)
            .await
            .unwrap()
            .unwrap()
            .id,
        first.id
    );
    index(&repo, 'b', "2.0").await;
    assert_eq!(
        publisher
            .publish(&apt, Channel::Stable, Utc::now())
            .await
            .unwrap(),
        PublishOutcome::Published { packages: 2 }
    );
    let second = repo
        .current_snapshot(apt.id, Channel::Stable)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(second.id, first.id);
}

#[tokio::test]
async fn every_shelf_and_channel_is_published() {
    let repo = Arc::new(repo().await);
    let publisher = Publisher::new(
        repo.clone(),
        Signer::generate("t <t@example.test>").unwrap(),
    );
    let outcomes = publisher.publish_all(Utc::now()).await.unwrap();
    let summary: Vec<_> = outcomes
        .iter()
        .map(|(s, c, o)| (s.format.as_str(), c.as_str(), o.as_ref().unwrap().clone()))
        .collect();
    assert_eq!(
        summary,
        [
            ("apt", "stable", PublishOutcome::Published { packages: 0 }),
            (
                "apt",
                "prerelease",
                PublishOutcome::Published { packages: 0 }
            ),
            ("fdroid", "stable", PublishOutcome::Unsupported),
            ("fdroid", "prerelease", PublishOutcome::Unsupported),
            ("rpm", "stable", PublishOutcome::Published { packages: 0 }),
            (
                "rpm",
                "prerelease",
                PublishOutcome::Published { packages: 0 }
            ),
        ]
    );
    let rpm = repo
        .find_shelf(ShelfFormat::Rpm, "default")
        .await
        .unwrap()
        .unwrap();
    let snap = repo
        .current_snapshot(rpm.id, Channel::Prerelease)
        .await
        .unwrap()
        .unwrap();
    assert!(snap.files.contains_key("repodata/repomd.xml"));
    assert!(snap.files.contains_key("repodata/repomd.xml.asc"));
}

#[tokio::test]
async fn a_failing_channel_does_not_stop_the_others() {
    let repo = Arc::new(repo().await);
    let src = source(&repo).await;
    repo.sync_releases(src, vec![release("v1", 'a')])
        .await
        .unwrap();
    // An indexed header the publisher cannot read.
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Deb, &"a".repeat(64))
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: "gh".into(),
                version: "1".into(),
                arch: "amd64".into(),
            },
            data: "{}".into(),
        },
    )
    .await
    .unwrap();
    let publisher = Publisher::new(
        repo.clone(),
        Signer::generate("t <t@example.test>").unwrap(),
    );
    let outcomes = publisher.publish_all(Utc::now()).await.unwrap();
    let apt_stable = &outcomes[0];
    assert_eq!(
        (apt_stable.0.format, apt_stable.1),
        (ShelfFormat::Apt, Channel::Stable)
    );
    assert!(apt_stable.2.is_err());
    let rpm_stable = outcomes
        .iter()
        .find(|(s, c, _)| s.format == ShelfFormat::Rpm && *c == Channel::Stable)
        .unwrap();
    assert_eq!(
        rpm_stable.2.as_ref().unwrap(),
        &PublishOutcome::Published { packages: 0 }
    );
}
