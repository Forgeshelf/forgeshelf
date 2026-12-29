//! Environments: metadata copied under another name, re-dated, re-signed.

use chrono::{TimeZone, Utc};
use pgp::composed::{CleartextSignedMessage, Deserializable, DetachedSignature, SignedPublicKey};
use sha2::{Digest, Sha256};
use shelf_formats::apt::{AptPackage, Suite, build_suite, pool_path};
use shelf_formats::deb::DebControl;
use shelf_formats::environment::{retarget_apt, retarget_fdroid, retarget_rpm};
use shelf_formats::fdroid::{FdroidRepo, build_index};
use shelf_signing::Signer;

fn pairs(files: Vec<shelf_formats::File>) -> Vec<(String, Vec<u8>)> {
    files.into_iter().map(|f| (f.path, f.bytes)).collect()
}

fn get<'a>(files: &'a [shelf_formats::File], path: &str) -> &'a [u8] {
    &files
        .iter()
        .find(|f| f.path == path)
        .unwrap_or_else(|| panic!("{path}"))
        .bytes
}

#[test]
fn apt_suites_are_renamed_redated_and_signed_again() {
    let signer = Signer::generate("t <t@example.test>").unwrap();
    let control =
        DebControl::parse("Package: gh\nVersion: 2.0\nArchitecture: amd64\nDescription: d\n")
            .unwrap();
    let packages = [AptPackage {
        filename: pool_path(&"a".repeat(64), "gh_2.0_amd64.deb"),
        control,
        size: 10,
        sha256: "a".repeat(64),
    }];
    let suite = Suite {
        origin: "Forgeshelf".into(),
        label: "Forgeshelf".into(),
        suite: "stable".into(),
        component: "main".into(),
        description: "d".into(),
        date: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
        valid_until: None,
    };
    let stable = pairs(build_suite(&suite, &packages, &signer).unwrap());
    let date = Utc.with_ymd_and_hms(2026, 12, 9, 22, 0, 0).unwrap();
    let prod = retarget_apt(&stable, "stable", "prod", date, None, &signer).unwrap();

    assert!(prod.iter().all(|f| f.path.starts_with("dists/prod/")));
    assert_eq!(prod.len(), stable.len());
    let release = String::from_utf8(get(&prod, "dists/prod/Release").to_vec()).unwrap();
    assert!(release.contains("Suite: prod\nCodename: prod\n"));
    assert!(release.contains("Date: Wed, 09 Dec 2026 22:00:00 UTC\n"));
    // Same indexes: the checksums still hold.
    let packages_file = get(&prod, "dists/prod/main/binary-amd64/Packages");
    let hash: String = Sha256::digest(packages_file)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert!(release.contains(&hash));
    assert_eq!(
        packages_file,
        &stable
            .iter()
            .find(|(p, _)| p == "dists/stable/main/binary-amd64/Packages")
            .unwrap()
            .1[..]
    );

    let (public, _) = SignedPublicKey::from_string(&signer.public_key_armored()).unwrap();
    let in_release = String::from_utf8(get(&prod, "dists/prod/InRelease").to_vec()).unwrap();
    let (inline, _) = CleartextSignedMessage::from_string(&in_release).unwrap();
    inline.verify(&public).unwrap();
    assert_eq!(inline.signed_text().replace("\r\n", "\n"), release);
    let gpg = String::from_utf8(get(&prod, "dists/prod/Release.gpg").to_vec()).unwrap();
    let (detached, _) = DetachedSignature::from_string(&gpg).unwrap();
    detached.verify(&public, release.as_bytes()).unwrap();

    // A rollback: from the environment to itself, dated again.
    let later = Utc.with_ymd_and_hms(2026, 12, 10, 8, 0, 0).unwrap();
    let again = retarget_apt(&pairs(prod), "prod", "prod", later, None, &signer).unwrap();
    let release = String::from_utf8(get(&again, "dists/prod/Release").to_vec()).unwrap();
    assert!(release.contains("Date: Thu, 10 Dec 2026 08:00:00 UTC"));
    assert!(!release.contains("Valid-Until"));

    // Valid-Until follows the date, replaced or dropped at each signature.
    let until = Utc.with_ymd_and_hms(2026, 12, 17, 8, 0, 0).unwrap();
    let valid = retarget_apt(&pairs(again), "prod", "prod", later, Some(until), &signer).unwrap();
    let release = String::from_utf8(get(&valid, "dists/prod/Release").to_vec()).unwrap();
    assert!(release.contains(
        "Date: Thu, 10 Dec 2026 08:00:00 UTC\nValid-Until: Thu, 17 Dec 2026 08:00:00 UTC\n"
    ));
    assert_eq!(
        shelf_formats::apt::release_valid_until(&release),
        Some(until)
    );
    let later_until = Utc.with_ymd_and_hms(2026, 12, 20, 0, 0, 0).unwrap();
    let renewed = retarget_apt(
        &pairs(valid.clone()),
        "prod",
        "prod",
        later,
        Some(later_until),
        &signer,
    )
    .unwrap();
    let release = String::from_utf8(get(&renewed, "dists/prod/Release").to_vec()).unwrap();
    assert_eq!(release.matches("Valid-Until").count(), 1);
    assert_eq!(
        shelf_formats::apt::release_valid_until(&release),
        Some(later_until)
    );
    let dropped = retarget_apt(&pairs(valid), "prod", "prod", later, None, &signer).unwrap();
    let release = String::from_utf8(get(&dropped, "dists/prod/Release").to_vec()).unwrap();
    assert!(!release.contains("Valid-Until"));
}

#[test]
fn rpm_repositories_get_a_new_revision() {
    let signer = Signer::generate("t <t@example.test>").unwrap();
    let old = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
    let repo = pairs(shelf_formats::rpm_repo::build_repo(&[], old, &signer).unwrap());
    let now = Utc.with_ymd_and_hms(2026, 12, 9, 22, 0, 0).unwrap();
    let prod = retarget_rpm(&repo, now, &signer).unwrap();
    let repomd = String::from_utf8(get(&prod, "repodata/repomd.xml").to_vec()).unwrap();
    assert!(repomd.contains(&format!("<revision>{}</revision>", now.timestamp())));
    assert_eq!(prod.len(), repo.len());
    let (public, _) = SignedPublicKey::from_string(&signer.public_key_armored()).unwrap();
    let asc = String::from_utf8(get(&prod, "repodata/repomd.xml.asc").to_vec()).unwrap();
    let (detached, _) = DetachedSignature::from_string(&asc).unwrap();
    detached.verify(&public, repomd.as_bytes()).unwrap();
}

#[test]
fn fdroid_indexes_announce_the_environment_and_a_new_timestamp() {
    let repo = FdroidRepo {
        name: "Forgeshelf".into(),
        description: "d".into(),
        address: "https://pkg.example/fdroid/repo".into(),
        timestamp: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
    };
    let stable = pairs(build_index(&repo, &[]));
    let now = Utc.with_ymd_and_hms(2026, 12, 9, 22, 0, 0).unwrap();
    let jar = shelf_signing::jar::JarSigner::generate("t").unwrap();
    let prod = retarget_fdroid(
        &stable,
        "https://pkg.example/fdroid/prod/repo",
        now,
        Some(&jar),
    )
    .unwrap();
    let v2: serde_json::Value = serde_json::from_slice(get(&prod, "index-v2.json")).unwrap();
    assert_eq!(
        v2["repo"]["address"],
        "https://pkg.example/fdroid/prod/repo"
    );
    assert_eq!(v2["repo"]["timestamp"], now.timestamp_millis());
    let entry: serde_json::Value = serde_json::from_slice(get(&prod, "entry.json")).unwrap();
    let hash: String = Sha256::digest(get(&prod, "index-v2.json"))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(entry["index"]["sha256"], hash);
    let named = format!("{hash}-index-v2.json");
    assert_eq!(entry["index"]["name"], format!("/{named}"));
    assert_eq!(get(&prod, &named), get(&prod, "index-v2.json"));
    assert_eq!(entry["timestamp"], now.timestamp_millis());
    assert!(get(&prod, "entry.jar").starts_with(b"PK"));
    assert_eq!(prod.last().unwrap().path, "entry.json", "entry.json last");
}
