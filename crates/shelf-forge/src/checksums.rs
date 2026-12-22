//! SHA-256 of release assets from the checksum files published next to
//! them (`SHA256SUMS`, `checksums.txt`, `foo.deb.sha256`…), for forges
//! that publish no digest of their own (Forgejo, Gitea, GitLab links).
//!
//! The file comes from the same release as the asset: it is as trustworthy
//! as the person publishing the release, no more. Files are small and read
//! whole, at most `MAX_SIZE`.

use std::collections::HashMap;

use crate::types::{ForgeAsset, ForgeError};

/// Checksum files larger than this are ignored.
pub const MAX_SIZE: u64 = 1 << 20;

/// Reads a checksum file at `url`: at most `MAX_SIZE` bytes, within 30
/// seconds, whatever the server announces or streams.
pub(crate) async fn read_capped(
    client: &reqwest::Client,
    guard: &crate::guard::Guard,
    url: &str,
) -> Result<String, ForgeError> {
    use futures_util::StreamExt;
    guard.check(url)?;
    let resp = client
        .get(url)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| ForgeError::Network(e.without_url().to_string()))?;
    if !resp.status().is_success() {
        return Err(ForgeError::Status {
            status: resp.status().as_u16(),
        });
    }
    if resp.content_length().is_some_and(|l| l > MAX_SIZE) {
        return Err(ForgeError::Decode("checksum file too large".into()));
    }
    let mut body = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| ForgeError::Network(e.without_url().to_string()))?;
        if body.len() + chunk.len() > MAX_SIZE as usize {
            return Err(ForgeError::Decode("checksum file too large".into()));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// Whether `name` looks like a checksum file.
pub fn is_checksum_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "sha256sums"
            | "sha256sums.txt"
            | "sha256sum.txt"
            | "checksums"
            | "checksums.txt"
            | "checksums.sha256"
    ) || lower.ends_with(".sha256")
        || lower.ends_with(".sha256sum")
        || lower.ends_with(".sha256sums")
        || (lower.contains("checksums") && (lower.ends_with(".txt") || lower.ends_with(".sha256")))
        || (lower.contains("sha256sums") && lower.ends_with(".txt"))
}

/// File name → SHA-256 (lowercase hex) found in a checksum file. `file`
/// names the checksum file: `foo.deb.sha256` holding only a hash gives the
/// hash of `foo.deb`.
pub fn parse(file: &str, text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let lone_target = ["sha256sum", "sha256"]
        .iter()
        .find_map(|ext| file.strip_suffix(&format!(".{ext}")))
        .map(str::to_owned);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // BSD style: `SHA256 (name) = hex`
        if let Some(rest) = line.strip_prefix("SHA256 (")
            && let Some((name, hex)) = rest.split_once(") = ")
        {
            if let Some(hex) = valid_hex(hex) {
                out.insert(basename(name).to_owned(), hex);
            }
            continue;
        }
        // GNU style: `hex  name` or `hex *name`
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(hex) = parts.next().and_then(valid_hex) else {
            continue;
        };
        match parts.next().map(|n| n.trim().trim_start_matches('*')) {
            Some(name) if !name.is_empty() => {
                out.insert(basename(name).to_owned(), hex);
            }
            _ => {
                if let Some(target) = &lone_target {
                    out.insert(target.clone(), hex);
                }
            }
        }
    }
    out
}

fn valid_hex(s: &str) -> Option<String> {
    let s = s.trim();
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

fn basename(name: &str) -> &str {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim_start_matches("./")
}

/// Fills the missing SHA-256 of `assets` from `files` (checksum file name →
/// its parsed content). An asset named in two files with two different
/// hashes keeps none: something is off.
pub fn fill(assets: &mut [ForgeAsset], files: &[HashMap<String, String>]) {
    for asset in assets.iter_mut().filter(|a| a.sha256.is_none()) {
        let mut found = files.iter().filter_map(|f| f.get(&asset.name));
        if let Some(first) = found.next() {
            if found.all(|other| other == first) {
                asset.sha256 = Some(first.clone());
                asset.sha256_claimed = true;
            } else {
                log::warn!("conflicting checksums for {}: none used", asset.name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const B: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    #[test]
    fn checksum_files_are_recognized() {
        for yes in [
            "SHA256SUMS",
            "sha256sums.txt",
            "checksums.txt",
            "tool_1.0_checksums.txt",
            "tool.deb.sha256",
            "app-SHA256SUMS.txt",
        ] {
            assert!(is_checksum_file(yes), "{yes}");
        }
        for no in ["tool.deb", "README.txt", "sha256.rs", "tool.deb.sig"] {
            assert!(!is_checksum_file(no), "{no}");
        }
    }

    #[test]
    fn gnu_bsd_and_lone_formats_are_parsed() {
        let text = format!(
            "{A}  tool_1.0_amd64.deb\n{}  *dist/tool.rpm\n# comment\nSHA256 (tool.apk) = {B}\nnot a line\n",
            A.to_uppercase()
        );
        let got = parse("SHA256SUMS", &text);
        assert_eq!(got.get("tool_1.0_amd64.deb").map(String::as_str), Some(A));
        assert_eq!(got.get("tool.rpm").map(String::as_str), Some(A));
        assert_eq!(got.get("tool.apk").map(String::as_str), Some(B));
        assert_eq!(got.len(), 3);
        let lone = parse("tool.deb.sha256", &format!("{B}\n"));
        assert_eq!(lone.get("tool.deb").map(String::as_str), Some(B));
    }

    #[test]
    fn missing_hashes_are_filled_unless_files_disagree() {
        let asset = |name: &str, sha: Option<&str>| ForgeAsset {
            id: name.into(),
            name: name.into(),
            size: 1,
            sha256: sha.map(Into::into),
            sha256_claimed: false,
            download_url: format!("https://x/{name}"),
            content_type: None,
        };
        let mut assets = vec![
            asset("a.deb", None),
            asset("b.deb", Some(B)),
            asset("c.deb", None),
        ];
        let one = HashMap::from([
            ("a.deb".to_owned(), A.to_owned()),
            ("b.deb".to_owned(), A.to_owned()),
            ("c.deb".to_owned(), A.to_owned()),
        ]);
        let two = HashMap::from([("c.deb".to_owned(), B.to_owned())]);
        fill(&mut assets, &[one, two]);
        assert_eq!(assets[0].sha256.as_deref(), Some(A));
        assert!(assets[0].sha256_claimed);
        assert!(!assets[1].sha256_claimed, "the forge's own digest");
        assert_eq!(
            assets[1].sha256.as_deref(),
            Some(B),
            "a published digest wins"
        );
        assert_eq!(assets[2].sha256, None, "conflicting files");
    }
}
