//! APT metadata generation: content, hashes and signatures.

use std::collections::HashMap;
use std::io::Read;

use chrono::TimeZone;
use pgp::composed::{CleartextSignedMessage, Deserializable, DetachedSignature, SignedPublicKey};
use sha2::{Digest, Sha256};
use shelf_formats::apt::{AptPackage, Suite, build_suite, pool_path};
use shelf_formats::deb::DebControl;
use shelf_signing::Signer;

fn package(name: &str, version: &str, arch: &str, sha: char) -> AptPackage {
    let control = DebControl::parse(&format!(
        "Package: {name}\nVersion: {version}\nArchitecture: {arch}\nMaintainer: Someone <a@b.c>\n\
         SHA256: forged\nDescription: {name} tool\n with a long description.\n"
    ))
    .unwrap();
    let sha256 = sha.to_string().repeat(64);
    AptPackage {
        filename: pool_path(&sha256, &format!("{name}_{version}_{arch}.deb")),
        control,
        size: 1234,
        sha256,
    }
}

fn suite() -> Suite {
    Suite {
        origin: "Forgeshelf".into(),
        label: "Forgeshelf".into(),
        suite: "stable".into(),
        component: "main".into(),
        description: "Packages from GitHub releases".into(),
        date: chrono::Utc.with_ymd_and_hms(2026, 12, 9, 0, 0, 0).unwrap(),
        valid_until: None,
    }
}

fn hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn generate(packages: &[AptPackage]) -> (Signer, HashMap<String, Vec<u8>>, Vec<String>) {
    let signer = Signer::generate("test <t@example.test>").unwrap();
    let files = build_suite(&suite(), packages, &signer).unwrap();
    let order = files.iter().map(|f| f.path.clone()).collect();
    let map = files.into_iter().map(|f| (f.path, f.bytes)).collect();
    (signer, map, order)
}

fn text(files: &HashMap<String, Vec<u8>>, path: &str) -> String {
    String::from_utf8(files[path].clone()).unwrap_or_else(|_| panic!("{path}"))
}

#[test]
fn packages_lists_each_architecture_with_arch_all_everywhere() {
    let (_, files, _) = generate(&[
        package("tool", "1.0", "amd64", 'a'),
        package("tool", "1.0", "arm64", 'b'),
        package("tool-data", "1.0", "all", 'c'),
    ]);
    let amd64 = text(&files, "dists/stable/main/binary-amd64/Packages");
    let arm64 = text(&files, "dists/stable/main/binary-arm64/Packages");
    assert!(!files.contains_key("dists/stable/main/binary-all/Packages"));

    assert_eq!(amd64.matches("Package: ").count(), 2);
    assert!(amd64.contains("Package: tool\nVersion: 1.0\nArchitecture: amd64\n"));
    assert!(amd64.contains("Package: tool-data\n"));
    assert!(arm64.contains("Architecture: arm64\n") && arm64.contains("Package: tool-data\n"));
    // Repository fields replace the package's own; multi-line values stay.
    assert!(!amd64.contains("SHA256: forged"));
    assert!(amd64.contains(&format!(
        "Filename: pool/aa/{}/tool_1.0_amd64.deb\nSize: 1234\nSHA256: {}\n",
        "a".repeat(64),
        "a".repeat(64)
    )));
    assert!(amd64.contains("Description: tool tool\n with a long description.\n"));

    let mut gz = String::new();
    flate2::read::GzDecoder::new(&files["dists/stable/main/binary-amd64/Packages.gz"][..])
        .read_to_string(&mut gz)
        .unwrap();
    assert_eq!(gz, amd64);
}

#[test]
fn release_lists_every_index_with_its_hash_and_by_hash_copies_exist() {
    let (_, files, order) = generate(&[package("tool", "1.0", "amd64", 'a')]);
    let release = text(&files, "dists/stable/Release");
    assert!(
        release.starts_with(
            "Origin: Forgeshelf\nLabel: Forgeshelf\nSuite: stable\nCodename: stable\n"
        )
    );
    assert!(release.contains("Date: Wed, 09 Dec 2026 00:00:00 UTC\n"));
    assert!(release.contains("Architectures: amd64\nComponents: main\n"));
    assert!(release.contains("Acquire-By-Hash: yes\n"));

    let entries: Vec<&str> = release.split("SHA256:\n").nth(1).unwrap().lines().collect();
    assert_eq!(entries.len(), 2);
    for line in entries {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let (hash, size, path) = (parts[0], parts[1], parts[2]);
        let bytes = &files[&format!("dists/stable/{path}")];
        assert_eq!(hex(bytes), hash, "{path}");
        assert_eq!(bytes.len().to_string(), size, "{path}");
        let dir = path.rsplit_once('/').unwrap().0;
        assert_eq!(
            &files[&format!("dists/stable/{dir}/by-hash/SHA256/{hash}")],
            bytes
        );
    }
    // InRelease is written last.
    assert_eq!(order.last().unwrap(), "dists/stable/InRelease");
}

#[test]
fn release_is_signed_inline_and_detached() {
    let (signer, files, _) = generate(&[package("tool", "1.0", "amd64", 'a')]);
    let (public, _) = SignedPublicKey::from_string(&signer.public_key_armored()).unwrap();
    let release = text(&files, "dists/stable/Release");

    let (inline, _) =
        CleartextSignedMessage::from_string(&text(&files, "dists/stable/InRelease")).unwrap();
    inline.verify(&public).unwrap();
    assert_eq!(inline.signed_text().replace("\r\n", "\n"), release);

    let (detached, _) =
        DetachedSignature::from_string(&text(&files, "dists/stable/Release.gpg")).unwrap();
    detached.verify(&public, release.as_bytes()).unwrap();
}

#[test]
fn an_empty_suite_is_still_valid() {
    let (_, files, _) = generate(&[]);
    assert_eq!(text(&files, "dists/stable/main/binary-all/Packages"), "");
    assert!(text(&files, "dists/stable/Release").contains("Architectures: all\n"));
}

/// Writes a repository built from the real fixtures, for a check with apt
/// itself: `FORGESHELF_APT_OUT=/dir cargo test -p shelf-formats --test apt -- --ignored`.
#[tokio::test]
#[ignore = "writes a repository for an external apt check"]
async fn write_repository_for_apt() {
    use shelf_core::range::LadderReader;
    let out = std::env::var("FORGESHELF_APT_OUT").expect("FORGESHELF_APT_OUT");
    let mut packages = Vec::new();
    for (file, sha) in [
        ("gh_2.63.0_linux_amd64.deb.head", '1'),
        ("bat_0.25.0_amd64.deb.head", '2'),
        ("wezterm-20240203-110809-5046fc22.Ubuntu22.04.deb.head", '3'),
    ] {
        let path = format!("{}/tests/fixtures/{file}", env!("CARGO_MANIFEST_DIR"));
        let bytes = std::fs::read(path).unwrap().into_boxed_slice();
        let control = shelf_formats::deb::read_control(&mut LadderReader::new(bytes))
            .await
            .unwrap();
        let sha256 = sha.to_string().repeat(64);
        packages.push(AptPackage {
            filename: pool_path(&sha256, &file.replace(".head", "")),
            control,
            size: 10_000_000,
            sha256,
        });
    }
    let signer = Signer::generate("Forgeshelf apt check <apt@example.test>").unwrap();
    let mut s = suite();
    s.date = chrono::Utc::now();
    for f in build_suite(&s, &packages, &signer).unwrap() {
        let path = std::path::Path::new(&out).join(&f.path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, f.bytes).unwrap();
    }
    std::fs::write(format!("{out}/public.key"), signer.public_key_armored()).unwrap();
}

#[test]
fn a_release_may_carry_valid_until() {
    let signer = Signer::generate("t <t@example.test>").unwrap();
    let mut suite = suite();
    let until = chrono::Utc.with_ymd_and_hms(2026, 12, 16, 0, 0, 0).unwrap();
    suite.valid_until = Some(until);
    let map = |files: Vec<shelf_formats::File>| -> HashMap<String, Vec<u8>> {
        files.into_iter().map(|f| (f.path, f.bytes)).collect()
    };
    let files = map(build_suite(&suite, &[], &signer).unwrap());
    let release = text(&files, "dists/stable/Release");
    assert!(release.contains(
        "Date: Wed, 09 Dec 2026 00:00:00 UTC\nValid-Until: Wed, 16 Dec 2026 00:00:00 UTC\n"
    ));
    assert_eq!(
        shelf_formats::apt::release_valid_until(&release),
        Some(until)
    );
    let files = map(build_suite(&self::suite(), &[], &signer).unwrap());
    assert_eq!(
        shelf_formats::apt::release_valid_until(&text(&files, "dists/stable/Release")),
        None
    );
}
