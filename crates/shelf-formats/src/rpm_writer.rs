//! Writing RPM packages from a recipe, with the files and scripts every
//! built package shares ([`crate::recipe_layout`]). Payloads are gzip
//! compressed and dated like the release, so a build is reproducible.

use rpm::{BuildConfig, CompressionType, Dependency, FileOptions, PackageBuilder};
use shelf_core::recipe::{rpm_arch, rpm_relation};

use crate::FormatError;
use crate::deb_writer::BUILT_MAINTAINER;
use crate::recipe_layout::{self, RecipeBuild, description};

fn dependency(entry: &str) -> Option<Dependency> {
    let (name, constraint) = rpm_relation(entry)?;
    Some(match constraint {
        None => Dependency::any(name),
        Some(("<", v)) => Dependency::less(name, v),
        Some(("<=", v)) => Dependency::less_eq(name, v),
        Some(("=", v)) => Dependency::eq(name, v),
        Some((">=", v)) => Dependency::greater_eq(name, v),
        Some((_, v)) => Dependency::greater(name, v),
    })
}

/// The RPM architecture a build targets, or an error naming the Debian one.
pub fn target_arch(debian: &str) -> Result<&'static str, FormatError> {
    rpm_arch(debian).ok_or_else(|| {
        FormatError::Unsupported(format!("no RPM architecture for the Debian {debian}"))
    })
}

/// The RPM package a recipe describes.
pub fn build_recipe_rpm(build: RecipeBuild<'_>) -> Result<Vec<u8>, FormatError> {
    let recipe = build.recipe;
    let arch = target_arch(build.architecture)?;
    let description = description(recipe, build.repository);
    let summary = description.lines().next().unwrap_or(&recipe.package_name);
    let license = recipe.license.as_deref().unwrap_or("Unknown");
    let failed = |e: rpm::Error| FormatError::Invalid(format!("building the RPM: {e}"));

    let mut builder =
        PackageBuilder::new(&recipe.package_name, build.upstream, license, arch, summary);
    builder
        .using_config(
            BuildConfig::v4()
                .compression(CompressionType::Gzip)
                .source_date(u32::try_from(build.mtime).unwrap_or(u32::MAX)),
        )
        .release(build.revision.to_string())
        .description(description.clone())
        .packager(
            recipe
                .maintainer
                .clone()
                .unwrap_or_else(|| BUILT_MAINTAINER.to_owned()),
        )
        .vendor("Forgeshelf")
        .build_host("forgeshelf");
    if let Some(homepage) = &recipe.homepage {
        builder.url(homepage.clone());
    }
    for entry in &recipe.rpm_requires {
        if let Some(dep) = dependency(entry) {
            builder.requires(dep);
        }
    }
    for entry in &recipe.rpm_conflicts {
        if let Some(dep) = dependency(entry) {
            builder.conflicts(dep);
        }
    }

    let files = recipe_layout::files(recipe, build.repository, build.binary, build.extras);
    // The directories named after the package are its own: erasing it
    // removes them. Shared ones (/usr/bin, /etc…) belong to the system.
    let pkg = &recipe.package_name;
    let roots: Vec<String> = [
        "/etc",
        "/usr/share",
        "/usr/lib",
        "/usr/share/doc",
        "/usr/share/licenses",
    ]
    .iter()
    .map(|root| format!("{root}/{pkg}"))
    .collect();
    let mut dirs: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for file in &files {
        for dir in std::path::Path::new(&file.path).ancestors().skip(1) {
            let dir = dir.to_string_lossy();
            if roots
                .iter()
                .any(|r| dir == r.as_str() || dir.starts_with(&format!("{r}/")))
            {
                dirs.insert(dir.into_owned());
            }
        }
    }
    for dir in dirs {
        builder
            .with_dir_entry(FileOptions::dir(dir).permissions(0o755))
            .map_err(failed)?;
    }
    for file in files {
        let mode = u16::try_from(file.mode).unwrap_or(0o644);
        let mut options = FileOptions::new(file.path.clone()).permissions(mode);
        if file.config {
            options = options.config().noreplace();
        }
        builder
            .with_file_contents(file.data, options)
            .map_err(failed)?;
    }

    let scripts = recipe_layout::rpm_scripts(recipe);
    if let Some(body) = scripts.before_install {
        builder.pre_install_script(body);
    }
    if let Some(body) = scripts.after_install {
        builder.post_install_script(body);
    }
    if let Some(body) = scripts.before_remove {
        builder.pre_uninstall_script(body);
    }
    if let Some(body) = scripts.after_remove {
        builder.post_uninstall_script(body);
    }

    let package = builder.build().map_err(failed)?;
    let mut out = Vec::new();
    package.write(&mut out).map_err(failed)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use shelf_core::model::PackageFormat;
    use shelf_core::recipe::{Recipe, RecipeAsset, RecipeFile, Service, SystemUser};

    use super::*;

    fn recipe() -> Recipe {
        Recipe {
            package_name: "tool".into(),
            description: Some("A tool\n\nMore.".into()),
            license: Some("MIT".into()),
            homepage: Some("https://example.org".into()),
            maintainer: None,
            binary_name: None,
            binary_path: None,
            assets: vec![RecipeAsset {
                pattern: "x".into(),
                architecture: "arm64".into(),
                formats: vec![],
            }],
            depends: vec![],
            conflicts: vec![],
            rpm_requires: vec!["glibc >= 2.34".into(), "ca-certificates".into()],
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
                enable: false,
                restart_on_upgrade: true,
            }),
            directories: vec![],
            files: vec![RecipeFile {
                source: "config.toml".into(),
                destination: "/etc/tool/config.toml".into(),
                mode: None,
                config: true,
            }],
        }
    }

    fn build(arch: &str) -> Result<Vec<u8>, FormatError> {
        build_recipe_rpm(RecipeBuild {
            recipe: &recipe(),
            upstream: "1.2.3~rc1",
            revision: 2,
            architecture: arch,
            repository: "acme/tool",
            binary: b"\x7fELF program".to_vec(),
            extras: vec![b"port = 1\n".to_vec()],
            mtime: 1_700_000_000,
        })
    }

    #[tokio::test]
    async fn the_parser_reads_what_is_written() {
        let rpm = build("arm64").unwrap();
        let size = rpm.len() as u64;
        let (meta, _) = crate::parse_package(PackageFormat::Rpm, Box::new(rpm), size).await;
        let meta = meta.unwrap();
        assert_eq!(meta.summary.name, "tool");
        assert_eq!(meta.summary.version, "1.2.3~rc1-2");
        assert_eq!(meta.summary.arch, "aarch64");
        assert!(meta.data.contains("glibc"), "{}", meta.data);
    }

    #[test]
    fn builds_are_reproducible_and_need_an_rpm_architecture() {
        assert_eq!(build("arm64").unwrap(), build("arm64").unwrap());
        let err = build("mips").unwrap_err();
        assert!(err.to_string().contains("no RPM architecture"), "{err}");
    }
}
