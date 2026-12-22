//! `.deb` parsing on packages built in memory, one per control.tar
//! compression. Real packages: `real_packages.rs`.

use std::io::Write;

use shelf_core::range::{LadderReader, RangeError};
use shelf_formats::FormatError;
use shelf_formats::deb::read_control;

const CONTROL: &str = "Package: hello\nVersion: 1:2.10-3\nArchitecture: amd64\n\
Maintainer: Someone <someone@example.org>\nInstalled-Size: 280\n\
Depends: libc6 (>= 2.34)\nDescription: example package\n greets the world.\n";

fn control_tar(control: &str) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, data) in [
        (
            "./md5sums",
            "d41d8cd98f00b204e9800998ecf8427e  usr/bin/hello\n",
        ),
        ("./control", control),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, path, data.as_bytes())
            .unwrap();
    }
    builder.into_inner().unwrap()
}

fn compress(suffix: &str, data: &[u8]) -> Vec<u8> {
    match suffix {
        "" => data.to_vec(),
        ".gz" => {
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(data).unwrap();
            enc.finish().unwrap()
        }
        ".xz" => {
            let mut enc =
                lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(6))
                    .unwrap();
            enc.write_all(data).unwrap();
            enc.finish().unwrap()
        }
        ".zst" => {
            ruzstd::encoding::compress_to_vec(data, ruzstd::encoding::CompressionLevel::Fastest)
        }
        other => panic!("no encoder for {other}"),
    }
}

fn ar_member(out: &mut Vec<u8>, name: &str, data: &[u8]) {
    let header = format!(
        "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
        format!("{name}/"),
        0,
        0,
        0,
        100644,
        data.len()
    );
    assert_eq!(header.len(), 60);
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(b'\n');
    }
}

fn deb_with(members: &[(&str, Vec<u8>)]) -> Box<[u8]> {
    let mut out = b"!<arch>\n".to_vec();
    for (name, data) in members {
        ar_member(&mut out, name, data);
    }
    out.into_boxed_slice()
}

fn deb(compression: &str) -> Box<[u8]> {
    deb_with(&[
        ("debian-binary", b"2.0\n".to_vec()),
        (
            &format!("control.tar{compression}"),
            compress(compression, &control_tar(CONTROL)),
        ),
        ("data.tar.xz", vec![0xAA; 300_000]),
    ])
}

#[tokio::test]
async fn every_control_compression_is_read_in_one_request() {
    for compression in ["", ".gz", ".xz", ".zst"] {
        let mut reader = LadderReader::new(deb(compression));
        let control = read_control(&mut reader)
            .await
            .unwrap_or_else(|e| panic!("{compression}: {e}"));
        assert_eq!(control.package(), "hello", "{compression}");
        assert_eq!(control.version(), "1:2.10-3");
        assert_eq!(control.architecture(), "amd64");
        assert_eq!(
            control.get("Description"),
            Some("example package\n greets the world.")
        );
        assert_eq!(reader.requests(), 1, "{compression}");
    }
}

#[tokio::test]
async fn a_large_control_member_climbs_the_ladder() {
    // Incompressible padding file pushes control.tar past the first step.
    let mut builder = tar::Builder::new(Vec::new());
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let noise: Vec<u8> = (0..200_000)
        .map(|_| {
            // xorshift64: incompressible enough for gzip.
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect();
    let mut header = tar::Header::new_gnu();
    header.set_size(noise.len() as u64);
    header.set_cksum();
    builder
        .append_data(&mut header, "./md5sums", &noise[..])
        .unwrap();
    let mut header = tar::Header::new_gnu();
    header.set_size(CONTROL.len() as u64);
    header.set_cksum();
    builder
        .append_data(&mut header, "./control", CONTROL.as_bytes())
        .unwrap();
    let tar = builder.into_inner().unwrap();

    let file = deb_with(&[
        ("debian-binary", b"2.0\n".to_vec()),
        ("control.tar.gz", compress(".gz", &tar)),
        ("data.tar.xz", vec![0; 10]),
    ]);
    let mut reader = LadderReader::new(file);
    assert_eq!(read_control(&mut reader).await.unwrap().package(), "hello");
    assert_eq!(reader.requests(), 2);
}

#[tokio::test]
async fn vendor_members_before_control_are_skipped() {
    let file = deb_with(&[
        ("debian-binary", b"2.0\n".to_vec()),
        ("_vendor", b"odd length".to_vec()[..9].to_vec()),
        ("control.tar.gz", compress(".gz", &control_tar(CONTROL))),
        ("data.tar.gz", vec![0; 10]),
    ]);
    let control = read_control(&mut LadderReader::new(file)).await.unwrap();
    assert_eq!(control.package(), "hello");
}

#[tokio::test]
async fn invalid_packages_are_rejected() {
    let not_ar: Box<[u8]> = b"PK\x03\x04 a zip file, not a deb"
        .to_vec()
        .into_boxed_slice();
    assert!(matches!(
        read_control(&mut LadderReader::new(not_ar)).await,
        Err(FormatError::Invalid(_))
    ));

    let wrong_first = deb_with(&[("control.tar.gz", compress(".gz", &control_tar(CONTROL)))]);
    assert!(matches!(
        read_control(&mut LadderReader::new(wrong_first)).await,
        Err(FormatError::Invalid(_))
    ));

    let future = deb_with(&[("debian-binary", b"3.0\n".to_vec())]);
    assert!(matches!(
        read_control(&mut LadderReader::new(future)).await,
        Err(FormatError::Unsupported(_))
    ));

    let bzip = deb_with(&[
        ("debian-binary", b"2.0\n".to_vec()),
        ("control.tar.bz2", vec![1, 2, 3]),
    ]);
    assert!(matches!(
        read_control(&mut LadderReader::new(bzip)).await,
        Err(FormatError::Unsupported(_))
    ));

    let no_control = deb_with(&[
        ("debian-binary", b"2.0\n".to_vec()),
        ("data.tar.xz", vec![0; 4]),
    ]);
    assert!(matches!(
        read_control(&mut LadderReader::new(no_control)).await,
        Err(FormatError::Invalid(_))
    ));

    let mut truncated = deb(".gz").into_vec();
    truncated.truncate(200);
    assert_eq!(
        read_control(&mut LadderReader::new(truncated.into_boxed_slice())).await,
        Err(FormatError::Range(RangeError::UnexpectedEof { size: 200 }))
    );

    let missing = deb_with(&[
        ("debian-binary", b"2.0\n".to_vec()),
        (
            "control.tar.gz",
            compress(".gz", &control_tar("Package: x\nVersion: 1\n")),
        ),
    ]);
    assert_eq!(
        read_control(&mut LadderReader::new(missing)).await,
        Err(FormatError::MissingField("Architecture"))
    );
}

#[tokio::test]
async fn decompression_bombs_are_stopped() {
    // 40 MiB of zeros compress to a few dozen kilobytes.
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let zeros = vec![0u8; 1024 * 1024];
    for _ in 0..40 {
        enc.write_all(&zeros).unwrap();
    }
    let bomb = deb_with(&[
        ("debian-binary", b"2.0\n".to_vec()),
        ("control.tar.gz", enc.finish().unwrap()),
    ]);
    assert!(matches!(
        read_control(&mut LadderReader::new(bomb)).await,
        Err(FormatError::TooLarge { .. })
    ));
}

/// Real packages from GitHub releases, read over HTTP through the CDN
/// redirect. `cargo test -p shelf-formats --test deb -- --ignored`
#[tokio::test]
#[ignore = "needs network access to github.com"]
async fn live_github_packages() {
    use shelf_forge::{Forge, GitHub};
    let forge = GitHub::new("https://api.github.com", None).unwrap();
    for (url, package, version) in [
        (
            "https://github.com/sharkdp/bat/releases/download/v0.25.0/bat_0.25.0_amd64.deb",
            "bat",
            "0.25.0",
        ),
        (
            "https://github.com/cli/cli/releases/download/v2.63.0/gh_2.63.0_linux_amd64.deb",
            "gh",
            "2.63.0",
        ),
    ] {
        let mut reader = LadderReader::new(forge.range_reader(
            &shelf_forge::SourceOrigin::new(Default::default(), "o", "r"),
            url,
        ));
        let control = read_control(&mut reader)
            .await
            .unwrap_or_else(|e| panic!("{url}: {e}"));
        assert_eq!(control.package(), package);
        assert_eq!(control.version(), version);
        assert_eq!(control.architecture(), "amd64");
        assert_eq!(reader.requests(), 1, "{url}");
    }
}
