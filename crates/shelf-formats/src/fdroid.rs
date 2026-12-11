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

/// `index-v2.json`, `entry.json` and `index-v1.json`, paths from the
/// repository root.
pub fn build_index(repo: &FdroidRepo, packages: &[FdroidPackage]) -> Vec<File> {
    let v2 = serde_json::to_vec(&index_v2(repo, packages)).expect("JSON in memory");
    let apps = by_app(packages).len();
    let entry = json!({
        "timestamp": millis(repo.timestamp),
        "version": INDEX_VERSION,
        "index": {
            "name": "/index-v2.json",
            "sha256": sha256_hex(&v2),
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
            path: "index-v2.json".into(),
            bytes: v2,
        },
        File {
            path: "index-v1.json".into(),
            bytes: v1,
        },
    ]
}
