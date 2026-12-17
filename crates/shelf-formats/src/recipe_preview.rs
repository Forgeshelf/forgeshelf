//! What a recipe will build, shown before it is saved: the same files,
//! fields and scripts the writers produce, without the binary.

use serde::Serialize;
use shelf_core::recipe::{Recipe, rpm_arch};

use crate::deb_writer::{BUILT_MAINTAINER, recipe_control, recipe_fields};
use crate::recipe_layout::{self, Scripts, description};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFile {
    pub path: String,
    /// Octal, such as `0644`.
    pub mode: String,
    pub config: bool,
    /// `binary`, `archive` (with `source`) or `generated`.
    pub origin: &'static str,
    /// The path in the archive, for `archive`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The content of a generated file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Script {
    pub name: &'static str,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RpmPreview {
    pub name: String,
    pub version: String,
    pub release: String,
    /// None when RPM has no such architecture.
    pub architecture: Option<&'static str>,
    pub license: String,
    pub summary: String,
    pub packager: String,
    pub requires: Vec<String>,
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipePreview {
    /// The Debian architecture shown (the recipe's first).
    pub architecture: String,
    pub files: Vec<PreviewFile>,
    /// The Debian control file.
    pub deb_control: String,
    pub deb_scripts: Vec<Script>,
    pub rpm: RpmPreview,
    pub rpm_scripts: Vec<Script>,
}

fn scripts(scripts: Scripts, names: [&'static str; 4]) -> Vec<Script> {
    [
        scripts.before_install,
        scripts.after_install,
        scripts.before_remove,
        scripts.after_remove,
    ]
    .into_iter()
    .zip(names)
    .filter_map(|(body, name)| body.map(|body| Script { name, body }))
    .collect()
}

/// The packages `recipe` builds for release version `upstream` and
/// package `revision`, from `owner/repo`.
pub fn preview(recipe: &Recipe, upstream: &str, revision: u32, repository: &str) -> RecipePreview {
    let architecture = recipe
        .assets
        .first()
        .map_or("amd64", |a| a.architecture.as_str())
        .to_owned();
    let extras = vec![Vec::new(); recipe.files.len()];
    let files = recipe_layout::files(recipe, repository, Vec::new(), extras)
        .into_iter()
        .enumerate()
        .map(|(n, f)| {
            let source = n
                .checked_sub(1)
                .and_then(|i| recipe.files.get(i))
                .map(|file| file.source.clone());
            let (origin, content) = match (n, &source) {
                (0, _) => ("binary", None),
                (_, Some(_)) => ("archive", None),
                _ => (
                    "generated",
                    Some(String::from_utf8_lossy(&f.data).into_owned()),
                ),
            };
            PreviewFile {
                path: f.path,
                mode: format!("{:04o}", f.mode),
                config: f.config,
                origin,
                source,
                content,
            }
        })
        .collect();
    let fields = recipe_fields(recipe, upstream, revision, &architecture, repository);
    let full = description(recipe, repository);
    RecipePreview {
        files,
        deb_control: recipe_control(&fields),
        deb_scripts: scripts(
            recipe_layout::deb_scripts(recipe),
            ["preinst", "postinst", "prerm", "postrm"],
        ),
        rpm: RpmPreview {
            name: recipe.package_name.clone(),
            version: upstream.to_owned(),
            release: revision.to_string(),
            architecture: rpm_arch(&architecture),
            license: recipe.license.clone().unwrap_or_else(|| "Unknown".into()),
            summary: full.lines().next().unwrap_or_default().to_owned(),
            packager: recipe
                .maintainer
                .clone()
                .unwrap_or_else(|| BUILT_MAINTAINER.to_owned()),
            requires: recipe.rpm_requires.clone(),
            conflicts: recipe.rpm_conflicts.clone(),
        },
        rpm_scripts: scripts(
            recipe_layout::rpm_scripts(recipe),
            ["%pre", "%post", "%preun", "%postun"],
        ),
        architecture,
    }
}

#[cfg(test)]
mod tests {
    use shelf_core::recipe::{RecipeAsset, RecipeFile, Service, SystemUser};

    use super::*;

    #[test]
    fn the_preview_lists_what_the_packages_hold() {
        let recipe = Recipe {
            package_name: "tool".into(),
            description: Some("A tool".into()),
            license: Some("MIT".into()),
            homepage: None,
            maintainer: None,
            binary_name: None,
            binary_path: None,
            assets: vec![RecipeAsset {
                pattern: "arm64".into(),
                architecture: "arm64".into(),
                formats: vec![],
            }],
            depends: vec!["libc6".into()],
            conflicts: vec![],
            rpm_requires: vec!["glibc".into()],
            rpm_conflicts: vec![],
            arch_depends: vec![],
            arch_conflicts: vec![],
            alpine_depends: vec![],
            alpine_conflicts: vec![],
            verify: None,
            user: Some(SystemUser {
                name: "tool".into(),
                home: None,
            }),
            service: Some(Service {
                arguments: vec![],
                environment_file: None,
                working_directory: None,
                restart: Default::default(),
                enable: true,
                restart_on_upgrade: true,
            }),
            directories: vec![],
            files: vec![RecipeFile {
                source: "*/tool.toml".into(),
                destination: "/etc/tool/tool.toml".into(),
                mode: None,
                config: false,
            }],
        };
        let p = preview(&recipe, "1.2.3", 4, "acme/tool");
        assert_eq!(p.architecture, "arm64");
        let origins: Vec<(&str, &str)> = p
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.origin))
            .collect();
        assert_eq!(
            origins,
            [
                ("/usr/bin/tool", "binary"),
                ("/etc/tool/tool.toml", "archive"),
                ("/usr/lib/sysusers.d/tool.conf", "generated"),
                ("/usr/lib/systemd/system/tool.service", "generated"),
                ("/usr/share/doc/tool/copyright", "generated"),
            ]
        );
        assert!(p.files[1].config, "below /etc");
        assert!(p.files[3].content.as_deref().unwrap().contains("User=tool"));
        assert!(p.deb_control.contains("Version: 1.2.3-4\n"));
        assert!(p.deb_control.contains("Depends: libc6\n"));
        assert_eq!(p.rpm.architecture, Some("aarch64"));
        assert_eq!(p.rpm.requires, ["glibc"]);
        let names: Vec<&str> = p.deb_scripts.iter().map(|s| s.name).collect();
        assert_eq!(names, ["preinst", "postinst", "prerm", "postrm"]);
        assert_eq!(p.rpm_scripts[0].name, "%pre");
    }
}
