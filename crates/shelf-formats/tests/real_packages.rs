//! Parsers on prefixes of real packages (see `fixtures/README.md`). The
//! expected values come from an independent extraction, not from the
//! parsers themselves.

use shelf_core::range::LadderReader;
use shelf_formats::deb::read_control;
use shelf_formats::rpm::{FileKind, read_header};

fn fixture(name: &str) -> Box<[u8]> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into_boxed_slice()
}

#[tokio::test]
async fn debs_with_each_control_compression() {
    for (file, package, version, maintainer, fields) in [
        (
            "gh_2.63.0_linux_amd64.deb.head",
            "gh",
            "2.63.0",
            "GitHub",
            10,
        ),
        (
            "bat_0.25.0_amd64.deb.head",
            "bat",
            "0.25.0",
            "David Peter <mail@david-peter.de>",
            10,
        ),
        (
            "wezterm-20240203-110809-5046fc22.Ubuntu22.04.deb.head",
            "wezterm",
            "20240203-110809-5046fc22",
            "Wez Furlong <wez@wezfurlong.org>",
            11,
        ),
    ] {
        let mut reader = LadderReader::new(fixture(file));
        let control = read_control(&mut reader)
            .await
            .unwrap_or_else(|e| panic!("{file}: {e}"));
        assert_eq!(control.package(), package, "{file}");
        assert_eq!(control.version(), version, "{file}");
        assert_eq!(control.architecture(), "amd64", "{file}");
        assert_eq!(control.get("Maintainer"), Some(maintainer), "{file}");
        assert_eq!(control.fields.len(), fields, "{file}");
        assert_eq!(reader.requests(), 1, "{file}");
    }
}

#[tokio::test]
async fn rpm_from_a_github_release() {
    let mut reader = LadderReader::new(fixture("gh_2.63.0_linux_amd64.rpm.head"));
    let h = read_header(&mut reader).await.unwrap();
    assert_eq!(reader.requests(), 1);
    assert_eq!(
        (
            h.name.as_str(),
            h.epoch,
            h.version.as_str(),
            h.release.as_str(),
            h.arch.as_str()
        ),
        ("gh", Some(0), "2.63.0", "1", "x86_64")
    );
    assert_eq!(h.summary, "GitHub’s official command line tool.");
    assert_eq!((h.header_start, h.header_end), (880, 27680));
    assert_eq!(h.files.len(), 202);
    assert!(
        h.files
            .iter()
            .any(|f| f.path == "/usr/bin/gh" && f.kind == FileKind::File)
    );
    assert_eq!((h.requires.len(), h.provides.len()), (1, 1));
    assert!(h.changelog.is_empty());
}

#[tokio::test]
async fn large_fedora_rpm_with_utf8_changelog() {
    let mut reader = LadderReader::new(fixture("systemd-258-1.fc43.x86_64.rpm.head"));
    let h = read_header(&mut reader).await.unwrap();
    // 64 KiB, then 256 KiB (signature ends past the first step), then the
    // 1 MiB step for a header ending at 299 KiB.
    assert_eq!(reader.requests(), 3);
    assert_eq!(
        (
            h.name.as_str(),
            h.epoch,
            h.version.as_str(),
            h.release.as_str(),
            h.arch.as_str()
        ),
        ("systemd", None, "258", "1.fc43", "x86_64")
    );
    assert_eq!(h.summary, "System and Service Manager");
    assert_eq!((h.header_start, h.header_end), (117_696, 305_941));
    assert_eq!(h.files.len(), 1025);
    assert_eq!((h.requires.len(), h.provides.len()), (92, 25));
    assert_eq!(h.changelog.len(), 31);
    assert!(
        h.changelog
            .iter()
            .any(|c| c.author == "Zbigniew Jędrzejewski-Szmek <zbyszek@in.waw.pl> - 258-1"),
        "{:?}",
        h.changelog.first()
    );
    assert!(h.files.iter().any(|f| f.kind == FileKind::Dir));
    assert!(h.requires.iter().any(|d| d.is_rpmlib()));
}
