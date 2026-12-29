//! APT repository metadata: `Packages(.gz)` per architecture, `Release`,
//! `InRelease` and `Release.gpg`, with `by-hash` copies.
//!
//! Generation is pure: packages and a signer in, files out. Storing them
//! as an immutable snapshot is the publisher's job.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use shelf_signing::{Signer, SigningError};

use crate::deb::DebControl;
pub use crate::output::File;
use crate::output::{gzip, sha256_hex};

/// Fields of `control` that the repository sets itself.
const REPOSITORY_FIELDS: &[&str] = &[
    "Filename",
    "Size",
    "MD5sum",
    "SHA1",
    "SHA256",
    "SHA512",
    "Description-md5",
];

/// A package to list, with where its file is served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AptPackage {
    pub control: DebControl,
    /// Path from the repository root, see [`pool_path`].
    pub filename: String,
    pub size: u64,
    pub sha256: String,
}

/// The `SHA256:` of every package a `Packages` file lists.
pub fn listed_hashes(packages: &[u8]) -> impl Iterator<Item = &str> {
    packages
        .split(|b| *b == b'\n')
        .filter_map(|line| line.strip_prefix(b"SHA256: "))
        .filter_map(|sha| std::str::from_utf8(sha).ok())
        .map(str::trim)
}

/// Where a package file is served: by content, so two sources publishing
/// the same file name never collide.
pub fn pool_path(sha256: &str, file_name: &str) -> String {
    format!(
        "pool/{}/{sha256}/{file_name}",
        &sha256[..2.min(sha256.len())]
    )
}

/// A suite to generate (`deb <url> <suite> <component>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suite {
    pub origin: String,
    pub label: String,
    /// Also used as the codename.
    pub suite: String,
    pub component: String,
    pub description: String,
    pub date: DateTime<Utc>,
    /// `Valid-Until`: apt refuses the suite after it, so that old signed
    /// metadata cannot be replayed for ever.
    pub valid_until: Option<DateTime<Utc>>,
}

/// A `Date` or `Valid-Until` field value.
pub fn release_date(date: DateTime<Utc>) -> String {
    date.format("%a, %d %b %Y %H:%M:%S UTC").to_string()
}

/// The `Valid-Until` of a `Release` file, if it has one.
pub fn release_valid_until(release: &str) -> Option<DateTime<Utc>> {
    release
        .lines()
        .find_map(|l| l.strip_prefix("Valid-Until: "))
        .and_then(|v| {
            chrono::NaiveDateTime::parse_from_str(v.trim(), "%a, %d %b %Y %H:%M:%S UTC").ok()
        })
        .map(|d| d.and_utc())
}

/// Every file of the suite under `dists/<suite>/`: per architecture
/// `Packages`, `Packages.gz` and their `by-hash/SHA256/<hash>` copies, then
/// `Release`, `Release.gpg` and `InRelease`. `InRelease` comes last: a
/// publisher writing files in order switches clients over atomically.
pub fn build_suite(
    suite: &Suite,
    packages: &[AptPackage],
    signer: &Signer,
) -> Result<Vec<File>, SigningError> {
    // Architecture-independent packages go into every architecture.
    let mut arches: BTreeSet<String> = packages
        .iter()
        .map(|p| p.control.architecture().to_owned())
        .filter(|a| a != "all")
        .collect();
    if arches.is_empty() {
        arches.insert("all".to_owned());
    }
    let mut by_arch: BTreeMap<&str, Vec<&AptPackage>> =
        arches.iter().map(|a| (a.as_str(), Vec::new())).collect();
    for p in packages {
        let arch = p.control.architecture();
        for (target, list) in &mut by_arch {
            if arch == *target || arch == "all" {
                list.push(p);
            }
        }
    }

    let dists = format!("dists/{}", suite.suite);
    let mut files = Vec::new();
    // (path relative to dists/<suite>/, size, sha256)
    let mut indexed = Vec::new();
    for (arch, mut list) in by_arch {
        list.sort_by(|a, b| {
            (a.control.package(), a.control.version(), &a.filename).cmp(&(
                b.control.package(),
                b.control.version(),
                &b.filename,
            ))
        });
        let packages_text = packages_file(&list);
        let gz = gzip(packages_text.as_bytes());
        let dir = format!("{}/binary-{arch}", suite.component);
        for (name, bytes) in [
            ("Packages", packages_text.into_bytes()),
            ("Packages.gz", gz),
        ] {
            let hash = sha256_hex(&bytes);
            indexed.push((format!("{dir}/{name}"), bytes.len(), hash.clone()));
            files.push(File {
                path: format!("{dists}/{dir}/by-hash/SHA256/{hash}"),
                bytes: bytes.clone(),
            });
            files.push(File {
                path: format!("{dists}/{dir}/{name}"),
                bytes,
            });
        }
    }

    let release = release_file(suite, &arches, &indexed);
    let release_gpg = signer.sign_detached(release.as_bytes())?;
    let in_release = signer.clearsign(&release)?;
    files.push(File {
        path: format!("{dists}/Release"),
        bytes: release.into_bytes(),
    });
    files.push(File {
        path: format!("{dists}/Release.gpg"),
        bytes: release_gpg.into_bytes(),
    });
    files.push(File {
        path: format!("{dists}/InRelease"),
        bytes: in_release.into_bytes(),
    });
    Ok(files)
}

/// One paragraph per package: its control fields, then where to fetch it.
fn packages_file(packages: &[&AptPackage]) -> String {
    let mut out = String::new();
    for p in packages {
        if !out.is_empty() {
            out.push('\n');
        }
        // Headers stored before duplicates were refused: the first
        // occurrence is the one that was checked.
        let mut seen = BTreeSet::new();
        for (name, value) in &p.control.fields {
            if REPOSITORY_FIELDS
                .iter()
                .any(|f| f.eq_ignore_ascii_case(name))
                || !seen.insert(name.to_ascii_lowercase())
            {
                continue;
            }
            out.push_str(&format!("{name}: {value}\n"));
        }
        out.push_str(&format!(
            "Filename: {}\nSize: {}\nSHA256: {}\n",
            p.filename, p.size, p.sha256
        ));
    }
    out
}

fn release_file(
    suite: &Suite,
    arches: &BTreeSet<String>,
    indexed: &[(String, usize, String)],
) -> String {
    let valid_until = suite
        .valid_until
        .map(|v| format!("Valid-Until: {}\n", release_date(v)))
        .unwrap_or_default();
    let mut out = format!(
        "Origin: {}\nLabel: {}\nSuite: {}\nCodename: {}\nDate: {}\n{valid_until}Architectures: {}\n\
         Components: {}\nDescription: {}\nAcquire-By-Hash: yes\nSHA256:\n",
        suite.origin,
        suite.label,
        suite.suite,
        suite.suite,
        release_date(suite.date),
        arches.iter().cloned().collect::<Vec<_>>().join(" "),
        suite.component,
        suite.description,
    );
    for (path, size, hash) in indexed {
        out.push_str(&format!(" {hash} {size:>16} {path}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_occurrence_of_a_field_is_listed() {
        let control = DebControl {
            fields: [
                ("Package", "tool"),
                ("Version", "1"),
                ("Architecture", "amd64"),
                ("package", "evil"),
                ("Version", "../9"),
            ]
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .to_vec(),
        };
        let package = AptPackage {
            control,
            filename: "pool/aa/a/tool.deb".into(),
            size: 1,
            sha256: "a".into(),
        };
        let text = packages_file(&[&package]);
        assert_eq!(
            text,
            "Package: tool\nVersion: 1\nArchitecture: amd64\n\
             Filename: pool/aa/a/tool.deb\nSize: 1\nSHA256: a\n"
        );
    }

    #[test]
    fn pool_paths_are_content_addressed() {
        assert_eq!(
            pool_path("abcdef", "tool_1.0_amd64.deb"),
            "pool/ab/abcdef/tool_1.0_amd64.deb"
        );
    }
}
