//! RPM repository metadata from real package headers.

use std::collections::HashMap;
use std::io::Read;

use chrono::TimeZone;
use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey};
use sha2::{Digest, Sha256};
use shelf_core::range::LadderReader;
use shelf_formats::apt::pool_path;
use shelf_formats::rpm::read_header;
use shelf_formats::rpm_repo::{RpmPackage, build_repo, listed_hashes};
use shelf_signing::Signer;

async fn package(file: &str, sha: char) -> RpmPackage {
    let path = format!("{}/tests/fixtures/{file}", env!("CARGO_MANIFEST_DIR"));
    let bytes = std::fs::read(path).unwrap().into_boxed_slice();
    let header = read_header(&mut LadderReader::new(bytes)).await.unwrap();
    let sha256 = sha.to_string().repeat(64);
    RpmPackage {
        location: pool_path(&sha256, &file.replace(".head", "")),
        header,
        size: 20_000_000,
        sha256,
    }
}

async fn packages() -> Vec<RpmPackage> {
    vec![
        package("systemd-258-1.fc43.x86_64.rpm.head", 'b').await,
        package("gh_2.63.0_linux_amd64.rpm.head", 'a').await,
    ]
}

fn hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn gunzip(data: &[u8]) -> String {
    let mut out = String::new();
    flate2::read::GzDecoder::new(data)
        .read_to_string(&mut out)
        .unwrap();
    out
}

fn generate(packages: &[RpmPackage]) -> (Signer, Vec<shelf_formats::File>) {
    let signer = Signer::generate("test <t@example.test>").unwrap();
    let revision = chrono::Utc.with_ymd_and_hms(2026, 12, 9, 0, 0, 0).unwrap();
    let files = build_repo(packages, revision, &signer).unwrap();
    (signer, files)
}

#[tokio::test]
async fn primary_lists_the_hash_of_every_package() {
    let (_, files) = generate(&packages().await);
    let primary = files
        .iter()
        .find(|f| f.path.ends_with("-primary.xml.gz"))
        .unwrap();
    let mut listed = listed_hashes(&primary.bytes).unwrap();
    listed.sort();
    assert_eq!(listed, ["a".repeat(64), "b".repeat(64)]);
    assert_eq!(listed_hashes(b"not gzip"), None);
}

#[tokio::test]
async fn repomd_points_at_hash_named_blobs_and_is_written_last() {
    let (_, files) = generate(&packages().await);
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        &paths[3..],
        ["repodata/repomd.xml.asc", "repodata/repomd.xml"]
    );
    let by_path: HashMap<&str, &[u8]> = files
        .iter()
        .map(|f| (f.path.as_str(), &f.bytes[..]))
        .collect();

    let repomd = std::str::from_utf8(by_path["repodata/repomd.xml"]).unwrap();
    let doc = roxmltree::Document::parse(repomd).unwrap();
    assert_eq!(
        doc.descendants()
            .find(|n| n.has_tag_name("revision"))
            .unwrap()
            .text(),
        Some("1796774400")
    );
    let data: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("data"))
        .collect();
    assert_eq!(
        data.iter()
            .map(|d| d.attribute("type").unwrap())
            .collect::<Vec<_>>(),
        ["primary", "filelists", "other"]
    );
    for d in data {
        let child = |name: &str| d.children().find(|n| n.has_tag_name(name)).unwrap();
        let href = child("location").attribute("href").unwrap();
        let blob = by_path[href];
        let hash = hex(blob);
        assert_eq!(child("checksum").text(), Some(hash.as_str()));
        assert!(href.starts_with(&format!("repodata/{hash}-")), "{href}");
        assert_eq!(child("size").text().unwrap(), blob.len().to_string());
        let xml = gunzip(blob);
        assert_eq!(
            child("open-checksum").text(),
            Some(hex(xml.as_bytes()).as_str())
        );
        assert_eq!(child("open-size").text().unwrap(), xml.len().to_string());
        // Every blob is well-formed XML.
        roxmltree::Document::parse(&xml).unwrap_or_else(|e| panic!("{href}: {e}"));
    }
}

#[tokio::test]
async fn primary_filelists_and_other_describe_the_packages() {
    let (_, files) = generate(&packages().await);
    let blob = |kind: &str| {
        gunzip(
            &files
                .iter()
                .find(|f| f.path.ends_with(&format!("-{kind}.xml.gz")))
                .unwrap()
                .bytes,
        )
    };

    let primary = blob("primary");
    assert!(primary.contains("packages=\"2\""));
    // Sorted by name: gh before systemd.
    assert!(
        primary.find("<name>gh</name>").unwrap() < primary.find("<name>systemd</name>").unwrap()
    );
    assert!(primary.contains("<version epoch=\"0\" ver=\"258\" rel=\"1.fc43\"/>"));
    assert!(primary.contains(&format!(
        "<checksum type=\"sha256\" pkgid=\"YES\">{}</checksum>",
        "a".repeat(64)
    )));
    assert!(primary.contains(&format!(
        "<location href=\"pool/aa/{}/gh_2.63.0_linux_amd64.rpm\"/>",
        "a".repeat(64)
    )));
    assert!(primary.contains("<summary>GitHub’s official command line tool.</summary>"));
    assert!(primary.contains("<rpm:header-range start=\"117696\" end=\"305941\"/>"));
    assert!(primary.contains("<file>/usr/bin/gh</file>"));
    assert!(
        !primary.contains("rpmlib("),
        "rpmlib features are not listed"
    );
    assert!(
        primary.contains(" pre=\"1\""),
        "systemd has scriptlet prerequisites"
    );

    let filelists = blob("filelists");
    let doc = roxmltree::Document::parse(&filelists).unwrap();
    let count = |name: &str| {
        doc.descendants()
            .find(|n| n.has_tag_name("package") && n.attribute("name") == Some(name))
            .unwrap()
            .children()
            .filter(|n| n.has_tag_name("file"))
            .count()
    };
    assert_eq!((count("gh"), count("systemd")), (202, 1025));
    assert!(filelists.contains("<file type=\"dir\">"));

    let other = blob("other");
    assert!(other.contains("Zbigniew Jędrzejewski-Szmek &lt;zbyszek@in.waw.pl&gt; - 258-1"));
    let doc = roxmltree::Document::parse(&other).unwrap();
    assert_eq!(
        doc.descendants()
            .filter(|n| n.has_tag_name("changelog"))
            .count(),
        10
    );
}

#[tokio::test]
async fn repomd_signature_verifies() {
    let (signer, files) = generate(&packages().await);
    let (public, _) = SignedPublicKey::from_string(&signer.public_key_armored()).unwrap();
    let get = |p: &str| &files.iter().find(|f| f.path == p).unwrap().bytes;
    let (sig, _) = DetachedSignature::from_string(
        std::str::from_utf8(get("repodata/repomd.xml.asc")).unwrap(),
    )
    .unwrap();
    sig.verify(&public, get("repodata/repomd.xml")).unwrap();
}

#[tokio::test]
async fn an_empty_repository_is_valid() {
    let (_, files) = generate(&[]);
    let primary = gunzip(&files[0].bytes);
    assert!(primary.contains("packages=\"0\""));
    roxmltree::Document::parse(&primary).unwrap();
}

/// Writes a repository built from the real fixtures, for a check with dnf:
/// `FORGESHELF_RPM_OUT=/dir cargo test -p shelf-formats --test rpm_repo -- --ignored`.
#[tokio::test]
#[ignore = "writes a repository for an external dnf check"]
async fn write_repository_for_dnf() {
    let out = std::env::var("FORGESHELF_RPM_OUT").expect("FORGESHELF_RPM_OUT");
    let signer = Signer::generate("Forgeshelf dnf check <dnf@example.test>").unwrap();
    for f in build_repo(&packages().await, chrono::Utc::now(), &signer).unwrap() {
        let path = std::path::Path::new(&out).join(&f.path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, f.bytes).unwrap();
    }
    std::fs::write(format!("{out}/public.key"), signer.public_key_armored()).unwrap();
}
