//! Recipes: how Forgeshelf builds a native package from a release that
//! only ships a bare binary, or an archive holding one.
//!
//! A recipe belongs to a source. When a release is detected, the asset
//! matching each architecture's pattern is downloaded, checked against the
//! digest the forge publishes, and turned into a package that is stored,
//! not cached. Recipes are declarative on purpose: a package script runs
//! as root on every client, so no free-form script is accepted.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::release::Asset;

/// Most architectures a recipe maps.
pub const MAX_RECIPE_ASSETS: usize = 16;
/// Most dependencies or conflicts a recipe declares.
pub const MAX_RECIPE_RELATIONS: usize = 32;

/// Prefix of the `forge_asset_id` and `download_url` of a built package.
pub const BUILT_PREFIX: &str = "built:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Recipe {
    /// Package name (`Package:`): lower case letters, digits, `+`, `-`, `.`.
    pub package_name: String,
    /// One line summary, then an optional longer text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// SPDX licence identifier, written to the package's copyright file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// `Name <email>`; Forgeshelf when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintainer: Option<String>,
    /// Installed as `/usr/bin/<binaryName>`; the package name when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_name: Option<String>,
    /// Path of the binary inside an archive, `*` matching within a path
    /// segment and `**` across them. Unset: the only file named like the
    /// installed binary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    /// Which release asset to package for each architecture.
    pub assets: Vec<RecipeAsset>,
    /// Debian `Depends:` entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends: Vec<String>,
    /// Debian `Conflicts:` entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecipeAsset {
    /// Regex an asset name must match.
    pub pattern: String,
    /// Debian architecture of the package built from it (`amd64`, `arm64`…).
    pub architecture: String,
}

/// A recipe as stored: its revision is raised whenever it changes, so the
/// packages built from an older one are rebuilt with a new package revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRecipe {
    pub source_id: Uuid,
    pub recipe: Recipe,
    pub revision: u32,
    pub updated_at: DateTime<Utc>,
}

/// A validation failure, with a message fit for the API client.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidRecipe(pub String);

fn valid_package_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (2..=100).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+-.".contains(b))
}

fn valid_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
}

/// A single line of text, without the characters that would break a
/// control file.
fn valid_line(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

/// A dependency entry as Debian parses it: alternatives separated by `|`,
/// each a package name, an optional `:arch` and an optional version
/// constraint (`libc6 (>= 2.34) | musl`). Anything else would make apt
/// reject the whole `Packages` file.
fn valid_relation(value: &str) -> bool {
    fn name(n: &str) -> bool {
        let (pkg, arch) = n.split_once(':').unwrap_or((n, ""));
        valid_package_name(pkg)
            && (n.len() == pkg.len()
                || !arch.is_empty()
                    && arch
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
    }
    /// `[epoch:]upstream[-revision]`, as dpkg accepts it.
    fn version(v: &str) -> bool {
        let (epoch, rest) = match v.split_once(':') {
            Some((e, rest)) => (Some(e), rest),
            None => (None, v),
        };
        let (upstream, revision) = match rest.rsplit_once('-') {
            Some((u, r)) => (u, Some(r)),
            None => (rest, None),
        };
        epoch.is_none_or(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit()))
            && upstream.starts_with(|c: char| c.is_ascii_digit())
            && upstream
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".+~:-".contains(c))
            && (epoch.is_some() || !upstream.contains(':'))
            && revision.is_none_or(|r| {
                !r.is_empty()
                    && r.chars()
                        .all(|c| c.is_ascii_alphanumeric() || ".+~".contains(c))
            })
    }
    fn alternative(alt: &str) -> bool {
        let alt = alt.trim();
        match alt.split_once('(') {
            None => name(alt),
            Some((pkg, constraint)) => {
                let Some(constraint) = constraint.strip_suffix(')') else {
                    return false;
                };
                let constraint = constraint.trim();
                let Some(op) = ["<<", "<=", ">=", ">>", "="]
                    .into_iter()
                    .find(|op| constraint.starts_with(op))
                else {
                    return false;
                };
                name(pkg.trim()) && version(constraint[op.len()..].trim())
            }
        }
    }
    valid_line(value, 200) && value.split('|').all(alternative)
}

/// Longest asset pattern.
pub const MAX_PATTERN_LEN: usize = 256;

fn trimmed(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

impl Recipe {
    /// Trim every field, then check it.
    pub fn validated(mut self) -> Result<Self, InvalidRecipe> {
        let fail = |m: &str| Err(InvalidRecipe(m.to_owned()));
        self.package_name = self.package_name.trim().to_owned();
        if !valid_package_name(&self.package_name) {
            return fail(
                "packageName must be 2 to 100 lower case letters, digits, '+', '-' or '.', starting with a letter or digit",
            );
        }
        self.description = self
            .description
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty());
        if let Some(d) = &self.description
            && (d.len() > 4000 || d.chars().any(|c| c.is_control() && c != '\n'))
        {
            return fail("description must be at most 4000 characters, without control characters");
        }
        self.license = trimmed(self.license);
        self.homepage = trimmed(self.homepage);
        self.maintainer = trimmed(self.maintainer);
        self.binary_name = trimmed(self.binary_name);
        self.binary_path = trimmed(self.binary_path);
        if self.license.as_deref().is_some_and(|l| !valid_line(l, 100)) {
            return fail("license must be one line of at most 100 characters");
        }
        if self.homepage.as_deref().is_some_and(|h| {
            !valid_line(h, 500) || !h.starts_with("https://") && !h.starts_with("http://")
        }) {
            return fail("homepage must be an http(s) address");
        }
        if self
            .maintainer
            .as_deref()
            .is_some_and(|m| !valid_line(m, 200))
        {
            return fail("maintainer must be one line of at most 200 characters");
        }
        if self
            .binary_name
            .as_deref()
            .is_some_and(|n| !valid_file_name(n))
        {
            return fail("binaryName must be a file name of letters, digits, '.', '_', '-' or '+'");
        }
        if self.binary_path.as_deref().is_some_and(|p| {
            !valid_line(p, 500) || p.starts_with('/') || p.split('/').any(|s| s == "..")
        }) {
            return fail("binaryPath must be a relative path inside the archive");
        }

        if self.assets.is_empty() || self.assets.len() > MAX_RECIPE_ASSETS {
            return Err(InvalidRecipe(format!(
                "assets must map 1 to {MAX_RECIPE_ASSETS} architectures"
            )));
        }
        for asset in &mut self.assets {
            asset.pattern = asset.pattern.trim().to_owned();
            asset.architecture = asset.architecture.trim().to_owned();
            if asset.pattern.is_empty() || asset.pattern.len() > MAX_PATTERN_LEN {
                return Err(InvalidRecipe(format!(
                    "an asset pattern must have 1 to {MAX_PATTERN_LEN} characters"
                )));
            }
            if let Err(e) = regex::Regex::new(&asset.pattern) {
                return Err(InvalidRecipe(format!(
                    "asset pattern {:?} is not a valid regex: {e}",
                    asset.pattern
                )));
            }
            let arch = &asset.architecture;
            if arch.is_empty()
                || arch.len() > 32
                || !arch
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            {
                return fail("architectures must be Debian names like amd64 or arm64");
            }
        }
        let mut archs: Vec<&str> = self
            .assets
            .iter()
            .map(|a| a.architecture.as_str())
            .collect();
        archs.sort_unstable();
        if archs.windows(2).any(|w| w[0] == w[1]) {
            return fail("each architecture must appear once");
        }

        for (field, list) in [
            ("depends", &mut self.depends),
            ("conflicts", &mut self.conflicts),
        ] {
            *list = list
                .iter()
                .map(|r| r.trim().to_owned())
                .filter(|r| !r.is_empty())
                .collect();
            list.dedup();
            if list.len() > MAX_RECIPE_RELATIONS || !list.iter().all(|r| valid_relation(r)) {
                return Err(InvalidRecipe(format!(
                    "{field} must list at most {MAX_RECIPE_RELATIONS} package names, one per entry, with optional versions"
                )));
            }
        }
        Ok(self)
    }

    /// The name the binary is installed under.
    pub fn binary_name(&self) -> &str {
        self.binary_name.as_deref().unwrap_or(&self.package_name)
    }

    /// The asset patterns, compiled once to match many names.
    pub fn matcher(&self) -> AssetMatcher {
        AssetMatcher(
            self.assets
                .iter()
                .filter_map(|a| {
                    regex::Regex::new(&a.pattern)
                        .ok()
                        .map(|re| (re, a.architecture.clone()))
                })
                .collect(),
        )
    }

    /// The architecture whose pattern matches an asset name, if any.
    pub fn architecture_of(&self, asset_name: &str) -> Option<String> {
        self.matcher()
            .architecture_of(asset_name)
            .map(str::to_owned)
    }
}

/// Compiled asset patterns of a recipe.
pub struct AssetMatcher(Vec<(regex::Regex, String)>);

impl AssetMatcher {
    /// The architecture whose pattern matches an asset name, if any.
    pub fn architecture_of(&self, asset_name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(re, _)| re.is_match(asset_name))
            .map(|(_, arch)| arch.as_str())
    }

    /// Whether any pattern matches an asset name.
    pub fn wants(&self, asset_name: &str) -> bool {
        self.architecture_of(asset_name).is_some()
    }
}

/// The Debian version of a package built from release `tag`: the leading
/// `v` dropped, a pre-release suffix sorted before the release
/// (`1.2.3-rc1` → `1.2.3~rc1`), characters Debian does not allow replaced,
/// and the package revision appended.
pub fn deb_version(tag: &str, revision: u32) -> String {
    let tag = tag.trim();
    let tag = tag
        .strip_prefix(['v', 'V'])
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(tag);
    let upstream: String = tag
        .replacen('-', "~", 1)
        .chars()
        .map(|c| match c {
            c if c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '~') => c,
            _ => '.',
        })
        .collect();
    let upstream = if upstream.starts_with(|c: char| c.is_ascii_digit()) {
        upstream
    } else {
        format!("0~{upstream}")
    };
    format!("{upstream}-{revision}")
}

/// The `forge_asset_id` of the package for `architecture` built with
/// recipe `revision` from the raw asset whose SHA-256 is `input`: a new
/// upload of the same bytes is the same package, new bytes are a new one,
/// and the same bytes for two architectures (a script) are two packages.
pub fn built_asset_id(revision: u32, architecture: &str, input: &str) -> String {
    format!("{BUILT_PREFIX}{revision}:{architecture}:{input}")
}

/// What a built asset id holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltId<'a> {
    pub revision: u32,
    pub architecture: &'a str,
    /// SHA-256 of the raw asset it was built from.
    pub input: &'a str,
}

/// Revision, architecture and input of a built asset id.
pub fn parse_built_id(id: &str) -> Option<BuiltId<'_>> {
    let rest = id.strip_prefix(BUILT_PREFIX)?;
    let mut parts = rest.splitn(3, ':');
    let revision = parts.next()?.parse().ok()?;
    let architecture = parts.next()?;
    let input = parts.next()?;
    Some(BuiltId {
        revision,
        architecture,
        input,
    })
}

impl Asset {
    /// Whether Forgeshelf built this package from a recipe.
    pub fn is_built(&self) -> bool {
        self.forge_asset_id.starts_with(BUILT_PREFIX)
    }

    /// Recipe revision, architecture and input SHA-256 of a built package.
    pub fn built_from(&self) -> Option<BuiltId<'_>> {
        parse_built_id(&self.forge_asset_id)
    }

    /// Storage key of a built package.
    pub fn built_storage_key(&self) -> Option<&str> {
        if !self.is_built() {
            return None;
        }
        self.download_url.strip_prefix(BUILT_PREFIX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe() -> Recipe {
        Recipe {
            package_name: " tool ".into(),
            description: Some(" A tool\n\nLonger text. ".into()),
            license: Some("MIT".into()),
            homepage: Some("https://example.org".into()),
            maintainer: None,
            binary_name: Some(" ".into()),
            binary_path: Some("tool-*/tool".into()),
            assets: vec![
                RecipeAsset {
                    pattern: r"linux_amd64\.tar\.gz$".into(),
                    architecture: "amd64".into(),
                },
                RecipeAsset {
                    pattern: r"linux_arm64\.tar\.gz$".into(),
                    architecture: "arm64".into(),
                },
            ],
            depends: vec!["libc6 (>= 2.34)".into(), " ".into()],
            conflicts: vec![],
        }
    }

    fn rejects(change: impl FnOnce(&mut Recipe), message: &str) {
        let mut r = recipe();
        change(&mut r);
        let err = r.validated().unwrap_err();
        assert!(err.0.contains(message), "{err} should mention {message:?}");
    }

    #[test]
    fn validation_trims_and_keeps_good_recipes() {
        let r = recipe().validated().unwrap();
        assert_eq!(r.package_name, "tool");
        assert_eq!(r.description.as_deref(), Some("A tool\n\nLonger text."));
        assert_eq!(r.binary_name, None);
        assert_eq!(r.binary_name(), "tool");
        assert_eq!(r.depends, vec!["libc6 (>= 2.34)"]);
        assert_eq!(
            r.architecture_of("tool_1.0_linux_arm64.tar.gz").as_deref(),
            Some("arm64")
        );
        assert!(!r.matcher().wants("tool_1.0_darwin_arm64.tar.gz"));
    }

    #[test]
    fn validation_rejects_bad_fields() {
        rejects(|r| r.package_name = "Tool".into(), "packageName");
        rejects(|r| r.package_name = "a".into(), "packageName");
        rejects(|r| r.assets.clear(), "assets");
        rejects(|r| r.assets[0].pattern = "(".into(), "not a valid regex");
        rejects(|r| r.assets[1].architecture = "amd64".into(), "once");
        rejects(
            |r| r.assets[0].architecture = "x86-64".into(),
            "Debian names",
        );
        rejects(|r| r.binary_name = Some("../sh".into()), "binaryName");
        rejects(
            |r| r.binary_path = Some("../etc/passwd".into()),
            "binaryPath",
        );
        rejects(|r| r.binary_path = Some("/bin/sh".into()), "binaryPath");
        rejects(|r| r.homepage = Some("ftp://x".into()), "homepage");
        rejects(
            |r| r.maintainer = Some("a\nPackage: evil".into()),
            "maintainer",
        );
        rejects(|r| r.depends = vec!["a, b".into()], "depends");
        rejects(|r| r.depends = vec!["foo (>= 1".into()], "depends");
        rejects(|r| r.depends = vec!["libc6 (=> 2)".into()], "depends");
        rejects(|r| r.depends = vec!["| |".into()], "depends");
        rejects(|r| r.depends = vec!["(>> )".into()], "depends");
        rejects(|r| r.depends = vec!["a (>= 1:)".into()], "depends");
        rejects(|r| r.depends = vec!["a (>= 1-)".into()], "depends");
        rejects(|r| r.depends = vec!["a (= 1::2)".into()], "depends");
        rejects(|r| r.depends = vec!["a (= x:2)".into()], "depends");
        rejects(|r| r.assets[0].pattern = "a".repeat(257), "pattern");
        rejects(|r| r.conflicts = vec!["a\nb".into()], "conflicts");
        rejects(|r| r.description = Some("a\rb".into()), "description");
    }

    #[test]
    fn relations_are_what_debian_parses() {
        for good in [
            "libc6",
            "libc6 (>= 2.34)",
            "libc6(>=2.34)",
            "libc6:amd64 (= 1:2.3-1)",
            "musl | libc6 (<< 3)",
            "ca-certificates",
        ] {
            assert!(valid_relation(good), "{good}");
        }
    }

    #[test]
    fn versions_come_from_the_tag() {
        assert_eq!(deb_version("v1.2.3", 1), "1.2.3-1");
        assert_eq!(deb_version("1.2.3-rc1", 2), "1.2.3~rc1-2");
        assert_eq!(
            deb_version("v2.0.0-beta.1+build_7", 1),
            "2.0.0~beta.1+build.7-1"
        );
        assert_eq!(deb_version("nightly", 1), "0~nightly-1");
        assert_eq!(deb_version("version-3", 1), "0~version~3-1");
    }

    #[test]
    fn built_assets_carry_their_revision_and_input() {
        let asset = Asset {
            id: Uuid::nil(),
            forge_asset_id: built_asset_id(3, "amd64", "12345"),
            name: "tool_1.0-3_amd64.deb".into(),
            size: 1,
            sha256: "ab".repeat(32),
            download_url: format!("{BUILT_PREFIX}built/ab/{}", "ab".repeat(32)),
            content_type: None,
            format: crate::model::PackageFormat::Deb,
        };
        assert!(asset.is_built());
        assert_eq!(
            asset.built_from(),
            Some(BuiltId {
                revision: 3,
                architecture: "amd64",
                input: "12345"
            })
        );
        assert_eq!(
            asset.built_storage_key(),
            Some(format!("built/ab/{}", "ab".repeat(32)).as_str())
        );
    }
}
