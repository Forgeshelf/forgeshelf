//! Releases and assets synchronized from a forge.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::model::PackageFormat;

impl PackageFormat {
    /// Format of an asset from its file name. Source RPMs are not
    /// installable packages: None.
    pub fn from_file_name(name: &str) -> Option<Self> {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".src.rpm") {
            None
        } else if lower.ends_with(".appimage") {
            Some(Self::AppImage)
        } else if lower.ends_with(".pkg.tar.zst") || lower.ends_with(".pkg.tar.xz") {
            Some(Self::Arch)
        } else if lower.ends_with(".deb") {
            Some(Self::Deb)
        } else if lower.ends_with(".rpm") {
            Some(Self::Rpm)
        } else if let Some(stem) = lower.strip_suffix(".apk") {
            // Alpine names its packages `<name>-<version>-r<N>.apk`.
            let alpine = stem
                .rsplit_once("-r")
                .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            Some(if alpine { Self::Alpine } else { Self::Apk })
        } else {
            None
        }
    }
}

/// Whether an asset name can become a file name in a repository: some forges
/// take free text, which must not reach an index line or a path.
pub fn safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}

/// A release as fetched from the forge, ready to be stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseData {
    pub forge_release_id: String,
    pub tag: String,
    pub name: Option<String>,
    pub prerelease: bool,
    pub published_at: DateTime<Utc>,
    pub assets: Vec<AssetData>,
}

/// A package asset: recognized format and a known SHA-256 only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetData {
    pub forge_asset_id: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// `sha256` comes from a checksum file of the release, not from the
    /// forge (nor from Forgeshelf, for a built package).
    pub sha256_claimed: bool,
    pub download_url: String,
    pub content_type: Option<String>,
    pub format: PackageFormat,
}

/// A stored release with its package assets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub id: Uuid,
    pub source_id: Uuid,
    pub forge_release_id: String,
    pub tag: String,
    pub name: Option<String>,
    pub prerelease: bool,
    pub published_at: DateTime<Utc>,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub id: Uuid,
    pub forge_asset_id: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// As for `AssetData`.
    pub sha256_claimed: bool,
    pub download_url: String,
    pub content_type: Option<String>,
    pub format: PackageFormat,
}

/// Where a package file comes from: its name and source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetOrigin {
    pub sha256: String,
    pub name: String,
    pub source_id: Uuid,
}

/// What a synchronization changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Tags of the releases seen for the first time, newest first.
    pub added: Vec<String>,
    /// Releases already known whose fields or assets changed.
    pub updated: usize,
    /// Releases gone from the forge list (deleted, or past the kept count).
    pub removed: usize,
    /// The source had no stored release before: everything in `added` is
    /// history being imported, not news.
    pub initial: bool,
}

#[cfg(test)]
mod tests {
    #[test]
    fn asset_names_with_paths_or_control_characters_are_unsafe() {
        for ok in ["tool_1.0_amd64.deb", "Tool 1.0.AppImage", "app-release.apk"] {
            assert!(safe_asset_name(ok), "{ok}");
        }
        for bad in [
            "",
            "x\n\nPackage: evil\n.deb",
            "x\r.deb",
            "../x.deb",
            "a/b.deb",
            "a\\b.deb",
            ".hidden.deb",
            "x\u{85}.deb",
        ] {
            assert!(!safe_asset_name(bad), "{bad:?}");
        }
    }

    use super::*;

    #[test]
    fn formats_come_from_the_extension() {
        assert_eq!(
            PackageFormat::from_file_name("bat_0.25_amd64.deb"),
            Some(PackageFormat::Deb)
        );
        assert_eq!(
            PackageFormat::from_file_name("tool-1.0.x86_64.RPM"),
            Some(PackageFormat::Rpm)
        );
        assert_eq!(
            PackageFormat::from_file_name("app-release.apk"),
            Some(PackageFormat::Apk)
        );
        assert_eq!(
            PackageFormat::from_file_name("hello-2.12-r0.apk"),
            Some(PackageFormat::Alpine)
        );
        assert_eq!(
            PackageFormat::from_file_name("app-v1.2-release.apk"),
            Some(PackageFormat::Apk)
        );
        assert_eq!(
            PackageFormat::from_file_name("hello-2.12-1-x86_64.pkg.tar.zst"),
            Some(PackageFormat::Arch)
        );
        assert_eq!(
            PackageFormat::from_file_name("hello-2.12-1-x86_64.pkg.tar.zst.sig"),
            None
        );
        assert_eq!(
            PackageFormat::from_file_name("Obsidian-1.5.3.AppImage"),
            Some(PackageFormat::AppImage)
        );
        assert_eq!(PackageFormat::from_file_name("tool-1.0.src.rpm"), None);
        assert_eq!(PackageFormat::from_file_name("checksums.txt"), None);
        assert_eq!(PackageFormat::from_file_name("tool.deb.sig"), None);
    }
}
