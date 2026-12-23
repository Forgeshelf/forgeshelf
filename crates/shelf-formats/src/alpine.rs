//! Alpine Linux packages (apk-tools v2) and their repository index.
//!
//! A package is concatenated gzip streams: an optional signature, the
//! control archive (`.PKGINFO`), then the data. The index identifies a
//! package by `Q1` + base64(SHA-1 of the compressed control stream), which
//! apk checks on download: a signed index makes unsigned packages trusted.
//! The control stream is at the start of the file: it is read with ranges.
//!
//! `APKINDEX.tar.gz` is a gzip stream holding a tar segment with the
//! signature (`.SIGN.RSA256.<key>.rsa.pub`, RSA PKCS#1 v1.5 over SHA-256
//! of the index stream), followed by the index stream itself.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use base64::Engine;
use flate2::Compression;
use flate2::bufread::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use sha1::{Digest as _, Sha1};
use shelf_core::range::{LadderReader, RangeReader};

use crate::{File, FormatError};

/// Prefixes read until the control stream is complete.
const STEPS: [u64; 4] = [64 << 10, 512 << 10, 4 << 20, 16 << 20];
/// Decompressed control archive, at most.
const MAX_CONTROL: u64 = 8 << 20;

/// What the index needs from `.PKGINFO`, and the control checksum.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlpinePackage {
    pub name: String,
    pub version: String,
    pub arch: String,
    pub description: String,
    pub url: String,
    pub license: String,
    pub origin: String,
    pub maintainer: String,
    pub commit: String,
    pub build_date: Option<i64>,
    pub installed_size: Option<u64>,
    pub provider_priority: Option<String>,
    pub depends: Vec<String>,
    pub provides: Vec<String>,
    pub install_if: Vec<String>,
    pub replaces: Vec<String>,
    /// `Q1` + base64(SHA-1 of the compressed control stream).
    pub checksum: String,
}

impl AlpinePackage {
    /// The file name apk asks for: `<name>-<version>.apk`.
    pub fn file_name(&self) -> String {
        format!("{}-{}.apk", self.name, self.version)
    }
}

/// One gzip stream at the start of `data`: its decompressed bytes and its
/// compressed length. None when `data` stops before its end.
fn gzip_member(data: &[u8], limit: u64) -> Result<Option<(Vec<u8>, usize)>, FormatError> {
    let mut cursor = Cursor::new(data);
    let mut out = Vec::new();
    let mut decoder = GzDecoder::new(&mut cursor).take(limit + 1);
    match decoder.read_to_end(&mut out) {
        Ok(_) if out.len() as u64 > limit => Err(FormatError::TooLarge { limit }),
        Ok(_) => {
            drop(decoder);
            Ok(Some((out, cursor.position() as usize)))
        }
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(FormatError::invalid(format!("gzip: {e}"))),
    }
}

/// Entry names and contents of a tar archive or segment.
fn tar_entries(data: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset + 512 <= data.len() {
        let header = &data[offset..offset + 512];
        if header.iter().all(|b| *b == 0) {
            break;
        }
        let name = String::from_utf8_lossy(&header[..100])
            .trim_end_matches('\0')
            .to_owned();
        let size = std::str::from_utf8(&header[124..136])
            .ok()
            .map(|s| s.trim_matches(|c: char| c == '\0' || c == ' '))
            .and_then(|s| u64::from_str_radix(s, 8).ok())
            .unwrap_or(0) as usize;
        let start = offset + 512;
        let end = (start + size).min(data.len());
        out.push((name, data[start..end].to_vec()));
        offset = start + size.div_ceil(512) * 512;
    }
    out
}

/// Reads the control stream of a package, `size` bytes long, at the start
/// of `reader`.
pub async fn read_package<R: RangeReader + ?Sized>(
    reader: &mut LadderReader<R>,
    size: u64,
) -> Result<AlpinePackage, FormatError> {
    for (i, step) in STEPS.iter().enumerate() {
        let len = (*step).min(size);
        let prefix = reader.read(0, len).await?.to_vec();
        let last = i == STEPS.len() - 1 || len == size;
        match parse_prefix(&prefix)? {
            Some(package) => return Ok(package),
            None if last => return Err(FormatError::invalid("control stream not found")),
            None => {}
        }
    }
    unreachable!("the last step returns")
}

/// The package from a prefix of the file; None when it needs more bytes.
pub fn parse_prefix(prefix: &[u8]) -> Result<Option<AlpinePackage>, FormatError> {
    if !prefix.starts_with(&[0x1f, 0x8b]) {
        return Err(FormatError::invalid(
            "not a gzip stream: not an Alpine package",
        ));
    }
    let Some((first, first_len)) = gzip_member(prefix, MAX_CONTROL)? else {
        return Ok(None);
    };
    let signed = tar_entries(&first)
        .iter()
        .any(|(name, _)| name.starts_with(".SIGN."));
    let (control, control_raw) = if signed {
        let rest = &prefix[first_len..];
        if rest.is_empty() {
            return Ok(None);
        }
        let Some((control, len)) = gzip_member(rest, MAX_CONTROL)? else {
            return Ok(None);
        };
        (control, &rest[..len])
    } else {
        (first, &prefix[..first_len])
    };
    let pkginfo = tar_entries(&control)
        .into_iter()
        .find(|(name, _)| name == ".PKGINFO")
        .ok_or(FormatError::MissingField(".PKGINFO"))?
        .1;
    let mut package = parse_pkginfo(&String::from_utf8_lossy(&pkginfo))?;
    package.checksum = format!(
        "Q1{}",
        base64::engine::general_purpose::STANDARD.encode(Sha1::digest(control_raw))
    );
    Ok(Some(package))
}

fn parse_pkginfo(text: &str) -> Result<AlpinePackage, FormatError> {
    let mut p = AlpinePackage::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(" = ") else {
            continue;
        };
        let value = value.trim().to_owned();
        match key.trim() {
            "pkgname" => p.name = value,
            "pkgver" => p.version = value,
            "arch" => p.arch = value,
            "pkgdesc" => p.description = value,
            "url" => p.url = value,
            "license" => p.license = value,
            "origin" => p.origin = value,
            "maintainer" => p.maintainer = value,
            "commit" => p.commit = value,
            "builddate" => p.build_date = value.parse().ok(),
            "size" => p.installed_size = value.parse().ok(),
            "provider_priority" => p.provider_priority = Some(value),
            "depend" => p.depends.push(value),
            "provides" => p.provides.push(value),
            "install_if" => p
                .install_if
                .extend(value.split_whitespace().map(str::to_owned)),
            "replaces" => p.replaces.push(value),
            _ => {}
        }
    }
    // They make up the file names apk asks for and the index paths.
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
    if p.origin.is_empty() {
        p.origin = p.name.clone();
    }
    Ok(p)
}

type FieldCheck = fn(&str) -> bool;

/// Letters, digits and `_ + - . @`, not starting with `-` or `.`.
fn valid_name(v: &str) -> bool {
    !v.starts_with(['-', '.'])
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-' | '.' | '@'))
}

/// `1.2.3_rc1-r0`.
fn valid_version(v: &str) -> bool {
    v.starts_with(|c: char| c.is_ascii_alphanumeric())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '~' | '-'))
}

fn valid_arch(v: &str) -> bool {
    v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Signs an index stream: RSA PKCS#1 v1.5 over SHA-256.
pub type IndexSigner<'a> = dyn Fn(&[u8]) -> Vec<u8> + 'a;

/// A package of the repository.
#[derive(Debug, Clone)]
pub struct IndexEntry {
    pub package: AlpinePackage,
    pub size: u64,
    pub sha256: String,
}

fn index_text(entries: &[&IndexEntry]) -> String {
    let mut out = String::new();
    for e in entries {
        let p = &e.package;
        let mut field = |k: &str, v: &str| {
            if !v.is_empty() {
                out.push_str(&format!("{k}:{}\n", v.replace('\n', " ")));
            }
        };
        field("C", &p.checksum);
        field("P", &p.name);
        field("V", &p.version);
        field("A", &p.arch);
        field("S", &e.size.to_string());
        field(
            "I",
            &p.installed_size.map(|s| s.to_string()).unwrap_or_default(),
        );
        field("T", &p.description);
        field("U", &p.url);
        field("L", &p.license);
        field("o", &p.origin);
        field("m", &p.maintainer);
        field(
            "t",
            &p.build_date.map(|t| t.to_string()).unwrap_or_default(),
        );
        field("c", &p.commit);
        field("k", p.provider_priority.as_deref().unwrap_or(""));
        field("D", &p.depends.join(" "));
        field("p", &p.provides.join(" "));
        field("i", &p.install_if.join(" "));
        field("r", &p.replaces.join(" "));
        out.push('\n');
    }
    out
}

fn tar_file(builder: &mut tar::Builder<Vec<u8>>, name: &str, data: &[u8], mtime: u64) {
    let mut header = tar::Header::new_ustar();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(mtime);
    header.set_entry_type(tar::EntryType::Regular);
    builder
        .append_data(&mut header, name, data)
        .expect("writing to memory");
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(data).expect("writing to memory");
    encoder.finish().expect("writing to memory")
}

/// The SHA-256 of every package a `packages.json` lists; None if it cannot
/// be read.
pub fn listed_hashes(packages_json: &[u8]) -> Option<Vec<String>> {
    serde_json::from_slice::<BTreeMap<String, String>>(packages_json)
        .ok()
        .map(|map| map.into_values().collect())
}

/// `<arch>/APKINDEX.tar.gz` for each architecture, signed with `sign`
/// under `key_name` (the client's `/etc/apk/keys/<key_name>.rsa.pub`;
/// unsigned without one, for `apk --allow-untrusted`), and
/// `<arch>/packages.json` mapping each file name apk asks for to the
/// package's SHA-256. `noarch` packages are listed under every other
/// architecture.
pub fn build_index(
    entries: &[IndexEntry],
    description: &str,
    key_name: &str,
    mtime: u64,
    sign: Option<&IndexSigner<'_>>,
) -> Vec<File> {
    let mut by_arch: BTreeMap<String, Vec<&IndexEntry>> = BTreeMap::new();
    for e in entries.iter().filter(|e| e.package.arch != "noarch") {
        by_arch.entry(e.package.arch.clone()).or_default().push(e);
    }
    // apk fails on a missing index: the usual architectures always have one.
    for arch in ["x86_64", "aarch64"] {
        by_arch.entry(arch.into()).or_default();
    }
    for list in by_arch.values_mut() {
        list.extend(entries.iter().filter(|e| e.package.arch == "noarch"));
        list.sort_by(|a, b| {
            (&a.package.name, &a.package.version).cmp(&(&b.package.name, &b.package.version))
        });
        list.dedup_by(|a, b| a.package.file_name() == b.package.file_name());
    }
    let mut files = Vec::new();
    for (arch, list) in by_arch {
        let mut index = tar::Builder::new(Vec::new());
        tar_file(&mut index, "DESCRIPTION", description.as_bytes(), mtime);
        tar_file(&mut index, "APKINDEX", index_text(&list).as_bytes(), mtime);
        let index_gz = gzip(&index.into_inner().expect("writing to memory"));

        let mut bytes = Vec::new();
        if let Some(sign) = sign {
            let mut signature = tar::Builder::new(Vec::new());
            tar_file(
                &mut signature,
                &format!(".SIGN.RSA256.{key_name}.rsa.pub"),
                &sign(&index_gz),
                mtime,
            );
            // A segment: without the two zero blocks ending an archive, so
            // that the index's tar entries follow on.
            let mut segment = signature.into_inner().expect("writing to memory");
            segment.truncate(segment.len() - 1024);
            bytes = gzip(&segment);
        }
        bytes.extend_from_slice(&index_gz);
        files.push(File {
            path: format!("{arch}/APKINDEX.tar.gz"),
            bytes,
        });
        let map: BTreeMap<String, &str> = list
            .iter()
            .map(|e| (e.package.file_name(), e.sha256.as_str()))
            .collect();
        files.push(File {
            path: format!("{arch}/packages.json"),
            bytes: serde_json::to_vec(&map).expect("serializes"),
        });
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tar segment (no end blocks) holding `files`.
    fn segment(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (name, data) in files {
            tar_file(&mut b, name, data, 0);
        }
        let mut out = b.into_inner().unwrap();
        out.truncate(out.len() - 1024);
        out
    }

    pub(crate) fn package(signed: bool) -> (Vec<u8>, Vec<u8>) {
        let pkginfo = b"# Generated by abuild\npkgname = hello\npkgver = 2.12-r0\npkgdesc = Says hello\nurl = https://example.org\nbuilddate = 1700000000\nsize = 4096\narch = x86_64\nlicense = GPL-3.0\ndepend = so:libc.musl-x86_64.so.1\ndepend = busybox\nprovides = cmd:hello=2.12-r0\n";
        let control = gzip(&segment(&[(".PKGINFO", pkginfo)]));
        let data = gzip(&segment(&[("usr/bin/hello", b"#!/bin/sh\necho hello\n")]));
        let mut file = Vec::new();
        if signed {
            file.extend(gzip(&segment(&[(
                ".SIGN.RSA.someone.rsa.pub",
                b"signature",
            )])));
        }
        file.extend(&control);
        file.extend(&data);
        (file, control)
    }

    #[test]
    fn packages_are_read_signed_or_not() {
        for signed in [true, false] {
            let (file, control) = package(signed);
            let p = parse_prefix(&file).unwrap().unwrap();
            assert_eq!(
                (p.name.as_str(), p.version.as_str(), p.arch.as_str()),
                ("hello", "2.12-r0", "x86_64")
            );
            assert_eq!(p.depends, ["so:libc.musl-x86_64.so.1", "busybox"]);
            assert_eq!(p.installed_size, Some(4096));
            assert_eq!(p.origin, "hello");
            let expected = format!(
                "Q1{}",
                base64::engine::general_purpose::STANDARD.encode(Sha1::digest(&control))
            );
            assert_eq!(p.checksum, expected);
            assert_eq!(p.file_name(), "hello-2.12-r0.apk");
        }
        assert!(parse_prefix(b"PK\x03\x04 an android apk").is_err());
        let (file, _) = package(false);
        assert_eq!(parse_prefix(&file[..20]).unwrap(), None);
    }

    #[test]
    fn indexes_are_signed_per_architecture() {
        let (file, _) = package(false);
        let hello = parse_prefix(&file).unwrap().unwrap();
        let mut any = hello.clone();
        any.name = "docs".into();
        any.arch = "noarch".into();
        let entries = vec![
            IndexEntry {
                package: hello,
                size: file.len() as u64,
                sha256: "a".repeat(64),
            },
            IndexEntry {
                package: any,
                size: 10,
                sha256: "b".repeat(64),
            },
        ];
        let sign = |data: &[u8]| format!("signed {} bytes", data.len()).into_bytes();
        let files = build_index(
            &entries,
            "Forgeshelf stable",
            "forgeshelf-0123abcd",
            1_700_000_000,
            Some(&sign),
        );
        let paths: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "aarch64/APKINDEX.tar.gz",
                "aarch64/packages.json",
                "x86_64/APKINDEX.tar.gz",
                "x86_64/packages.json"
            ]
        );
        let files = &files[2..];
        let index = &files[0].bytes;
        let (sig, sig_len) = gzip_member(index, 1 << 20).unwrap().unwrap();
        let sig_entries = tar_entries(&sig);
        assert_eq!(sig_entries[0].0, ".SIGN.RSA256.forgeshelf-0123abcd.rsa.pub");
        let index_gz = &index[sig_len..];
        assert_eq!(
            sig_entries[0].1,
            format!("signed {} bytes", index_gz.len()).into_bytes()
        );
        let (tar, _) = gzip_member(index_gz, 1 << 20).unwrap().unwrap();
        let text = String::from_utf8(
            tar_entries(&tar)
                .into_iter()
                .find(|(n, _)| n == "APKINDEX")
                .unwrap()
                .1,
        )
        .unwrap();
        assert!(text.contains("P:hello\nV:2.12-r0\nA:x86_64\n"), "{text}");
        assert!(text.contains("P:docs\n"), "noarch listed under x86_64");
        assert!(text.contains("D:so:libc.musl-x86_64.so.1 busybox\n"));
        let map: BTreeMap<String, String> = serde_json::from_slice(&files[1].bytes).unwrap();
        assert_eq!(map["hello-2.12-r0.apk"], "a".repeat(64));
        let mut listed = listed_hashes(&files[1].bytes).unwrap();
        listed.sort();
        assert_eq!(listed, ["a".repeat(64), "b".repeat(64)]);
        assert_eq!(listed_hashes(b"not json"), None);
        assert_eq!(listed_hashes(b"{\"a.apk\": 1}"), None);
    }

    #[test]
    fn names_versions_and_architectures_are_checked() {
        let base = "pkgname = hello\npkgver = 2.12-r0\narch = x86_64\n";
        for (key, bad) in [
            ("pkgname", "a/b"),
            ("pkgname", "../hello"),
            ("pkgname", ".hello"),
            ("pkgver", "2.12/../r0"),
            ("arch", "../x86_64"),
        ] {
            let text = base.replace(
                &base
                    .lines()
                    .find(|l| l.starts_with(key))
                    .unwrap()
                    .to_owned(),
                &format!("{key} = {bad}"),
            );
            let err = parse_pkginfo(&text).unwrap_err();
            assert!(err.to_string().contains(key), "{key} = {bad}: {err}");
        }
        let ok = base.replace("hello", "libstdc++");
        assert_eq!(parse_pkginfo(&ok).unwrap().name, "libstdc++");
    }
}
