//! Arch Linux packages (`.pkg.tar.zst`, `.pkg.tar.xz`) and the pacman
//! repository database.
//!
//! A package is a compressed tar whose first entries are the metadata
//! files: `.PKGINFO` is read from a decompressed prefix, never the whole
//! package. The database `forgeshelf.db` is a gzip tar of one `desc` file
//! per package, signed with a detached OpenPGP signature
//! (`forgeshelf.db.sig`). Packages are not re-signed: clients set
//! `SigLevel = PackageNever DatabaseRequired`.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use flate2::Compression;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use shelf_core::range::{LadderReader, RangeReader};

use crate::{File, FormatError};

/// The database name: `[forgeshelf]` in pacman.conf.
pub const REPO: &str = "forgeshelf";
const STEPS: [u64; 4] = [64 << 10, 512 << 10, 4 << 20, 16 << 20];
/// Decompressed bytes looked at for the metadata, at most.
const MAX_HEAD: usize = 32 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchPackage {
    pub name: String,
    pub base: String,
    /// `pkgver-pkgrel`, with `epoch:` when set.
    pub version: String,
    pub description: String,
    pub url: String,
    pub arch: String,
    pub build_date: Option<i64>,
    pub packager: String,
    pub installed_size: Option<u64>,
    pub licenses: Vec<String>,
    pub groups: Vec<String>,
    pub depends: Vec<String>,
    pub optdepends: Vec<String>,
    pub makedepends: Vec<String>,
    pub checkdepends: Vec<String>,
    pub provides: Vec<String>,
    pub conflicts: Vec<String>,
    pub replaces: Vec<String>,
}

/// Largest compression window (zstd) or dictionary (xz) accepted. Decoders
/// reserve it up front, and a hostile package could ask for gigabytes;
/// makepkg's presets stay within it (64 MiB for xz -9, zstd --ultra -20).
const MAX_WINDOW: u64 = 64 << 20;

/// The bytes of the tar inside a package prefix, as far as they decode.
/// Refused when the stream asks for more than `MAX_WINDOW`.
fn decompress_prefix(name_is_xz: bool, data: &[u8]) -> Result<Vec<u8>, FormatError> {
    let too_big = || FormatError::invalid("compression window over 64 MiB");
    let mut out = Vec::new();
    let mut buf = [0u8; 16 << 10];
    let mut read_all = |reader: &mut dyn Read| -> Option<std::io::Error> {
        while out.len() < MAX_HEAD {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                // A prefix ends mid-stream: keep what decoded.
                Err(e) => return Some(e),
            }
        }
        None
    };
    if name_is_xz {
        // KiB, with room for the decoder's own buffers.
        let limit = u32::try_from(MAX_WINDOW >> 10).unwrap_or(u32::MAX) + 1024;
        let mut reader = lzma_rust2::XzReader::new_mem_limit(data, true, limit);
        if read_all(&mut reader).is_some_and(|e| e.to_string().contains("mem_limit")) {
            return Err(too_big());
        }
    } else {
        match ruzstd::decoding::StreamingDecoder::new_with_max_window_size(data, MAX_WINDOW) {
            Ok(mut decoder) => {
                read_all(&mut decoder);
            }
            Err(ruzstd::decoding::errors::FrameDecoderError::WindowSizeTooBig { .. }) => {
                return Err(too_big());
            }
            Err(_) => {}
        }
    }
    Ok(out)
}

/// `.PKGINFO` among the complete tar entries of `tar`; None when the
/// bytes stop before it.
fn pkginfo_in(tar: &[u8]) -> Result<Option<String>, FormatError> {
    let mut offset = 0;
    let mut pax_path: Option<String> = None;
    while offset + 512 <= tar.len() {
        let header = &tar[offset..offset + 512];
        if header.iter().all(|b| *b == 0) {
            return Err(FormatError::MissingField(".PKGINFO"));
        }
        let name = String::from_utf8_lossy(&header[..100])
            .trim_end_matches('\0')
            .to_owned();
        let size = std::str::from_utf8(&header[124..136])
            .ok()
            .map(|s| s.trim_matches(|c: char| c == '\0' || c == ' '))
            .and_then(|s| u64::from_str_radix(s, 8).ok())
            .ok_or_else(|| FormatError::invalid("bad tar header"))? as usize;
        let start = offset + 512;
        if start + size > tar.len() {
            return Ok(None);
        }
        let data = &tar[start..start + size];
        let name = pax_path.take().unwrap_or(name);
        match header[156] {
            // A PAX header may carry the next entry's path.
            b'x' => {
                pax_path = String::from_utf8_lossy(data)
                    .lines()
                    .find_map(|l| l.split_once(" path=").map(|(_, p)| p.to_owned()));
            }
            _ if name.trim_start_matches("./") == ".PKGINFO" => {
                return Ok(Some(String::from_utf8_lossy(data).into_owned()));
            }
            _ => {}
        }
        offset = start + size.div_ceil(512) * 512;
        // The metadata files come first: a payload file means none.
        if !name.trim_start_matches("./").starts_with('.') && header[156] != b'x' {
            return Err(FormatError::MissingField(".PKGINFO"));
        }
    }
    Ok(None)
}

/// Reads `.PKGINFO` from a package of `size` bytes, zstd or xz.
pub async fn read_package<R: RangeReader + ?Sized>(
    reader: &mut LadderReader<R>,
    size: u64,
) -> Result<ArchPackage, FormatError> {
    for step in STEPS {
        let len = step.min(size);
        let prefix = reader.read(0, len).await?.to_vec();
        let xz = if prefix.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
            false
        } else if prefix.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0]) {
            true
        } else {
            return Err(FormatError::invalid(
                "neither zstd nor xz: not an Arch package",
            ));
        };
        if let Some(text) = pkginfo_in(&decompress_prefix(xz, &prefix)?)? {
            return parse_pkginfo(&text);
        }
        if len == size {
            break;
        }
    }
    Err(FormatError::MissingField(".PKGINFO"))
}

pub fn parse_pkginfo(text: &str) -> Result<ArchPackage, FormatError> {
    let mut p = ArchPackage::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(" = ") else {
            continue;
        };
        let value = value.trim().to_owned();
        match key.trim() {
            "pkgname" => p.name = value,
            "pkgbase" => p.base = value,
            "pkgver" => p.version = value,
            "pkgdesc" => p.description = value,
            "url" => p.url = value,
            "arch" => p.arch = value,
            "builddate" => p.build_date = value.parse().ok(),
            "packager" => p.packager = value,
            "size" => p.installed_size = value.parse().ok(),
            "license" => p.licenses.push(value),
            "group" => p.groups.push(value),
            "depend" => p.depends.push(value),
            "optdepend" => p.optdepends.push(value),
            "makedepend" => p.makedepends.push(value),
            "checkdepend" => p.checkdepends.push(value),
            "provides" => p.provides.push(value),
            "conflict" => p.conflicts.push(value),
            "replaces" => p.replaces.push(value),
            _ => {}
        }
    }
    // They make up paths in the database and in the repository: one odd
    // value must not break the repository for every source.
    let checks: [(&'static str, &String, FieldCheck); 3] = [
        ("pkgname", &p.name, valid_name),
        ("pkgver", &p.version, valid_version),
        ("arch", &p.arch, valid_arch),
    ];
    for (field, value, valid) in checks {
        if value.is_empty() {
            return Err(FormatError::MissingField(field));
        }
        if !valid(value) {
            return Err(FormatError::invalid(format!("invalid {field} {value:?}")));
        }
    }
    if p.base.is_empty() {
        p.base = p.name.clone();
    }
    Ok(p)
}

type FieldCheck = fn(&str) -> bool;

/// pacman: letters, digits and `@ . _ + -`, not starting with `-` or `.`.
fn valid_name(v: &str) -> bool {
    !v.starts_with(['-', '.'])
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '+' | '-'))
}

/// `[epoch:]pkgver-pkgrel`.
fn valid_version(v: &str) -> bool {
    v.starts_with(|c: char| c.is_ascii_alphanumeric())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '~' | ':' | '-'))
}

fn valid_arch(v: &str) -> bool {
    v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[derive(Debug, Clone)]
pub struct DbEntry {
    pub package: ArchPackage,
    /// The file name pacman downloads (`%FILENAME%`).
    pub file_name: String,
    pub size: u64,
    pub sha256: String,
}

fn desc(e: &DbEntry) -> String {
    let p = &e.package;
    let mut out = String::new();
    let mut field = |key: &str, values: &[String]| {
        let values: Vec<&String> = values.iter().filter(|v| !v.is_empty()).collect();
        if !values.is_empty() {
            out.push_str(&format!("%{key}%\n"));
            for v in values {
                out.push_str(&v.replace('\n', " "));
                out.push('\n');
            }
            out.push('\n');
        }
    };
    let one = |v: &str| vec![v.to_owned()];
    field("FILENAME", &one(&e.file_name));
    field("NAME", &one(&p.name));
    field("BASE", &one(&p.base));
    field("VERSION", &one(&p.version));
    field("DESC", &one(&p.description));
    field("GROUPS", &p.groups);
    field("CSIZE", &one(&e.size.to_string()));
    field(
        "ISIZE",
        &p.installed_size
            .map(|s| vec![s.to_string()])
            .unwrap_or_default(),
    );
    field("SHA256SUM", &one(&e.sha256));
    field("URL", &one(&p.url));
    field("LICENSE", &p.licenses);
    field("ARCH", &one(&p.arch));
    field(
        "BUILDDATE",
        &p.build_date
            .map(|t| vec![t.to_string()])
            .unwrap_or_default(),
    );
    field("PACKAGER", &one(&p.packager));
    field("REPLACES", &p.replaces);
    field("CONFLICTS", &p.conflicts);
    field("PROVIDES", &p.provides);
    field("DEPENDS", &p.depends);
    field("OPTDEPENDS", &p.optdepends);
    field("MAKEDEPENDS", &p.makedepends);
    field("CHECKDEPENDS", &p.checkdepends);
    out
}

fn tar_entry(
    builder: &mut tar::Builder<Vec<u8>>,
    name: &str,
    data: &[u8],
    dir: bool,
    mtime: u64,
) -> Result<(), FormatError> {
    let mut header = tar::Header::new_ustar();
    header.set_size(data.len() as u64);
    header.set_mode(if dir { 0o755 } else { 0o644 });
    header.set_mtime(mtime);
    header.set_entry_type(if dir {
        tar::EntryType::Directory
    } else {
        tar::EntryType::Regular
    });
    builder
        .append_data(&mut header, name, data)
        .map_err(|e| FormatError::invalid(format!("database entry {name:?}: {e}")))
}

/// The `%SHA256SUM%` of every package a database lists; None if it cannot
/// be read.
pub fn listed_hashes(db: &[u8]) -> Option<Vec<String>> {
    let mut tar = Vec::new();
    flate2::read::GzDecoder::new(db)
        .read_to_end(&mut tar)
        .ok()?;
    Some(
        String::from_utf8_lossy(&tar)
            .split("%SHA256SUM%\n")
            .skip(1)
            .filter_map(|rest| rest.lines().next())
            .map(|sha| sha.trim().to_owned())
            .collect(),
    )
}

/// For each architecture: `<arch>/forgeshelf.db` (and the same bytes as
/// `forgeshelf.db.tar.gz`); the caller adds `<arch>/forgeshelf.db.sig`.
/// `any` packages are listed under every architecture; `x86_64` and
/// `aarch64` always have a database.
pub fn build_db(entries: &[DbEntry], mtime: u64) -> Result<Vec<File>, FormatError> {
    let mut by_arch: BTreeMap<String, Vec<&DbEntry>> = BTreeMap::new();
    for arch in ["x86_64", "aarch64"] {
        by_arch.entry(arch.into()).or_default();
    }
    for e in entries.iter().filter(|e| e.package.arch != "any") {
        by_arch.entry(e.package.arch.clone()).or_default().push(e);
    }
    let mut files = Vec::new();
    for (arch, mut list) in by_arch {
        list.extend(entries.iter().filter(|e| e.package.arch == "any"));
        list.sort_by(|a, b| {
            (&a.package.name, &a.package.version).cmp(&(&b.package.name, &b.package.version))
        });
        list.dedup_by(|a, b| {
            a.package.name == b.package.name && a.package.version == b.package.version
        });
        let mut tar = tar::Builder::new(Vec::new());
        for e in &list {
            let dir = format!("{}-{}", e.package.name, e.package.version);
            tar_entry(&mut tar, &format!("{dir}/"), &[], true, mtime)?;
            tar_entry(
                &mut tar,
                &format!("{dir}/desc"),
                desc(e).as_bytes(),
                false,
                mtime,
            )?;
        }
        let mut gz = GzEncoder::new(Vec::new(), Compression::best());
        gz.write_all(&tar.into_inner().expect("writing to memory"))
            .expect("writing to memory");
        let db = gz.finish().expect("writing to memory");
        files.push(File {
            path: format!("{arch}/{REPO}.db.tar.gz"),
            bytes: db.clone(),
        });
        files.push(File {
            path: format!("{arch}/{REPO}.db"),
            bytes: db,
        });
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PKGINFO: &str = "# Generated by makepkg\npkgname = hello\npkgbase = hello\npkgver = 2.12-1\npkgdesc = Says hello\nurl = https://example.org\nbuilddate = 1700000000\npackager = Someone <s@example.org>\nsize = 4096\narch = x86_64\nlicense = GPL-3.0-or-later\ndepend = glibc\noptdepend = bash: completion\n";

    fn package_tar() -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        tar_entry(&mut b, ".BUILDINFO", b"format = 2\n", false, 0).unwrap();
        tar_entry(&mut b, ".PKGINFO", PKGINFO.as_bytes(), false, 0).unwrap();
        tar_entry(&mut b, ".MTREE", b"mtree", false, 0).unwrap();
        tar_entry(&mut b, "usr/bin/hello", &vec![7u8; 100_000], false, 0).unwrap();
        b.into_inner().unwrap()
    }

    #[test]
    fn pkginfo_is_found_among_the_first_entries() {
        let tar = package_tar();
        let text = pkginfo_in(&tar).unwrap().unwrap();
        let p = parse_pkginfo(&text).unwrap();
        assert_eq!(
            (p.name.as_str(), p.version.as_str(), p.arch.as_str()),
            ("hello", "2.12-1", "x86_64")
        );
        assert_eq!(p.optdepends, ["bash: completion"]);
        assert_eq!(
            pkginfo_in(&tar[..700]).unwrap(),
            None,
            "cut before .PKGINFO ends"
        );
        let mut payload_first = tar::Builder::new(Vec::new());
        tar_entry(&mut payload_first, "usr/bin/hello", b"x", false, 0).unwrap();
        tar_entry(&mut payload_first, ".PKGINFO", PKGINFO.as_bytes(), false, 0).unwrap();
        assert!(pkginfo_in(&payload_first.into_inner().unwrap()).is_err());
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for b in data {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[test]
    fn huge_compression_windows_are_refused() {
        // zstd: a frame asking for a 1 GiB window.
        let zstd = [0x28, 0xb5, 0x2f, 0xfd, 0x00, 20 << 3, 0, 0, 0, 0];
        assert!(decompress_prefix(false, &zstd).is_err());
        // xz: a block whose LZMA2 dictionary is 4 GiB.
        let mut xz = vec![0xfd, b'7', b'z', b'X', b'Z', 0, 0, 1];
        xz.extend(crc32(&[0, 1]).to_le_bytes());
        let header = [2, 0x00, 0x21, 0x01, 40, 0, 0, 0];
        xz.extend(header);
        xz.extend(crc32(&header).to_le_bytes());
        xz.extend([0u8; 64]);
        assert!(decompress_prefix(true, &xz).is_err());
        // Ordinary streams decode.
        let tar = package_tar();
        let small = ruzstd::encoding::compress_to_vec(
            &tar[..],
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        assert_eq!(decompress_prefix(false, &small).unwrap(), tar);
    }

    #[test]
    fn databases_list_packages_per_architecture() {
        let p = parse_pkginfo(PKGINFO).unwrap();
        let mut any = p.clone();
        any.name = "docs".into();
        any.arch = "any".into();
        let entries = vec![
            DbEntry {
                package: p,
                file_name: format!("{}_hello-2.12-1-x86_64.pkg.tar.zst", "a".repeat(64)),
                size: 1234,
                sha256: "a".repeat(64),
            },
            DbEntry {
                package: any,
                file_name: "b_docs.pkg.tar.zst".into(),
                size: 1,
                sha256: "b".repeat(64),
            },
        ];
        let files = build_db(&entries, 0).unwrap();
        let paths: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "aarch64/forgeshelf.db.tar.gz",
                "aarch64/forgeshelf.db",
                "x86_64/forgeshelf.db.tar.gz",
                "x86_64/forgeshelf.db"
            ]
        );
        let db = &files[3].bytes;
        assert_eq!(&files[2].bytes, db);
        let mut listed = listed_hashes(db).unwrap();
        listed.sort();
        assert_eq!(listed, ["a".repeat(64), "b".repeat(64)]);
        assert_eq!(listed_hashes(&files[1].bytes).unwrap(), ["b".repeat(64)]);
        assert_eq!(listed_hashes(b"not a database"), None);
        let mut tar = Vec::new();
        flate2::read::GzDecoder::new(&db[..])
            .read_to_end(&mut tar)
            .unwrap();
        let mut archive = tar::Archive::new(&tar[..]);
        let mut descs = BTreeMap::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let path = entry.path().unwrap().to_string_lossy().into_owned();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            descs.insert(path, text);
        }
        let hello = &descs["hello-2.12-1/desc"];
        assert!(hello.starts_with(&format!(
            "%FILENAME%\n{}_hello-2.12-1-x86_64.pkg.tar.zst\n\n%NAME%\nhello\n",
            "a".repeat(64)
        )));
        assert!(
            hello.contains("%CSIZE%\n1234\n")
                && hello.contains(&format!("%SHA256SUM%\n{}\n", "a".repeat(64)))
        );
        assert!(descs.contains_key("docs-2.12-1/desc"), "any under x86_64");
    }

    #[test]
    fn names_versions_and_architectures_are_checked() {
        for (key, bad) in [
            ("pkgname", "../escape"),
            ("pkgname", "/etc/hello"),
            ("pkgname", "a/b"),
            ("pkgname", ".hidden"),
            ("pkgver", "1/../../x"),
            ("pkgver", "-1"),
            ("arch", "../x86_64"),
            ("arch", "x86 64"),
        ] {
            let text = PKGINFO
                .lines()
                .map(|l| {
                    if l.starts_with(&format!("{key} = ")) {
                        format!("{key} = {bad}")
                    } else {
                        l.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            let err = parse_pkginfo(&text).unwrap_err();
            assert!(err.to_string().contains(key), "{key} = {bad}: {err}");
        }
        let p =
            parse_pkginfo(&PKGINFO.replace("pkgname = hello", "pkgname = lib32-gtk+_2@x")).unwrap();
        assert_eq!(p.name, "lib32-gtk+_2@x");
    }

    #[test]
    fn database_entries_that_cannot_be_written_are_errors() {
        let mut p = parse_pkginfo(PKGINFO).unwrap();
        p.name = "../x".into();
        let entry = DbEntry {
            package: p,
            file_name: "x.pkg.tar.zst".into(),
            size: 1,
            sha256: "a".repeat(64),
        };
        assert!(build_db(&[entry], 0).is_err());
    }
}
