//! `.rpm` parsing on packages built in memory. Real packages:
//! `real_packages.rs`.

use shelf_core::range::{LadderReader, RangeError};
use shelf_formats::FormatError;
use shelf_formats::rpm::{FileKind, read_header, sense};

enum Value {
    Int16(Vec<u16>),
    Int32(Vec<u32>),
    Int64(Vec<u64>),
    Str(&'static str),
    Strings(Vec<String>),
    I18n(&'static str),
}

/// Builds a header structure: intro, index, aligned data store.
fn header(entries: &[(u32, Value)]) -> Vec<u8> {
    let mut index = Vec::new();
    let mut store: Vec<u8> = Vec::new();
    for (tag, value) in entries {
        let (kind, align, count, bytes): (u32, usize, usize, Vec<u8>) = match value {
            Value::Int16(v) => (
                3,
                2,
                v.len(),
                v.iter().flat_map(|x| x.to_be_bytes()).collect(),
            ),
            Value::Int32(v) => (
                4,
                4,
                v.len(),
                v.iter().flat_map(|x| x.to_be_bytes()).collect(),
            ),
            Value::Int64(v) => (
                5,
                8,
                v.len(),
                v.iter().flat_map(|x| x.to_be_bytes()).collect(),
            ),
            Value::Str(s) => (6, 1, 1, [s.as_bytes(), &[0]].concat()),
            Value::I18n(s) => (9, 1, 1, [s.as_bytes(), &[0]].concat()),
            Value::Strings(v) => (
                8,
                1,
                v.len(),
                v.iter()
                    .flat_map(|s| [s.as_bytes(), &[0]].concat())
                    .collect(),
            ),
        };
        while !store.len().is_multiple_of(align) {
            store.push(0);
        }
        for field in [*tag, kind, store.len() as u32, count as u32] {
            index.extend_from_slice(&field.to_be_bytes());
        }
        store.extend_from_slice(&bytes);
    }
    let mut out = vec![0x8E, 0xAD, 0xE8, 0x01, 0, 0, 0, 0];
    out.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    out.extend_from_slice(&(store.len() as u32).to_be_bytes());
    out.extend_from_slice(&index);
    out.extend_from_slice(&store);
    out
}

fn lead() -> Vec<u8> {
    let mut lead = vec![0xED, 0xAB, 0xEE, 0xDB, 3, 0];
    lead.resize(96, 0);
    lead
}

fn rpm(main: &[(u32, Value)]) -> (Box<[u8]>, u64, u64) {
    let mut out = lead();
    // Signature header of an odd length, to exercise the 8-byte padding.
    out.extend(header(&[
        (1000, Value::Int32(vec![123_456])),
        (269, Value::Str("abc")),
    ]));
    while !out.len().is_multiple_of(8) {
        out.push(0);
    }
    let start = out.len() as u64;
    out.extend(header(main));
    let end = out.len() as u64;
    out.extend(vec![0x5A; 200_000]); // payload, never read
    (out.into_boxed_slice(), start, end)
}

fn strings(v: &[&str]) -> Value {
    Value::Strings(v.iter().map(|s| (*s).to_owned()).collect())
}

fn hello() -> Vec<(u32, Value)> {
    vec![
        (1000, Value::Str("hello")),
        (1001, Value::Str("2.12.1")),
        (1002, Value::Str("3.fc43")),
        (1003, Value::Int32(vec![1])),
        (
            1004,
            Value::I18n("Prints a familiar, friendly greeting — « bonjour » 日本"),
        ),
        (1005, Value::I18n("Hello prints a greeting.\nTwo lines.")),
        (1006, Value::Int32(vec![1_733_000_000])),
        (1009, Value::Int32(vec![180_000])),
        (1014, Value::Str("GPL-3.0-or-later")),
        (1020, Value::Str("https://www.gnu.org/software/hello/")),
        (1022, Value::Str("x86_64")),
        (1030, Value::Int16(vec![0o100755, 0o040755, 0o100644])),
        (1037, Value::Int32(vec![0, 0, 1 << 6])),
        (1044, Value::Str("hello-2.12.1-3.fc43.src.rpm")),
        (1047, strings(&["hello", "hello(x86-64)"])),
        (
            1048,
            Value::Int32(vec![
                sense::GREATER | sense::EQUAL,
                sense::RPMLIB | sense::LESS | sense::EQUAL,
                sense::SCRIPT_POST,
            ]),
        ),
        (
            1049,
            strings(&[
                "libc.so.6()(64bit)",
                "rpmlib(CompressedFileNames)",
                "/bin/sh",
            ]),
        ),
        (1050, strings(&["", "3.0.4-1", ""])),
        (1080, Value::Int32(vec![1_732_000_000])),
        (1081, strings(&["Jane Doe <jane@example.org> - 2.12.1-3"])),
        (1082, strings(&["- Rebuilt"])),
        (1112, Value::Int32(vec![0, sense::EQUAL])),
        (1113, strings(&["", "2.12.1-3.fc43"])),
        (1116, Value::Int32(vec![0, 1, 2])),
        (1117, strings(&["hello", "hello", "hello.log"])),
        (
            1118,
            strings(&["/usr/bin/", "/usr/share/doc/", "/var/log/"]),
        ),
        (5009, Value::Int64(vec![5_000_000_000])),
        (5046, strings(&["hello-doc"])),
        (5048, Value::Int32(vec![0])),
        (5047, strings(&[""])),
    ]
}

#[tokio::test]
async fn a_header_is_read_in_one_request() {
    let (file, start, end) = rpm(&hello());
    let mut reader = LadderReader::new(file);
    let h = read_header(&mut reader).await.unwrap();
    assert_eq!(reader.requests(), 1);

    assert_eq!(
        (
            h.name.as_str(),
            h.epoch,
            h.version.as_str(),
            h.release.as_str()
        ),
        ("hello", Some(1), "2.12.1", "3.fc43")
    );
    assert_eq!(h.arch, "x86_64");
    assert_eq!(
        h.summary,
        "Prints a familiar, friendly greeting — « bonjour » 日本"
    );
    assert_eq!(h.description, "Hello prints a greeting.\nTwo lines.");
    assert_eq!(h.license.as_deref(), Some("GPL-3.0-or-later"));
    assert_eq!(h.source_rpm.as_deref(), Some("hello-2.12.1-3.fc43.src.rpm"));
    assert_eq!(h.build_time, Some(1_733_000_000));
    // LONGSIZE wins over SIZE.
    assert_eq!(h.installed_size, Some(5_000_000_000));
    assert_eq!((h.header_start, h.header_end), (start, end));

    assert_eq!(h.provides.len(), 2);
    assert_eq!(h.provides[1].comparison(), Some("EQ"));
    assert_eq!(h.provides[1].version, "2.12.1-3.fc43");
    assert_eq!(h.requires[0].comparison(), Some("GE"));
    assert!(h.requires[1].is_rpmlib());
    assert!(h.requires[2].is_prereq());
    assert_eq!(h.recommends[0].name, "hello-doc");
    assert!(h.conflicts.is_empty() && h.obsoletes.is_empty());

    let files: Vec<_> = h.files.iter().map(|f| (f.path.as_str(), f.kind)).collect();
    assert_eq!(
        files,
        [
            ("/usr/bin/hello", FileKind::File),
            ("/usr/share/doc/hello", FileKind::Dir),
            ("/var/log/hello.log", FileKind::Ghost),
        ]
    );
    assert_eq!(h.changelog.len(), 1);
    assert_eq!(h.changelog[0].text, "- Rebuilt");
    assert_eq!(h.changelog[0].time, 1_732_000_000);
}

#[tokio::test]
async fn old_style_file_names_are_read() {
    let mut main: Vec<_> = hello()
        .into_iter()
        .filter(|(t, _)| !matches!(t, 1116..=1118))
        .collect();
    main.push((
        1027,
        strings(&[
            "/usr/bin/hello",
            "/usr/share/doc/hello",
            "/var/log/hello.log",
        ]),
    ));
    let (file, _, _) = rpm(&main);
    let h = read_header(&mut LadderReader::new(file)).await.unwrap();
    assert_eq!(h.files[0].path, "/usr/bin/hello");
    assert_eq!(h.files[2].kind, FileKind::Ghost);
}

#[tokio::test]
async fn a_large_header_climbs_the_ladder() {
    let count = 20_000;
    let mut main: Vec<_> = hello()
        .into_iter()
        .filter(|(t, _)| !matches!(t, 1030 | 1037 | 1116..=1118))
        .collect();
    main.push((1116, Value::Int32(vec![0; count])));
    main.push((
        1117,
        Value::Strings((0..count).map(|i| format!("file-{i:05}.txt")).collect()),
    ));
    main.push((1118, strings(&["/usr/share/hello/"])));
    let (file, _, end) = rpm(&main);
    assert!(end > 256 * 1024, "header of {end} bytes");

    let mut reader = LadderReader::new(file);
    let h = read_header(&mut reader).await.unwrap();
    assert_eq!(h.files.len(), count);
    assert_eq!(h.files[count - 1].path, "/usr/share/hello/file-19999.txt");
    assert_eq!(reader.requests(), 2);
}

#[tokio::test]
async fn invalid_packages_are_rejected() {
    let deb: Box<[u8]> = b"!<arch>\ndebian-binary".to_vec().into_boxed_slice();
    assert!(matches!(
        read_header(&mut LadderReader::new(deb)).await,
        Err(FormatError::Invalid(_))
    ));

    let mut old = lead();
    old[4] = 2;
    old.resize(200, 0);
    assert!(matches!(
        read_header(&mut LadderReader::new(old.into_boxed_slice())).await,
        Err(FormatError::Unsupported(_))
    ));

    let missing: Vec<_> = hello().into_iter().filter(|(t, _)| *t != 1022).collect();
    assert_eq!(
        read_header(&mut LadderReader::new(rpm(&missing).0)).await,
        Err(FormatError::MissingField("Arch"))
    );

    let mut spaced = hello();
    spaced.retain(|(t, _)| *t != 1022);
    spaced.push((1022, Value::Str("x86_64 aarch64")));
    assert!(matches!(
        read_header(&mut LadderReader::new(rpm(&spaced).0)).await,
        Err(FormatError::Invalid(_))
    ));

    let mut bad_kind = hello();
    bad_kind.push((1020, Value::Int32(vec![1])));
    bad_kind.retain(|(t, v)| *t != 1020 || matches!(v, Value::Int32(_)));
    assert!(matches!(
        read_header(&mut LadderReader::new(rpm(&bad_kind).0)).await,
        Err(FormatError::Invalid(_))
    ));

    let (file, start, _) = rpm(&hello());
    let truncated = file[..start as usize + 100].to_vec().into_boxed_slice();
    assert!(matches!(
        read_header(&mut LadderReader::new(truncated)).await,
        Err(FormatError::Range(RangeError::UnexpectedEof { .. }))
    ));
}

#[tokio::test]
async fn directory_names_cannot_amplify_the_file_list() {
    // One 1 MiB directory shared by 100 000 one-byte base names: 100 GiB once
    // joined, from a 1.5 MiB header.
    let mut main: Vec<_> = hello()
        .into_iter()
        .filter(|(t, _)| !matches!(t, 1030 | 1037 | 1116..=1118))
        .collect();
    let count = 100_000;
    main.push((1116, Value::Int32(vec![0; count])));
    main.push((1117, Value::Strings(vec!["a".to_owned(); count])));
    main.push((
        1118,
        Value::Strings(vec![format!("/{}/", "d".repeat(1024 * 1024))]),
    ));
    let (file, _, _) = rpm(&main);
    assert!(matches!(
        read_header(&mut LadderReader::new(file)).await,
        Err(FormatError::TooLarge { .. })
    ));
}

#[tokio::test]
async fn out_of_range_offsets_are_rejected() {
    let (file, start, _) = rpm(&hello());
    let mut bytes = file.into_vec();
    // First index entry's offset, far beyond the data store.
    let offset = start as usize + 16 + 8;
    bytes[offset..offset + 4].copy_from_slice(&0x00FF_FFFFu32.to_be_bytes());
    assert!(matches!(
        read_header(&mut LadderReader::new(bytes.into_boxed_slice())).await,
        Err(FormatError::Invalid(_))
    ));
}

/// A real package from a GitHub release, read over HTTP through the CDN
/// redirect. `cargo test -p shelf-formats --test rpm -- --ignored`
#[tokio::test]
#[ignore = "needs network access to github.com"]
async fn live_github_package() {
    use shelf_forge::{Forge, GitHub};
    let url = "https://github.com/cli/cli/releases/download/v2.63.0/gh_2.63.0_linux_amd64.rpm";
    let forge = GitHub::new("https://api.github.com", None).unwrap();
    let mut reader = LadderReader::new(forge.range_reader(
        &shelf_forge::SourceOrigin::new(Default::default(), "o", "r"),
        url,
    ));
    let h = read_header(&mut reader).await.unwrap();
    assert_eq!(
        (h.name.as_str(), h.version.as_str(), h.arch.as_str()),
        ("gh", "2.63.0", "x86_64")
    );
    assert!(
        h.files.iter().any(|f| f.path == "/usr/bin/gh"),
        "{:?}",
        &h.files[..h.files.len().min(5)]
    );
    println!(
        "{} files, header {}..{}, {} request(s)",
        h.files.len(),
        h.header_start,
        h.header_end,
        reader.requests()
    );
}
