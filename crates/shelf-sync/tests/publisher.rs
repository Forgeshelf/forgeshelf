//! Publisher against a real (in-memory SQLite) repository.

use std::sync::Arc;

use chrono::Utc;
use shelf_core::model::{Channel, ForgeKind, PackageFormat, ShelfFormat};
use shelf_core::package::{PackageSummary, ParsedMeta};
use shelf_core::release::{AssetData, ReleaseData};
use shelf_core::repository::{
    EnvironmentRepository, ForgeRepository, PackageMetaRepository, ReleaseRepository,
    ShelfRepository, SnapshotRepository, SourceRepository,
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
            sha256_claimed: false,
            download_url: String::new(),
            content_type: None,
            format: PackageFormat::Deb,
        }],
    }
}

async fn index(repo: &SeaOrmRepository, src: Uuid, sha: char, version: &str) {
    let control = DebControl::parse(&format!(
        "Package: gh\nVersion: {version}\nArchitecture: amd64\nDescription: GitHub CLI\n"
    ))
    .unwrap();
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Deb, &sha.to_string().repeat(64), src)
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
        PublishOutcome::Waiting {
            pending: 1,
            resigned: false
        }
    );
    assert!(
        repo.current_snapshot(apt.id, Channel::Stable)
            .await
            .unwrap()
            .is_none()
    );

    index(&repo, src, 'a', "1.0").await;
    assert_eq!(
        publisher
            .publish(&apt, Channel::Stable, Utc::now())
            .await
            .unwrap(),
        PublishOutcome::Published {
            packages: 1,
            duplicates: vec![]
        }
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
        PublishOutcome::Waiting {
            pending: 1,
            resigned: false
        }
    );
    assert_eq!(
        repo.current_snapshot(apt.id, Channel::Stable)
            .await
            .unwrap()
            .unwrap()
            .id,
        first.id
    );
    index(&repo, src, 'b', "2.0").await;
    assert_eq!(
        publisher
            .publish(&apt, Channel::Stable, Utc::now())
            .await
            .unwrap(),
        PublishOutcome::Published {
            packages: 2,
            duplicates: vec![]
        }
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
            (
                "alpine",
                "stable",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
            ),
            (
                "alpine",
                "prerelease",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
            ),
            (
                "appimage",
                "stable",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
            ),
            (
                "appimage",
                "prerelease",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
            ),
            (
                "apt",
                "stable",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
            ),
            (
                "apt",
                "prerelease",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
            ),
            (
                "arch",
                "stable",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
            ),
            (
                "arch",
                "prerelease",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
            ),
            (
                "fdroid",
                "stable",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
            ),
            (
                "fdroid",
                "prerelease",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
            ),
            (
                "rpm",
                "stable",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
            ),
            (
                "rpm",
                "prerelease",
                PublishOutcome::Published {
                    packages: 0,
                    duplicates: vec![]
                }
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
        .key(PackageFormat::Deb, &"a".repeat(64), src)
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
    let apt_stable = outcomes
        .iter()
        .find(|(s, c, _)| s.format == ShelfFormat::Apt && *c == Channel::Stable)
        .unwrap();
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
        &PublishOutcome::Published {
            packages: 0,
            duplicates: vec![]
        }
    );
}

#[tokio::test]
async fn android_packages_make_an_fdroid_index() {
    let repo = Arc::new(repo().await);
    // Not on GitHub: the index links to the repository on its own forge.
    let codeberg = repo
        .upsert_forge(ForgeKind::Forgejo, "codeberg", "https://codeberg.org")
        .await
        .unwrap();
    let src = repo
        .create_source(
            codeberg.id,
            SourceInput {
                owner: "org".into(),
                repo: "app".into(),
                enabled: true,
                private: false,
                rules: SelectionRules {
                    formats: vec![PackageFormat::Apk],
                    architectures: vec!["arm64".into()],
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
        .id;
    let apk = |tag: &str, sha: char| ReleaseData {
        forge_release_id: tag.into(),
        tag: tag.into(),
        name: None,
        prerelease: false,
        published_at: Utc::now(),
        assets: vec![AssetData {
            forge_asset_id: tag.into(),
            name: format!("app-{tag}.apk"),
            size: 5000,
            sha256: sha.to_string().repeat(64),
            sha256_claimed: false,
            download_url: String::new(),
            content_type: None,
            format: PackageFormat::Apk,
        }],
    };
    repo.sync_releases(src, vec![apk("v2", 'b'), apk("v1", 'a')])
        .await
        .unwrap();
    for (sha, code, abi) in [('a', 1, "arm64-v8a"), ('b', 2, "arm64-v8a,x86_64")] {
        let manifest = shelf_formats::apk::ApkManifest {
            package_name: "org.example.app".into(),
            version_code: code,
            version_name: Some(format!("1.{code}")),
            min_sdk: Some(24),
            target_sdk: Some(35),
            max_sdk: None,
            label: None,
            icon_resource: Some(0x7f08_0001),
            permissions: vec!["android.permission.INTERNET".into()],
            native_code: abi.split(',').map(str::to_owned).collect(),
            signer_sha256: Some("c".repeat(64)),
            icon_sha256: Some("d".repeat(64)),
            icon_size: Some(1234),
        };
        let key = shelf_formats::parser_versions()
            .key(PackageFormat::Apk, &sha.to_string().repeat(64), src)
            .unwrap();
        repo.store_package_meta(
            &key,
            ParsedMeta {
                summary: PackageSummary {
                    name: manifest.package_name.clone(),
                    version: manifest.version(),
                    arch: manifest.arch(),
                },
                data: serde_json::to_string(&manifest).unwrap(),
            },
        )
        .await
        .unwrap();
    }
    let publisher = Publisher::new(
        repo.clone(),
        Signer::generate("t <t@example.test>").unwrap(),
    )
    .with_public_url(Some("https://pkg.example.org/".into()));
    let fdroid = repo
        .find_shelf(ShelfFormat::Fdroid, "default")
        .await
        .unwrap()
        .unwrap();
    let outcome = publisher
        .publish(&fdroid, Channel::Stable, Utc::now())
        .await
        .unwrap();
    assert_eq!(
        outcome,
        PublishOutcome::Published {
            packages: 2,
            duplicates: vec![]
        }
    );

    let snapshot = repo
        .current_snapshot(fdroid.id, Channel::Stable)
        .await
        .unwrap()
        .unwrap();
    let v2_sha = snapshot.files["index-v2.json"].clone();
    let v2: serde_json::Value =
        serde_json::from_slice(&repo.blob(&v2_sha).await.unwrap().unwrap()).unwrap();
    assert_eq!(v2["repo"]["address"], "https://pkg.example.org/fdroid/repo");
    let app = &v2["packages"]["org.example.app"];
    assert_eq!(app["metadata"]["name"]["en-US"], "app");
    assert_eq!(
        app["metadata"]["sourceCode"],
        "https://codeberg.org/org/app"
    );
    assert_eq!(
        app["metadata"]["issueTracker"],
        "https://codeberg.org/org/app/issues"
    );
    assert_eq!(
        app["metadata"]["summary"]["en-US"],
        "org/app releases on codeberg.org"
    );
    assert_eq!(
        app["metadata"]["icon"]["en-US"]["name"],
        format!("/icons/{}.png", "b".repeat(64))
    );
    assert_eq!(app["metadata"]["icon"]["en-US"]["sha256"], "d".repeat(64));
    assert_eq!(app["metadata"]["icon"]["en-US"]["size"], 1234);
    let v = &app["versions"][&"b".repeat(64)];
    assert_eq!(v["file"]["name"], format!("/{}_app-v2.apk", "b".repeat(64)));
    assert_eq!(v["manifest"]["versionCode"], 2);
    assert_eq!(v["manifest"]["signer"]["sha256"][0], "c".repeat(64));
    assert_eq!(
        v["manifest"]["nativecode"],
        serde_json::json!(["arm64-v8a", "x86_64"])
    );

    let entry_sha = snapshot.files["entry.json"].clone();
    let entry: serde_json::Value =
        serde_json::from_slice(&repo.blob(&entry_sha).await.unwrap().unwrap()).unwrap();
    assert_eq!(entry["index"]["name"], format!("/{v2_sha}-index-v2.json"));
    assert_eq!(snapshot.files[&format!("{v2_sha}-index-v2.json")], v2_sha);
    assert_eq!(
        entry["index"]["sha256"], v2_sha,
        "entry.json points at the published index"
    );
    assert_eq!(entry["index"]["numPackages"], 1);

    let v1_sha = snapshot.files["index-v1.json"].clone();
    let v1: serde_json::Value =
        serde_json::from_slice(&repo.blob(&v1_sha).await.unwrap().unwrap()).unwrap();
    assert_eq!(v1["apps"][0]["suggestedVersionCode"], "2");
    assert_eq!(
        v1["packages"]["org.example.app"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        v1["packages"]["org.example.app"][0]["versionCode"], 2,
        "newest first"
    );
}

async fn valid_until(
    repo: &SeaOrmRepository,
    files: &std::collections::BTreeMap<String, String>,
    path: &str,
) -> Option<chrono::DateTime<Utc>> {
    let release = repo.blob(&text(files, path)).await.unwrap().unwrap();
    shelf_formats::apt::release_valid_until(&String::from_utf8(release).unwrap())
}

#[tokio::test]
async fn a_channel_failing_to_publish_is_signed_again_all_the_same() {
    use chrono::Duration;
    let repo = Arc::new(repo().await);
    let src = source(&repo).await;
    repo.sync_releases(src, vec![release("v1", 'a')])
        .await
        .unwrap();
    index(&repo, src, 'a', "1.0").await;
    let signer = Signer::generate("test <t@example.test>").unwrap();
    let publisher = Publisher::new(repo.clone(), signer).with_apt_valid_days(Some(8));
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let now = Utc::now();
    publisher.publish(&apt, Channel::Stable, now).await.unwrap();
    // A new release whose stored header cannot be read: publishing fails.
    repo.sync_releases(src, vec![release("v2", 'b'), release("v1", 'a')])
        .await
        .unwrap();
    let key = shelf_formats::parser_versions()
        .key(PackageFormat::Deb, &"b".repeat(64), src)
        .unwrap();
    repo.store_package_meta(
        &key,
        ParsedMeta {
            summary: PackageSummary {
                name: "gh".into(),
                version: "2.0".into(),
                arch: "amd64".into(),
            },
            data: "\"not a header\"".into(),
        },
    )
    .await
    .unwrap();
    let later = now + Duration::days(5);
    let err = publisher
        .publish(&apt, Channel::Stable, later)
        .await
        .unwrap_err();
    assert!(matches!(err, shelf_sync::PublishError::Meta(..)), "{err}");
    let current = repo
        .current_snapshot(apt.id, Channel::Stable)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.packages, 1);
    let until = valid_until(&repo, &current.files, "dists/stable/Release").await;
    assert!(
        until.is_some_and(|u| (u - (later + Duration::days(8))).num_seconds().abs() <= 2),
        "{until:?}"
    );
}

#[tokio::test]
async fn a_channel_waiting_for_headers_is_signed_again_all_the_same() {
    use chrono::Duration;
    let repo = Arc::new(repo().await);
    let src = source(&repo).await;
    repo.sync_releases(src, vec![release("v1", 'a')])
        .await
        .unwrap();
    index(&repo, src, 'a', "1.0").await;
    let signer = Signer::generate("test <t@example.test>").unwrap();
    let publisher = Publisher::new(repo.clone(), signer).with_apt_valid_days(Some(8));
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let now = Utc::now();
    publisher.publish(&apt, Channel::Stable, now).await.unwrap();
    // A new release whose header is not indexed yet.
    repo.sync_releases(src, vec![release("v2", 'b'), release("v1", 'a')])
        .await
        .unwrap();
    let later = now + Duration::days(5);
    assert_eq!(
        publisher
            .publish(&apt, Channel::Stable, later)
            .await
            .unwrap(),
        PublishOutcome::Waiting {
            pending: 1,
            resigned: true
        }
    );
    let current = repo
        .current_snapshot(apt.id, Channel::Stable)
        .await
        .unwrap()
        .unwrap();
    let until = valid_until(&repo, &current.files, "dists/stable/Release").await;
    assert!(
        until.is_some_and(|u| (u - (later + Duration::days(8))).num_seconds().abs() <= 2),
        "{until:?}"
    );
}

#[tokio::test]
async fn apt_metadata_expires_and_is_signed_again_halfway() {
    use chrono::Duration;
    let repo = Arc::new(repo().await);
    let src = source(&repo).await;
    repo.sync_releases(src, vec![release("v1", 'a')])
        .await
        .unwrap();
    index(&repo, src, 'a', "1.0").await;
    let signer = Signer::generate("test <t@example.test>").unwrap();
    let publisher = Publisher::new(repo.clone(), signer.clone()).with_apt_valid_days(Some(8));
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    let close = |a: Option<chrono::DateTime<Utc>>, b: chrono::DateTime<Utc>| {
        a.is_some_and(|a| (a - b).num_seconds().abs() <= 2)
    };

    let now = Utc::now();
    assert!(matches!(
        publisher.publish(&apt, Channel::Stable, now).await.unwrap(),
        PublishOutcome::Published { .. }
    ));
    let first = repo
        .current_snapshot(apt.id, Channel::Stable)
        .await
        .unwrap()
        .unwrap();
    let until = valid_until(&repo, &first.files, "dists/stable/Release").await;
    assert!(close(until, now + Duration::days(8)), "{until:?}");

    // Signed again once half the validity is gone, with the same packages.
    let soon = now + Duration::days(3);
    assert_eq!(
        publisher
            .publish(&apt, Channel::Stable, soon)
            .await
            .unwrap(),
        PublishOutcome::Unchanged
    );
    let later = now + Duration::days(5);
    assert_eq!(
        publisher
            .publish(&apt, Channel::Stable, later)
            .await
            .unwrap(),
        PublishOutcome::Resigned
    );
    // In place: the kept snapshots are not pushed out.
    let second = repo
        .current_snapshot(apt.id, Channel::Stable)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.id, first.id);
    assert_eq!(second.fingerprint, first.fingerprint);
    assert_eq!(second.signed_at, later);
    assert!(close(second.valid_until, later + Duration::days(8)));
    let until = valid_until(&repo, &second.files, "dists/stable/Release").await;
    assert!(close(until, later + Duration::days(8)), "{until:?}");
    let packages = "dists/stable/main/binary-amd64/Packages";
    assert_eq!(second.files.get(packages), first.files.get(packages));
    assert_ne!(
        second.files.get("dists/stable/InRelease"),
        first.files.get("dists/stable/InRelease")
    );

    // Environments are signed again in place.
    let env = repo
        .create_environment(apt.id, "prod", Channel::Stable)
        .await
        .unwrap();
    let promoted = publisher.promote(&apt, &env, None, later).await.unwrap();
    let until = valid_until(&repo, &promoted.files, "dists/prod/Release").await;
    assert!(close(until, later + Duration::days(8)), "{until:?}");
    let refreshed = publisher
        .refresh_environments(later + Duration::days(1))
        .await
        .unwrap();
    assert!(matches!(refreshed.as_slice(), [(_, _, Ok(false))]));
    let much_later = later + Duration::days(4);
    let refreshed = publisher.refresh_environments(much_later).await.unwrap();
    assert!(matches!(refreshed.as_slice(), [(_, _, Ok(true))]));
    let versions = repo.environment_versions(env.id, 10).await.unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].id, promoted.id);
    let until = valid_until(&repo, &versions[0].files, "dists/prod/Release").await;
    assert!(close(until, much_later + Duration::days(8)), "{until:?}");
    assert_eq!(
        versions[0]
            .files
            .get("dists/prod/main/binary-amd64/Packages"),
        promoted.files.get("dists/prod/main/binary-amd64/Packages")
    );

    // Without the setting, Valid-Until goes at the next round.
    let forever = Publisher::new(repo.clone(), signer);
    assert!(matches!(
        forever
            .publish(&apt, Channel::Stable, much_later)
            .await
            .unwrap(),
        PublishOutcome::Published { .. }
    ));
    let third = repo
        .current_snapshot(apt.id, Channel::Stable)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        valid_until(&repo, &third.files, "dists/stable/Release").await,
        None
    );
    let refreshed = forever.refresh_environments(much_later).await.unwrap();
    assert!(matches!(refreshed.as_slice(), [(_, _, Ok(true))]));
    let versions = repo.environment_versions(env.id, 1).await.unwrap();
    assert_eq!(
        valid_until(&repo, &versions[0].files, "dists/prod/Release").await,
        None
    );
    let refreshed = forever.refresh_environments(much_later).await.unwrap();
    assert!(matches!(refreshed.as_slice(), [(_, _, Ok(false))]));
}

#[tokio::test]
async fn the_same_package_from_two_sources_is_reported() {
    let repo = Arc::new(repo().await);
    let first = source(&repo).await;
    let github = repo.find_forge(ForgeKind::Github).await.unwrap();
    let second = repo
        .create_source(
            github.id,
            SourceInput {
                owner: "fork".into(),
                repo: "cli".into(),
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
        .unwrap()
        .id;
    repo.sync_releases(first, vec![release("v1", 'a'), release("v2", 'c')])
        .await
        .unwrap();
    repo.sync_releases(second, vec![release("v1", 'b')])
        .await
        .unwrap();
    index(&repo, first, 'a', "1.0").await;
    index(&repo, first, 'c', "2.0").await;
    index(&repo, second, 'b', "1.0").await;
    let signer = Signer::generate("test <t@example.test>").unwrap();
    let publisher = Publisher::new(repo.clone(), signer);
    let apt = repo
        .find_shelf(ShelfFormat::Apt, "default")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        publisher
            .publish(&apt, Channel::Stable, Utc::now())
            .await
            .unwrap(),
        PublishOutcome::Published {
            packages: 3,
            duplicates: vec![shelf_sync::Duplicate {
                package: "gh 1.0 (amd64)".into(),
                sources: vec!["cli/cli".into(), "fork/cli".into()],
            }],
        }
    );
}
