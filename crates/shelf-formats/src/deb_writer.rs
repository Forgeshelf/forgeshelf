//! Writing Debian packages: an `ar` archive of `debian-binary`,
//! `control.tar.gz` and `data.tar.gz`. The output only depends on its
//! input: entries are sorted, owned by root and dated `mtime`.

use std::borrow::Cow;
use std::collections::BTreeSet;

use crate::recipe_layout::{self, RecipeBuild, description};

use crate::FormatError;
use crate::output::gzip;

/// A file installed by the package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebFile<'a> {
    /// Absolute path, such as `/usr/bin/tool`.
    pub path: String,
    pub mode: u32,
    pub data: Cow<'a, [u8]>,
}

/// Default maintainer of built packages.
pub const BUILT_MAINTAINER: &str = "Forgeshelf <noreply@forgeshelf.invalid>";

/// Control file text: one `Name: value` line per field. A multi-line
/// value (the description) continues on lines starting with a space, an
/// empty line written ` .`.
fn control_text(fields: &[(&str, String)]) -> String {
    let mut out = String::new();
    for (name, value) in fields {
        let mut lines = value.lines();
        out.push_str(name);
        out.push_str(": ");
        out.push_str(lines.next().unwrap_or_default().trim());
        out.push('\n');
        for line in lines {
            let line = line.trim_end();
            out.push(' ');
            out.push_str(if line.is_empty() { "." } else { line });
            out.push('\n');
        }
    }
    out
}

fn tar_header(kind: tar::EntryType, mode: u32, size: u64, mtime: u64) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(kind);
    header.set_mode(mode);
    header.set_uid(0);
    header.set_gid(0);
    header.set_username("root").expect("short name");
    header.set_groupname("root").expect("short name");
    header.set_mtime(mtime);
    header.set_size(size);
    header
}

/// A tar archive of `files`, relative to `./`, with every parent directory. Paths
/// longer than a tar header holds get a GNU long name entry, as dpkg reads.
fn tar_into<W: std::io::Write>(out: W, files: &[DebFile<'_>], mtime: u64) -> std::io::Result<W> {
    let dirs: BTreeSet<String> = files
        .iter()
        .flat_map(|f| std::path::Path::new(&f.path).ancestors().skip(1))
        .map(|d| d.to_string_lossy().trim_start_matches('/').to_owned())
        .filter(|d| !d.is_empty())
        .collect();
    let mut builder = tar::Builder::new(out);
    let mut dir = tar_header(tar::EntryType::Directory, 0o755, 0, mtime);
    builder.append_data(&mut dir, "./", std::io::empty())?;
    for path in &dirs {
        let mut dir = tar_header(tar::EntryType::Directory, 0o755, 0, mtime);
        builder.append_data(&mut dir, format!("{path}/"), std::io::empty())?;
    }
    let mut sorted: Vec<&DebFile<'_>> = files.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    for file in sorted {
        let mut header = tar_header(
            tar::EntryType::Regular,
            file.mode,
            file.data.len() as u64,
            mtime,
        );
        builder.append_data(
            &mut header,
            file.path.trim_start_matches('/'),
            &file.data[..],
        )?;
    }
    builder.into_inner()
}

fn ar_member(out: &mut Vec<u8>, name: &str, data: &[u8], mtime: u64) {
    out.extend_from_slice(
        format!(
            "{name:<16}{mtime:<12}{uid:<6}{gid:<6}{mode:<8}{size:<10}`\n",
            uid = 0,
            gid = 0,
            mode = "100644",
            size = data.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(b'\n');
    }
}

/// A Debian package from its control fields (without `Installed-Size`,
/// computed here) and files.
pub fn build_deb(
    fields: &[(&str, String)],
    files: &[DebFile<'_>],
    scripts: &[DebFile<'_>],
    mtime: u64,
) -> Result<Vec<u8>, FormatError> {
    let installed_kib: u64 = files
        .iter()
        .map(|f| (f.data.len() as u64).div_ceil(1024))
        .sum();
    let mut fields = fields.to_vec();
    let at = fields
        .iter()
        .position(|(n, _)| *n == "Description")
        .unwrap_or(fields.len());
    fields.insert(at, ("Installed-Size", installed_kib.max(1).to_string()));
    let mut control = vec![DebFile {
        path: "/control".into(),
        mode: 0o644,
        data: Cow::Owned(control_text(&fields).into_bytes()),
    }];
    control.extend_from_slice(scripts);

    let mut out = b"!<arch>\n".to_vec();
    ar_member(&mut out, "debian-binary", b"2.0\n", mtime);
    ar_member(
        &mut out,
        "control.tar.gz",
        &gzip(&tar_into(Vec::new(), &control, mtime).map_err(bad_tar)?),
        mtime,
    );
    // Written straight into the compressor: the binary may weigh hundreds
    // of megabytes, an uncompressed copy is not needed. Reproducible: no
    // name, no date in the gzip header.
    let encoder = flate2::GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), flate2::Compression::default());
    let data = tar_into(encoder, files, mtime)
        .and_then(flate2::write::GzEncoder::finish)
        .map_err(bad_tar)?;
    ar_member(&mut out, "data.tar.gz", &data, mtime);
    Ok(out)
}

fn bad_tar(e: std::io::Error) -> FormatError {
    FormatError::Invalid(format!("writing the package: {e}"))
}

/// The control fields of the package a recipe describes (without
/// `Installed-Size`, computed from the files).
pub fn recipe_fields(
    recipe: &shelf_core::recipe::Recipe,
    upstream: &str,
    revision: u32,
    architecture: &str,
    repository: &str,
) -> Vec<(&'static str, String)> {
    let name = &recipe.package_name;
    let mut fields: Vec<(&'static str, String)> = vec![
        ("Package", name.clone()),
        ("Version", format!("{upstream}-{revision}")),
        ("Architecture", architecture.to_owned()),
        (
            "Maintainer",
            recipe
                .maintainer
                .clone()
                .unwrap_or_else(|| BUILT_MAINTAINER.to_owned()),
        ),
        ("Section", "misc".into()),
        ("Priority", "optional".into()),
    ];
    if !recipe.depends.is_empty() {
        fields.push(("Depends", recipe.depends.join(", ")));
    }
    if !recipe.conflicts.is_empty() {
        fields.push(("Conflicts", recipe.conflicts.join(", ")));
    }
    if let Some(homepage) = &recipe.homepage {
        fields.push(("Homepage", homepage.clone()));
    }
    fields.push(("Description", description(recipe, repository)));
    fields
}

/// The control file of those fields, as written in the package.
pub fn recipe_control(fields: &[(&str, String)]) -> String {
    control_text(fields)
}

/// The Debian package a recipe describes.
pub fn build_recipe_deb(build: RecipeBuild<'_>) -> Result<Vec<u8>, FormatError> {
    let recipe = build.recipe;
    let fields = recipe_fields(
        recipe,
        build.upstream,
        build.revision,
        build.architecture,
        build.repository,
    );

    let files = recipe_layout::files(recipe, build.repository, build.binary, build.extras);
    let conffiles: String = files
        .iter()
        .filter(|f| f.config)
        .map(|f| format!("{}\n", f.path))
        .collect();
    let mut control = Vec::new();
    if !conffiles.is_empty() {
        control.push(DebFile {
            path: "/conffiles".into(),
            mode: 0o644,
            data: Cow::Owned(conffiles.into_bytes()),
        });
    }
    let scripts = recipe_layout::deb_scripts(recipe);
    for (name, body) in [
        ("preinst", scripts.before_install),
        ("postinst", scripts.after_install),
        ("prerm", scripts.before_remove),
        ("postrm", scripts.after_remove),
    ] {
        if let Some(body) = body {
            control.push(DebFile {
                path: format!("/{name}"),
                mode: 0o755,
                data: Cow::Owned(body.into_bytes()),
            });
        }
    }
    let files: Vec<DebFile> = files
        .into_iter()
        .map(|f| DebFile {
            path: f.path,
            mode: f.mode,
            data: f.data,
        })
        .collect();
    build_deb(&fields, &files, &control, build.mtime)
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use shelf_core::model::PackageFormat;
    use shelf_core::recipe::{Recipe, RecipeAsset};

    use super::*;
    use crate::deb::DebControl;

    fn recipe() -> Recipe {
        Recipe {
            package_name: "tool".into(),
            description: Some("A tool\n\nIt does things.\nWell.".into()),
            license: Some("MIT".into()),
            homepage: Some("https://example.org".into()),
            maintainer: None,
            binary_name: Some("tl".into()),
            binary_path: None,
            assets: vec![RecipeAsset {
                pattern: "amd64".into(),
                architecture: "amd64".into(),
                formats: vec![],
            }],
            depends: vec!["libc6 (>= 2.34)".into(), "ca-certificates".into()],
            conflicts: vec![],
            rpm_requires: vec![],
            rpm_conflicts: vec![],
            arch_depends: vec![],
            arch_conflicts: vec![],
            alpine_depends: vec![],
            alpine_conflicts: vec![],
            verify: None,
            user: None,
            service: None,
            directories: vec![],
            files: vec![],
        }
    }

    fn build() -> Vec<u8> {
        build_with(recipe())
    }

    fn build_with(recipe: Recipe) -> Vec<u8> {
        build_recipe_deb(RecipeBuild {
            recipe: &recipe,
            upstream: "1.2.3~rc1",
            revision: 1,
            architecture: "amd64",
            repository: "owner/tool",
            binary: b"\x7fELF program",
            extras: &[],
            mtime: 1_700_000_000,
        })
        .unwrap()
    }

    /// Members of an ar archive.
    fn members(deb: &[u8]) -> Vec<(String, Vec<u8>)> {
        assert!(deb.starts_with(b"!<arch>\n"));
        let mut at = 8;
        let mut out = Vec::new();
        while at < deb.len() {
            let header = &deb[at..at + 60];
            assert_eq!(&header[58..], b"`\n");
            let name = String::from_utf8_lossy(&header[..16]).trim().to_owned();
            let size: usize = String::from_utf8_lossy(&header[48..58])
                .trim()
                .parse()
                .unwrap();
            out.push((name, deb[at + 60..at + 60 + size].to_vec()));
            at += 60 + size + size % 2;
        }
        out
    }

    fn entries(tar_gz: &[u8]) -> Vec<(String, u32, Vec<u8>)> {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(tar_gz));
        archive
            .entries()
            .unwrap()
            .map(|e| {
                let mut e = e.unwrap();
                let path = e.path().unwrap().to_string_lossy().into_owned();
                let mode = e.header().mode().unwrap();
                let mut data = Vec::new();
                e.read_to_end(&mut data).unwrap();
                (path, mode, data)
            })
            .collect()
    }

    #[test]
    fn packages_are_reproducible() {
        assert_eq!(build(), build());
    }

    #[tokio::test]
    async fn the_parser_reads_what_is_written() {
        let deb = build();
        let size = deb.len() as u64;
        let (meta, _) = crate::parse_package(PackageFormat::Deb, Box::new(deb), size).await;
        let meta = meta.unwrap();
        assert_eq!(meta.summary.name, "tool");
        assert_eq!(meta.summary.version, "1.2.3~rc1-1");
        assert_eq!(meta.summary.arch, "amd64");
        let control: DebControl = serde_json::from_str(&meta.data).unwrap();
        assert_eq!(
            control.get("Depends"),
            Some("libc6 (>= 2.34), ca-certificates")
        );
        assert_eq!(control.get("Maintainer"), Some(BUILT_MAINTAINER));
        assert_eq!(control.get("Installed-Size"), Some("2"));
        assert_eq!(control.get("Homepage"), Some("https://example.org"));
    }

    #[tokio::test]
    async fn the_longest_names_still_build() {
        let mut long = recipe();
        long.package_name = format!("t{}", "o".repeat(99));
        long.binary_name = Some("b".repeat(100));
        let deb = build_with(long.clone());
        let data = entries(&members(&deb)[2].1);
        let paths: Vec<&str> = data.iter().map(|(p, _, _)| p.as_str()).collect();
        assert!(
            paths.contains(&format!("usr/bin/{}", "b".repeat(100)).as_str()),
            "{paths:?}"
        );
        assert!(
            paths.contains(&format!("usr/share/doc/{}/copyright", long.package_name).as_str()),
            "{paths:?}"
        );
        let size = deb.len() as u64;
        let (meta, _) = crate::parse_package(PackageFormat::Deb, Box::new(deb), size).await;
        assert_eq!(meta.unwrap().summary.name, long.package_name);
    }

    #[test]
    fn services_bring_their_scripts_and_conffiles() {
        let mut r = recipe();
        r.user = Some(shelf_core::recipe::SystemUser {
            name: "tool".into(),
            home: None,
        });
        r.service = Some(shelf_core::recipe::Service {
            arguments: vec![],
            environment_file: None,
            working_directory: None,
            restart: Default::default(),
            enable: true,
            restart_on_upgrade: true,
        });
        r.files = vec![shelf_core::recipe::RecipeFile {
            source: "config.toml".into(),
            destination: "/etc/tool/config.toml".into(),
            mode: None,
            config: true,
        }];
        let deb = build_recipe_deb(RecipeBuild {
            recipe: &r,
            upstream: "1.0",
            revision: 1,
            architecture: "amd64",
            repository: "owner/tool",
            binary: b"\x7fELF program",
            extras: &[b"port = 1\n".to_vec()],
            mtime: 1_700_000_000,
        })
        .unwrap();
        let control = entries(&members(&deb)[1].1);
        let modes: Vec<(&str, u32)> = control
            .iter()
            .map(|(p, m, _)| (p.as_str(), *m))
            .filter(|(p, _)| *p != "./")
            .collect();
        assert_eq!(
            modes,
            [
                ("conffiles", 0o644),
                ("control", 0o644),
                ("postinst", 0o755),
                ("postrm", 0o755),
                ("preinst", 0o755),
                ("prerm", 0o755),
            ]
        );
        let conffiles = &control.iter().find(|(p, _, _)| p == "conffiles").unwrap().2;
        assert_eq!(conffiles, b"/etc/tool/config.toml\n");
    }

    #[test]
    fn the_layout_is_the_one_dpkg_expects() {
        let deb = build();
        let members = members(&deb);
        let names: Vec<&str> = members.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["debian-binary", "control.tar.gz", "data.tar.gz"]);
        assert_eq!(members[0].1, b"2.0\n");

        let control = entries(&members[1].1);
        let text = String::from_utf8(
            control
                .iter()
                .find(|(p, _, _)| p.trim_start_matches("./") == "control")
                .unwrap()
                .2
                .clone(),
        )
        .unwrap();
        assert!(
            text.ends_with("Description: A tool\n .\n It does things.\n Well.\n"),
            "{text}"
        );

        let data = entries(&members[2].1);
        let paths: Vec<(&str, u32)> = data.iter().map(|(p, m, _)| (p.as_str(), *m)).collect();
        assert_eq!(
            paths,
            [
                ("./", 0o755),
                ("usr/", 0o755),
                ("usr/bin/", 0o755),
                ("usr/share/", 0o755),
                ("usr/share/doc/", 0o755),
                ("usr/share/doc/tool/", 0o755),
                ("usr/bin/tl", 0o755),
                ("usr/share/doc/tool/copyright", 0o644),
            ]
        );
        let copyright = String::from_utf8(data[7].2.clone()).unwrap();
        assert!(copyright.contains("License: MIT"), "{copyright}");
    }
}
