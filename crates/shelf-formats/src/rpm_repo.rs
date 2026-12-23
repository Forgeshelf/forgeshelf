//! RPM repository metadata (`repodata/`): `primary`, `filelists` and
//! `other` as `.xml.gz` named by their hash, `repomd.xml` and its detached
//! signature `repomd.xml.asc`.
//!
//! Generation is pure: packages and a signer in, files out.

use std::fmt::Write as _;

use chrono::{DateTime, Utc};
use shelf_signing::{Signer, SigningError};

use crate::output::{File, gzip, sha256_hex};
use crate::rpm::{Dependency, FileKind, RpmHeader};

/// Changelog entries kept per package in `other.xml`, newest first.
pub const CHANGELOG_LIMIT: usize = 10;

/// A package to list, with where its file is served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpmPackage {
    pub header: RpmHeader,
    /// Path from the repository root (see [`crate::apt::pool_path`]).
    pub location: String,
    pub size: u64,
    pub sha256: String,
}

/// The SHA-256 of every package a gzipped `primary.xml` lists; None if it
/// cannot be read.
pub fn listed_hashes(primary_gz: &[u8]) -> Option<Vec<String>> {
    use std::io::Read as _;
    let mut xml = String::new();
    flate2::read::GzDecoder::new(primary_gz)
        .read_to_string(&mut xml)
        .ok()?;
    Some(
        xml.split("<checksum type=\"sha256\" pkgid=\"YES\">")
            .skip(1)
            .filter_map(|rest| rest.split_once("</checksum>"))
            .map(|(sha, _)| sha.trim().to_owned())
            .collect(),
    )
}

/// Every file of the repository: the three metadata blobs under
/// `repodata/<sha256>-<type>.xml.gz`, then `repomd.xml.asc`, then
/// `repomd.xml`, which points at them and is written last.
pub fn build_repo(
    packages: &[RpmPackage],
    revision: DateTime<Utc>,
    signer: &Signer,
) -> Result<Vec<File>, SigningError> {
    let mut sorted: Vec<&RpmPackage> = packages.iter().collect();
    sorted.sort_by(|a, b| {
        (
            &a.header.name,
            &a.header.arch,
            &a.header.version,
            &a.header.release,
            &a.sha256,
        )
            .cmp(&(
                &b.header.name,
                &b.header.arch,
                &b.header.version,
                &b.header.release,
                &b.sha256,
            ))
    });

    let timestamp = revision.timestamp();
    let mut files = Vec::new();
    let mut data = String::new();
    for (kind, xml) in [
        ("primary", primary(&sorted)),
        ("filelists", filelists(&sorted)),
        ("other", other(&sorted)),
    ] {
        let gz = gzip(xml.as_bytes());
        let gz_hash = sha256_hex(&gz);
        let href = format!("repodata/{gz_hash}-{kind}.xml.gz");
        let _ = write!(
            data,
            "  <data type=\"{kind}\">\n    <checksum type=\"sha256\">{gz_hash}</checksum>\n    \
             <open-checksum type=\"sha256\">{}</open-checksum>\n    <location href=\"{href}\"/>\n    \
             <timestamp>{timestamp}</timestamp>\n    <size>{}</size>\n    <open-size>{}</open-size>\n  </data>\n",
            sha256_hex(xml.as_bytes()),
            gz.len(),
            xml.len(),
        );
        files.push(File {
            path: href,
            bytes: gz,
        });
    }
    let repomd = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<repomd xmlns=\"http://linux.duke.edu/metadata/repo\" \
         xmlns:rpm=\"http://linux.duke.edu/metadata/rpm\">\n  <revision>{timestamp}</revision>\n{data}</repomd>\n"
    );
    files.push(File {
        path: "repodata/repomd.xml.asc".into(),
        bytes: signer.sign_detached(repomd.as_bytes())?.into_bytes(),
    });
    files.push(File {
        path: "repodata/repomd.xml".into(),
        bytes: repomd.into_bytes(),
    });
    Ok(files)
}

fn primary(packages: &[&RpmPackage]) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<metadata xmlns=\"http://linux.duke.edu/metadata/common\" \
         xmlns:rpm=\"http://linux.duke.edu/metadata/rpm\" packages=\"{}\">\n",
        packages.len()
    );
    for p in packages {
        let h = &p.header;
        let build_time = h.build_time.unwrap_or(0);
        let _ = write!(
            out,
            "<package type=\"rpm\">\n  <name>{}</name>\n  <arch>{}</arch>\n  {}\n  \
             <checksum type=\"sha256\" pkgid=\"YES\">{}</checksum>\n  <summary>{}</summary>\n  \
             <description>{}</description>\n  <packager>{}</packager>\n  <url>{}</url>\n  \
             <time file=\"{build_time}\" build=\"{build_time}\"/>\n  \
             <size package=\"{}\" installed=\"{}\" archive=\"{}\"/>\n  <location href=\"{}\"/>\n  <format>\n",
            esc(&h.name),
            esc(&h.arch),
            version_tag(h),
            esc(&p.sha256),
            esc(&h.summary),
            esc(&h.description),
            esc(h.packager.as_deref().unwrap_or("")),
            esc(h.url.as_deref().unwrap_or("")),
            p.size,
            h.installed_size.unwrap_or(0),
            h.archive_size.unwrap_or(0),
            esc(&p.location),
        );
        for (tag, value) in [
            ("license", &h.license),
            ("vendor", &h.vendor),
            ("group", &h.group),
            ("buildhost", &h.build_host),
            ("sourcerpm", &h.source_rpm),
        ] {
            let _ = writeln!(
                out,
                "    <rpm:{tag}>{}</rpm:{tag}>",
                esc(value.as_deref().unwrap_or(""))
            );
        }
        let _ = writeln!(
            out,
            "    <rpm:header-range start=\"{}\" end=\"{}\"/>",
            h.header_start, h.header_end
        );
        for (tag, deps) in [
            ("provides", &h.provides),
            ("requires", &h.requires),
            ("conflicts", &h.conflicts),
            ("obsoletes", &h.obsoletes),
            ("recommends", &h.recommends),
            ("suggests", &h.suggests),
            ("supplements", &h.supplements),
            ("enhances", &h.enhances),
        ] {
            dependencies(&mut out, tag, deps);
        }
        // Like createrepo: only the files dependencies commonly point at.
        for f in h.files.iter().filter(|f| primary_file(&f.path)) {
            file_tag(&mut out, "    ", &f.path, f.kind);
        }
        out.push_str("  </format>\n</package>\n");
    }
    out.push_str("</metadata>\n");
    out
}

fn filelists(packages: &[&RpmPackage]) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<filelists xmlns=\"http://linux.duke.edu/metadata/filelists\" \
         packages=\"{}\">\n",
        packages.len()
    );
    for p in packages {
        let h = &p.header;
        let _ = writeln!(
            out,
            "<package pkgid=\"{}\" name=\"{}\" arch=\"{}\">\n  {}",
            esc(&p.sha256),
            esc(&h.name),
            esc(&h.arch),
            version_tag(h)
        );
        for f in &h.files {
            file_tag(&mut out, "  ", &f.path, f.kind);
        }
        out.push_str("</package>\n");
    }
    out.push_str("</filelists>\n");
    out
}

fn other(packages: &[&RpmPackage]) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<otherdata xmlns=\"http://linux.duke.edu/metadata/other\" \
         packages=\"{}\">\n",
        packages.len()
    );
    for p in packages {
        let h = &p.header;
        let _ = writeln!(
            out,
            "<package pkgid=\"{}\" name=\"{}\" arch=\"{}\">\n  {}",
            esc(&p.sha256),
            esc(&h.name),
            esc(&h.arch),
            version_tag(h)
        );
        // Stored newest first; listed oldest first, like createrepo.
        for c in h.changelog.iter().take(CHANGELOG_LIMIT).rev() {
            let _ = writeln!(
                out,
                "  <changelog author=\"{}\" date=\"{}\">{}</changelog>",
                esc(&c.author),
                c.time,
                esc(&c.text)
            );
        }
        out.push_str("</package>\n");
    }
    out.push_str("</otherdata>\n");
    out
}

fn version_tag(h: &RpmHeader) -> String {
    format!(
        "<version epoch=\"{}\" ver=\"{}\" rel=\"{}\"/>",
        h.epoch.unwrap_or(0),
        esc(&h.version),
        esc(&h.release)
    )
}

fn dependencies(out: &mut String, tag: &str, deps: &[Dependency]) {
    let mut seen = std::collections::HashSet::new();
    let listed: Vec<&Dependency> = deps
        .iter()
        .filter(|d| !d.is_rpmlib())
        .filter(|d| seen.insert((&d.name, d.flags, &d.version)))
        .collect();
    if listed.is_empty() {
        return;
    }
    let _ = writeln!(out, "    <rpm:{tag}>");
    for d in listed {
        let _ = write!(out, "      <rpm:entry name=\"{}\"", esc(&d.name));
        if let Some(flags) = d.comparison() {
            let (epoch, ver, rel) = split_evr(&d.version);
            let _ = write!(
                out,
                " flags=\"{flags}\" epoch=\"{}\" ver=\"{}\"",
                esc(epoch.unwrap_or("0")),
                esc(ver)
            );
            if let Some(rel) = rel {
                let _ = write!(out, " rel=\"{}\"", esc(rel));
            }
        }
        if tag == "requires" && d.is_prereq() {
            out.push_str(" pre=\"1\"");
        }
        out.push_str("/>\n");
    }
    let _ = writeln!(out, "    </rpm:{tag}>");
}

/// `[epoch:]version[-release]`
fn split_evr(evr: &str) -> (Option<&str>, &str, Option<&str>) {
    let (epoch, rest) = match evr.split_once(':') {
        Some((e, rest)) if !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit()) => {
            (Some(e), rest)
        }
        _ => (None, evr),
    };
    match rest.rsplit_once('-') {
        Some((ver, rel)) => (epoch, ver, Some(rel)),
        None => (epoch, rest, None),
    }
}

fn primary_file(path: &str) -> bool {
    path.starts_with("/etc/") || path.contains("bin/") || path == "/usr/lib/sendmail"
}

fn file_tag(out: &mut String, indent: &str, path: &str, kind: FileKind) {
    let kind = match kind {
        FileKind::File => "",
        FileKind::Dir => " type=\"dir\"",
        FileKind::Ghost => " type=\"ghost\"",
    };
    let _ = writeln!(out, "{indent}<file{kind}>{}</file>", esc(path));
}

/// XML text and attribute escaping. Characters XML 1.0 cannot carry
/// (control characters other than tab and newlines) are dropped.
fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_split_into_epoch_version_release() {
        assert_eq!(
            split_evr("1:2.34-5.fc43"),
            (Some("1"), "2.34", Some("5.fc43"))
        );
        assert_eq!(split_evr("2.34"), (None, "2.34", None));
        assert_eq!(split_evr("2.34-1"), (None, "2.34", Some("1")));
        assert_eq!(split_evr("a:b"), (None, "a:b", None));
    }

    #[test]
    fn text_is_escaped_and_invalid_characters_dropped() {
        assert_eq!(
            esc("a<b & \"c\">\u{1b}é"),
            "a&lt;b &amp; &quot;c&quot;&gt;é"
        );
    }

    #[test]
    fn primary_keeps_binaries_and_configuration_only() {
        assert!(primary_file("/usr/bin/gh"));
        assert!(primary_file("/usr/sbin/sshd"));
        assert!(primary_file("/etc/gh/config.yml"));
        assert!(!primary_file("/usr/share/doc/gh/README.md"));
    }
}
