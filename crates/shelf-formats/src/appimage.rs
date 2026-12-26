//! AppImages: self-contained Linux applications. There is no repository
//! protocol: a channel publishes `index.json` (every AppImage with its
//! version, architecture and hash) and `latest.json`, mapping a stable
//! address, `latest/<name>-<arch>.AppImage`, to the newest file of each
//! application and architecture.
//!
//! The file starts with an ELF header carrying the AppImage magic (`AI`
//! and the type, 1 or 2, at offset 8); the architecture comes from
//! `e_machine`. Name and version come from the file name
//! (`<Name>-<version>-<arch>.AppImage`), the version from the release tag
//! when the name has none.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use shelf_core::range::{LadderReader, RangeReader};

use crate::{File, FormatError};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppImageHeader {
    /// 1 or 2.
    pub kind: u8,
    /// `x86_64`, `aarch64`, `i686`, `armhf`.
    pub arch: String,
}

/// Reads the ELF header of an AppImage.
pub async fn read_header<R: RangeReader + ?Sized>(
    reader: &mut LadderReader<R>,
    size: u64,
) -> Result<AppImageHeader, FormatError> {
    let head = reader.read(0, 64.min(size)).await?.to_vec();
    parse_header(&head)
}

pub fn parse_header(head: &[u8]) -> Result<AppImageHeader, FormatError> {
    if head.len() < 20 || !head.starts_with(b"\x7fELF") {
        return Err(FormatError::invalid("not an ELF file: not an AppImage"));
    }
    if &head[8..10] != b"AI" || !matches!(head[10], 1 | 2) {
        return Err(FormatError::invalid("ELF file without the AppImage magic"));
    }
    // e_machine, in the file's byte order (EI_DATA: 1 little, 2 big).
    let machine = if head[5] == 2 {
        u16::from_be_bytes([head[18], head[19]])
    } else {
        u16::from_le_bytes([head[18], head[19]])
    };
    let arch = match machine {
        0x3e => "x86_64",
        0xb7 => "aarch64",
        0x03 => "i686",
        0x28 => "armhf",
        other => return Err(FormatError::Unsupported(format!("ELF machine {other:#x}"))),
    };
    Ok(AppImageHeader {
        kind: head[10],
        arch: arch.to_owned(),
    })
}

const ARCH_WORDS: [&str; 10] = [
    "x86_64", "x86-64", "amd64", "aarch64", "arm64", "i386", "i686", "armhf", "armv7l", "linux",
];

/// Name and version (empty when absent) from a file name such as
/// `Obsidian-1.5.3.AppImage` or `nvim-v0.10.0-x86_64.appimage`.
pub fn name_and_version(file: &str) -> (String, String) {
    let stem = file
        .strip_suffix(".AppImage")
        .or_else(|| file.strip_suffix(".appimage"))
        .unwrap_or(file);
    let mut name = Vec::new();
    let mut version = String::new();
    for token in stem.split(['-', '_']) {
        let digits = token.strip_prefix(['v', 'V']).unwrap_or(token);
        if digits.starts_with(|c: char| c.is_ascii_digit()) {
            version = digits.to_owned();
            break;
        }
        if ARCH_WORDS.contains(&token.to_ascii_lowercase().as_str()) {
            break;
        }
        name.push(token);
    }
    let name = if name.is_empty() {
        stem.to_owned()
    } else {
        name.join("-")
    };
    (name, version)
}

/// An AppImage of a channel.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub version: String,
    pub arch: String,
    /// The release's repository, `owner/repo`.
    pub repo: String,
    pub size: u64,
    pub sha256: String,
    /// Path below the channel: `<sha256>_<file name>`.
    pub path: String,
    pub published_at: chrono::DateTime<chrono::Utc>,
}

/// `index.json` (every AppImage, newest first) and `latest.json`
/// (`latest/<name>-<arch>.AppImage` → the newest file's `path`).
pub fn build_index(entries: &[Entry]) -> Vec<File> {
    let mut sorted: Vec<&Entry> = entries.iter().collect();
    sorted.sort_by(|a, b| {
        b.published_at
            .cmp(&a.published_at)
            .then(a.name.cmp(&b.name))
    });
    let mut latest: BTreeMap<String, String> = BTreeMap::new();
    for e in &sorted {
        latest
            .entry(format!("latest/{}-{}.AppImage", e.name, e.arch))
            .or_insert_with(|| e.path.clone());
    }
    vec![
        File {
            path: "index.json".into(),
            bytes: serde_json::to_vec_pretty(&serde_json::json!({ "appImages": sorted }))
                .expect("serializes"),
        },
        File {
            path: "latest.json".into(),
            bytes: serde_json::to_vec(&latest).expect("serializes"),
        },
    ]
}

/// The SHA-256 of every AppImage an `index.json` lists; None if it cannot
/// be read.
pub fn listed_hashes(index_json: &[u8]) -> Option<Vec<String>> {
    let index: serde_json::Value = serde_json::from_slice(index_json).ok()?;
    index["appImages"]
        .as_array()?
        .iter()
        .map(|e| e["sha256"].as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn elf(kind: u8, machine: u16) -> Vec<u8> {
        let mut head = vec![0u8; 64];
        head[..4].copy_from_slice(b"\x7fELF");
        head[4] = 2;
        head[5] = 1;
        head[8..10].copy_from_slice(b"AI");
        head[10] = kind;
        head[18..20].copy_from_slice(&machine.to_le_bytes());
        head
    }

    #[test]
    fn headers_give_the_type_and_architecture() {
        assert_eq!(
            parse_header(&elf(2, 0x3e)).unwrap(),
            AppImageHeader {
                kind: 2,
                arch: "x86_64".into()
            }
        );
        assert_eq!(parse_header(&elf(1, 0xb7)).unwrap().arch, "aarch64");
        assert!(parse_header(&elf(3, 0x3e)).is_err());
        let mut plain = elf(2, 0x3e);
        plain[8] = 0;
        assert!(
            parse_header(&plain).is_err(),
            "an ELF binary without the magic"
        );
        assert!(parse_header(b"PK\x03\x04").is_err());
    }

    #[test]
    fn names_and_versions_come_from_the_file_name() {
        for (file, name, version) in [
            ("Obsidian-1.5.3.AppImage", "Obsidian", "1.5.3"),
            ("nvim-v0.10.0-x86_64.appimage", "nvim", "0.10.0"),
            ("nvim-linux-x86_64.appimage", "nvim", ""),
            ("Super_Tool-2.0-aarch64.AppImage", "Super-Tool", "2.0"),
            ("app.AppImage", "app", ""),
        ] {
            assert_eq!(
                name_and_version(file),
                (name.into(), version.into()),
                "{file}"
            );
        }
    }

    #[test]
    fn the_latest_file_of_each_application_and_architecture_is_mapped() {
        let at = |d: u32| {
            chrono::DateTime::parse_from_rfc3339(&format!("2026-11-{d:02}T00:00:00Z"))
                .unwrap()
                .to_utc()
        };
        let entry = |name: &str, version: &str, arch: &str, day: u32| Entry {
            name: name.into(),
            version: version.into(),
            arch: arch.into(),
            repo: "acme/tool".into(),
            size: 1,
            sha256: format!("{day:064}"),
            path: format!("{day:064}_{name}-{version}-{arch}.AppImage"),
            published_at: at(day),
        };
        let files = build_index(&[
            entry("Tool", "1.0", "x86_64", 1),
            entry("Tool", "2.0", "x86_64", 2),
            entry("Tool", "1.0", "aarch64", 1),
        ]);
        let latest: BTreeMap<String, String> = serde_json::from_slice(&files[1].bytes).unwrap();
        assert_eq!(
            latest["latest/Tool-x86_64.AppImage"],
            format!("{:064}_Tool-2.0-x86_64.AppImage", 2)
        );
        assert!(latest.contains_key("latest/Tool-aarch64.AppImage"));
        let index: serde_json::Value = serde_json::from_slice(&files[0].bytes).unwrap();
        assert_eq!(index["appImages"][0]["version"], "2.0");
        let mut listed = listed_hashes(&files[0].bytes).unwrap();
        listed.sort();
        assert_eq!(
            listed,
            [
                format!("{:064}", 1),
                format!("{:064}", 1),
                format!("{:064}", 2)
            ]
        );
        assert_eq!(listed_hashes(b"not json"), None);
        assert_eq!(listed_hashes(br#"{"appImages": [{"sha256": 1}]}"#), None);
    }
}
