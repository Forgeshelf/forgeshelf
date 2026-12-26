//! F-Droid repository index: `index-v2.json` and its `entry.json` (current
//! clients), and `index-v1.json` for older ones. The output is
//! reproducible: keys are sorted and nothing depends on the clock but the
//! given timestamp.
//!
//! Signed JARs (`entry.jar`, `index-v1.jar`) are made by `fdroid_jar`.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::File;
use crate::apk::ApkManifest;
use crate::output::sha256_hex;

/// Index format version announced to clients (F-Droid 1.16 and later).
pub const INDEX_VERSION: u64 = 20002;
const LOCALE: &str = "en-US";

/// What the repository says about itself.
#[derive(Debug, Clone)]
pub struct FdroidRepo {
    pub name: String,
    pub description: String,
    /// The repository address clients add, ending in `/repo`.
    pub address: String,
    pub timestamp: DateTime<Utc>,
}

/// One APK of the repository.
#[derive(Debug, Clone)]
pub struct FdroidPackage {
    pub manifest: ApkManifest,
    /// Path from the repository root, without a leading slash.
    pub path: String,
    pub size: u64,
    pub sha256: String,
    /// `owner/repo` of the source on the forge.
    pub repo: String,
    /// The repository on its forge: `https://codeberg.org/owner/repo`.
    pub source_url: String,
    pub published_at: DateTime<Utc>,
}

impl FdroidPackage {
    fn app_name(&self) -> String {
        self.manifest.label.clone().unwrap_or_else(|| {
            self.repo
                .rsplit('/')
                .next()
                .unwrap_or(&self.repo)
                .to_owned()
        })
    }

    fn source_code(&self) -> String {
        self.source_url.clone()
    }

    /// `codeberg.org`, for the summary.
    fn forge_host(&self) -> &str {
        let rest = self
            .source_url
            .split_once("://")
            .map_or(self.source_url.as_str(), |(_, r)| r);
        rest.split('/').next().unwrap_or(rest)
    }
}

/// Where an APK is served, at the repository root: F-Droid clients store
/// downloads under that name, so it holds no directory. Prefixed with the
/// SHA-256, it stays unique and content-addressed.
pub fn apk_path(sha256: &str, file_name: &str) -> String {
    format!("{sha256}_{file_name}")
}

/// A copy of `index-v2.json` named by its SHA-256, which `entry.json`
/// points at: a client holding an older entry still gets the index it
/// names from the recent snapshots.
pub fn index_v2_path(sha256: &str) -> String {
    format!("{sha256}-index-v2.json")
}

/// Where clients fetch the icon of an APK: extracted on its first request,
/// the same bytes the index hashed while parsing the APK.
pub fn icon_path(apk_sha256: &str) -> String {
    format!("icons/{apk_sha256}.png")
}

fn millis(t: DateTime<Utc>) -> i64 {
    t.timestamp_millis()
}

fn localized(text: &str) -> Value {
    json!({ LOCALE: text })
}

/// Packages by application id, newest version first.
fn by_app(packages: &[FdroidPackage]) -> BTreeMap<&str, Vec<&FdroidPackage>> {
    let mut apps: BTreeMap<&str, Vec<&FdroidPackage>> = BTreeMap::new();
    for p in packages {
        apps.entry(p.manifest.package_name.as_str())
            .or_default()
            .push(p);
    }
    for versions in apps.values_mut() {
        versions.sort_by(|a, b| {
            b.manifest
                .version_code
                .cmp(&a.manifest.version_code)
                .then_with(|| a.sha256.cmp(&b.sha256))
        });
    }
    apps
}

fn summary(newest: &FdroidPackage) -> String {
    format!("{} releases on {}", newest.repo, newest.forge_host())
}

fn index_v2(repo: &FdroidRepo, packages: &[FdroidPackage]) -> Value {
    let mut apps = serde_json::Map::new();
    for (id, versions) in by_app(packages) {
        let newest = versions[0];
        let added = versions
            .iter()
            .map(|v| v.published_at)
            .min()
            .expect("one version");
        let mut metadata = json!({
            "added": millis(added),
            "lastUpdated": millis(newest.published_at),
            "name": localized(&newest.app_name()),
            "summary": localized(&summary(newest)),
            "sourceCode": newest.source_code(),
            "issueTracker": format!("{}/issues", newest.source_code()),
        });
        if let (Some(sha256), Some(size)) =
            (&newest.manifest.icon_sha256, newest.manifest.icon_size)
        {
            metadata["icon"] = json!({ LOCALE: {
                "name": format!("/{}", icon_path(&newest.sha256)),
                "sha256": sha256,
                "size": size,
            } });
        }
        let mut entries = serde_json::Map::new();
        for v in versions {
            let m = &v.manifest;
            let mut uses_sdk = json!({ "minSdkVersion": m.min_sdk.unwrap_or(1) });
            if let Some(target) = m.target_sdk {
                uses_sdk["targetSdkVersion"] = json!(target);
            }
            let mut manifest = json!({
                "versionName": m.version(),
                "versionCode": m.version_code,
                "usesSdk": uses_sdk,
                "usesPermission": m.permissions.iter().map(|p| json!({ "name": p })).collect::<Vec<_>>(),
            });
            if let Some(max) = m.max_sdk {
                manifest["maxSdkVersion"] = json!(max);
            }
            if let Some(signer) = &m.signer_sha256 {
                manifest["signer"] = json!({ "sha256": [signer] });
            }
            if !m.native_code.is_empty() {
                manifest["nativecode"] = json!(m.native_code);
            }
            entries.insert(
                v.sha256.clone(),
                json!({
                    "added": millis(v.published_at),
                    "file": { "name": format!("/{}", v.path), "sha256": v.sha256, "size": v.size },
                    "manifest": manifest,
                }),
            );
        }
        apps.insert(
            id.to_owned(),
            json!({ "metadata": metadata, "versions": entries }),
        );
    }
    json!({
        "repo": {
            "name": localized(&repo.name),
            "description": localized(&repo.description),
            "address": repo.address,
            "timestamp": millis(repo.timestamp),
        },
        "packages": apps,
    })
}

fn index_v1(repo: &FdroidRepo, packages: &[FdroidPackage]) -> Value {
    let mut apps = Vec::new();
    let mut by_package = serde_json::Map::new();
    for (id, versions) in by_app(packages) {
        let newest = versions[0];
        let added = versions
            .iter()
            .map(|v| v.published_at)
            .min()
            .expect("one version");
        let mut app = json!({
            "packageName": id,
            "name": newest.app_name(),
            "summary": summary(newest),
            "license": "Unknown",
            "sourceCode": newest.source_code(),
            "issueTracker": format!("{}/issues", newest.source_code()),
            "added": millis(added),
            "lastUpdated": millis(newest.published_at),
            "suggestedVersionCode": newest.manifest.version_code.to_string(),
            "suggestedVersionName": newest.manifest.version(),
        });
        if newest.manifest.icon_sha256.is_some() {
            app["icon"] = json!(format!("{}.png", newest.sha256));
        }
        apps.push(app);
        let list: Vec<Value> = versions
            .iter()
            .map(|v| {
                let m = &v.manifest;
                let mut p = json!({
                    "packageName": id,
                    "versionCode": m.version_code,
                    "versionName": m.version(),
                    "apkName": v.path,
                    "hash": v.sha256,
                    "hashType": "sha256",
                    "size": v.size,
                    "added": millis(v.published_at),
                    "minSdkVersion": m.min_sdk.unwrap_or(1),
                    "uses-permission": m.permissions.iter().map(|p| json!([p, null])).collect::<Vec<_>>(),
                });
                if let Some(target) = m.target_sdk {
                    p["targetSdkVersion"] = json!(target);
                }
                if let Some(max) = m.max_sdk {
                    p["maxSdkVersion"] = json!(max);
                }
                if let Some(signer) = &m.signer_sha256 {
                    p["signer"] = json!(signer);
                }
                if !m.native_code.is_empty() {
                    p["nativecode"] = json!(m.native_code);
                }
                p
            })
            .collect();
        by_package.insert(id.to_owned(), json!(list));
    }
    json!({
        "repo": {
            "timestamp": millis(repo.timestamp),
            "version": INDEX_VERSION,
            "name": repo.name,
            "address": repo.address,
            "description": repo.description,
        },
        "requests": { "install": [], "uninstall": [] },
        "apps": apps,
        "packages": by_package,
    })
}

/// The SHA-256 of every APK an `index-v2.json` lists; None if it cannot be
/// read.
pub fn listed_hashes(index_v2: &[u8]) -> Option<Vec<String>> {
    let index: Value = serde_json::from_slice(index_v2).ok()?;
    let mut hashes = Vec::new();
    for app in index["packages"].as_object()?.values() {
        for version in app["versions"].as_object()?.values() {
            hashes.push(version["file"]["sha256"].as_str()?.to_owned());
        }
    }
    Some(hashes)
}

/// `index-v2.json` (also under [`index_v2_path`]), `entry.json` and
/// `index-v1.json`, paths from the repository root.
pub fn build_index(repo: &FdroidRepo, packages: &[FdroidPackage]) -> Vec<File> {
    let v2 = serde_json::to_vec(&index_v2(repo, packages)).expect("JSON in memory");
    let apps = by_app(packages).len();
    let v2_sha = sha256_hex(&v2);
    let entry = json!({
        "timestamp": millis(repo.timestamp),
        "version": INDEX_VERSION,
        "index": {
            "name": format!("/{}", index_v2_path(&v2_sha)),
            "sha256": v2_sha,
            "size": v2.len(),
            "numPackages": apps,
        },
        "diffs": {},
    });
    let v1 = serde_json::to_vec(&index_v1(repo, packages)).expect("JSON in memory");
    vec![
        File {
            path: "entry.json".into(),
            bytes: serde_json::to_vec(&entry).expect("JSON in memory"),
        },
        File {
            path: index_v2_path(&v2_sha),
            bytes: v2.clone(),
        },
        File {
            path: "index-v2.json".into(),
            bytes: v2,
        },
        File {
            path: "index-v1.json".into(),
            bytes: v1,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_apk_hash_is_read_back() {
        let package = |id: &str, code: u64, sha: char| FdroidPackage {
            manifest: ApkManifest {
                package_name: id.into(),
                version_code: code,
                version_name: None,
                min_sdk: None,
                target_sdk: None,
                max_sdk: None,
                label: None,
                icon_resource: None,
                permissions: Vec::new(),
                native_code: Vec::new(),
                signer_sha256: None,
                icon_sha256: None,
                icon_size: None,
            },
            path: apk_path(&sha.to_string().repeat(64), "app.apk"),
            size: 1,
            sha256: sha.to_string().repeat(64),
            repo: "acme/app".into(),
            source_url: "https://codeberg.org/acme/app".into(),
            published_at: DateTime::UNIX_EPOCH,
        };
        let repo = FdroidRepo {
            name: "n".into(),
            description: "d".into(),
            address: "https://pkg.example/fdroid/repo".into(),
            timestamp: DateTime::UNIX_EPOCH,
        };
        let files = build_index(
            &repo,
            &[
                package("a.b", 1, 'a'),
                package("a.b", 2, 'b'),
                package("c.d", 1, 'c'),
            ],
        );
        let v2 = &files
            .iter()
            .find(|f| f.path == "index-v2.json")
            .unwrap()
            .bytes;
        let entry: Value =
            serde_json::from_slice(&files.iter().find(|f| f.path == "entry.json").unwrap().bytes)
                .unwrap();
        let named = format!("/{}", index_v2_path(&sha256_hex(v2)));
        assert_eq!(entry["index"]["name"], named.as_str());
        assert!(
            files
                .iter()
                .any(|f| format!("/{}", f.path) == named && &f.bytes == v2)
        );
        let mut listed = listed_hashes(v2).unwrap();
        listed.sort();
        assert_eq!(listed, ["a".repeat(64), "b".repeat(64), "c".repeat(64)]);
        assert_eq!(listed_hashes(b"not json"), None);
        assert_eq!(
            listed_hashes(br#"{"packages": {"a": {"versions": {"x": {}}}}}"#),
            None
        );
    }
}
