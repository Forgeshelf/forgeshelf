//! Writing Alpine packages (apk-tools v2), unsigned: the index, signed,
//! names each package by the SHA-1 of its control stream.
//!
//! A package is two concatenated gzip streams. The control stream holds a
//! tar segment (without the two zero blocks ending an archive, so that the
//! data entries follow on) with `.PKGINFO`. The data stream is a complete
//! tar of the installed files, each regular file preceded by a PAX header
//! `APK-TOOLS.checksum.SHA1=<hex>`, as `abuild-tar --hash` writes them:
//! apk records it and `apk audit` checks the files against it. `.PKGINFO`
//! carries `datahash`, the SHA-256 of the compressed data stream, which
//! apk checks while installing. The output only depends on its input:
//! entries are sorted, owned by root and dated `mtime`.

use std::collections::BTreeSet;
use std::io::Write;

use sha1::{Digest as _, Sha1};
use sha2::Sha256;
use shelf_core::recipe::{Recipe, alpine_arch, alpine_version};

use crate::FormatError;
use crate::deb_writer::BUILT_MAINTAINER;
use crate::recipe_layout::{self, RecipeBuild, description};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn tar_header(kind: tar::EntryType, mode: u32, size: u64, mtime: u64) -> tar::Header {
    let mut header = tar::Header::new_ustar();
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

/// One PAX record: `<length> <key>=<value>\n`, the length counting itself.
fn pax_record(key: &str, value: &str) -> String {
    let body = format!(" {key}={value}\n");
    let mut len = body.len() + 1;
    while len.to_string().len() + body.len() != len {
        len += 1;
    }
    format!("{len}{body}")
}

/// Reproducible gzip writer: no file name, no date in its header.
fn gzip_writer<W: Write>(out: W) -> flate2::write::GzEncoder<W> {
    flate2::GzBuilder::new()
        .mtime(0)
        .write(out, flate2::Compression::best())
}

fn bad_tar(e: std::io::Error) -> FormatError {
    FormatError::Invalid(format!("writing the package: {e}"))
}

/// A file installed by the package.
struct ApkFile {
    /// Relative path, such as `usr/bin/tool`.
    path: String,
    mode: u32,
    data: Vec<u8>,
}

/// The data stream: a gzipped tar of `files` with their parent
/// directories, each regular file preceded by its SHA-1 PAX header.
fn data_stream(files: &[ApkFile], mtime: u64) -> Result<Vec<u8>, FormatError> {
    let dirs: BTreeSet<String> = files
        .iter()
        .flat_map(|f| std::path::Path::new(&f.path).ancestors().skip(1))
        .map(|d| d.to_string_lossy().into_owned())
        .filter(|d| !d.is_empty())
        .collect();
    let mut builder = tar::Builder::new(gzip_writer(Vec::new()));
    for path in &dirs {
        let mut dir = tar_header(tar::EntryType::Directory, 0o755, 0, mtime);
        builder
            .append_data(&mut dir, format!("{path}/"), std::io::empty())
            .map_err(bad_tar)?;
    }
    let mut sorted: Vec<&ApkFile> = files.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    for file in sorted {
        let record = pax_record("APK-TOOLS.checksum.SHA1", &hex(&Sha1::digest(&file.data)));
        let (dir, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        // As `tar --pax-option=exthdr.name=%d/PaxHeaders/%f`; apk ignores it.
        let mut pax_name = format!("{dir}/PaxHeaders/{name}");
        if pax_name.len() > 99 {
            let mut end = 99;
            while !pax_name.is_char_boundary(end) {
                end -= 1;
            }
            pax_name.truncate(end);
        }
        let mut pax = tar_header(tar::EntryType::XHeader, 0o644, record.len() as u64, mtime);
        builder
            .append_data(&mut pax, pax_name, record.as_bytes())
            .map_err(bad_tar)?;
        let mut header = tar_header(
            tar::EntryType::Regular,
            file.mode,
            file.data.len() as u64,
            mtime,
        );
        builder
            .append_data(&mut header, &file.path, file.data.as_slice())
            .map_err(bad_tar)?;
    }
    builder
        .into_inner()
        .and_then(flate2::write::GzEncoder::finish)
        .map_err(bad_tar)
}

/// The control stream: a gzipped tar segment holding `.PKGINFO`.
fn control_stream(pkginfo: &str, mtime: u64) -> Result<Vec<u8>, FormatError> {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar_header(tar::EntryType::Regular, 0o644, pkginfo.len() as u64, mtime);
    builder
        .append_data(&mut header, ".PKGINFO", pkginfo.as_bytes())
        .map_err(bad_tar)?;
    let mut segment = builder.into_inner().map_err(bad_tar)?;
    // Without the end-of-archive blocks: the data entries follow on.
    segment.truncate(segment.len() - 1024);
    let mut encoder = gzip_writer(Vec::new());
    encoder.write_all(&segment).map_err(bad_tar)?;
    encoder.finish().map_err(bad_tar)
}

/// A dependency as apk writes it: without spaces (`name>=1.0`).
fn compact(entry: &str) -> String {
    entry.split_whitespace().collect()
}

/// `.PKGINFO` of the package, `datahash` being the hex SHA-256 of the
/// compressed data stream.
fn pkginfo(build: &RecipeBuild<'_>, arch: &str, installed_size: u64, datahash: &str) -> String {
    let recipe = build.recipe;
    let name = &recipe.package_name;
    let description = description(recipe, build.repository);
    let packager = recipe.maintainer.as_deref().unwrap_or(BUILT_MAINTAINER);
    let mut fields: Vec<(&str, String)> = vec![
        ("pkgname", name.clone()),
        (
            "pkgver",
            format!("{}-r{}", alpine_version(build.upstream), build.revision),
        ),
        (
            "pkgdesc",
            description
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned(),
        ),
        ("url", recipe.homepage.clone().unwrap_or_default()),
        ("builddate", build.mtime.to_string()),
        ("packager", packager.to_owned()),
        ("size", installed_size.to_string()),
        ("arch", arch.to_owned()),
        ("origin", name.clone()),
    ];
    if let Some(maintainer) = &recipe.maintainer {
        fields.push(("maintainer", maintainer.clone()));
    }
    fields.push((
        "license",
        recipe.license.clone().unwrap_or_else(|| "unknown".into()),
    ));
    fields.extend(recipe.alpine_depends.iter().map(|d| ("depend", compact(d))));
    fields.extend(
        recipe
            .alpine_conflicts
            .iter()
            .map(|c| ("depend", format!("!{}", compact(c)))),
    );
    fields.push(("datahash", datahash.to_owned()));

    let mut out = String::from("# Generated by Forgeshelf\n");
    for (key, value) in fields {
        // A value is one line.
        let value = value.replace('\n', " ");
        out.push_str(&format!("{key} = {value}\n"));
    }
    out
}

/// Alpine has no systemd: users, services and their directories need it.
fn check_supported(recipe: &Recipe) -> Result<(), FormatError> {
    let mut systemd = Vec::new();
    if recipe.user.is_some() {
        systemd.push("user");
    }
    if recipe.service.is_some() {
        systemd.push("service");
    }
    if !recipe.directories.is_empty() {
        systemd.push("directories");
    }
    if systemd.is_empty() {
        Ok(())
    } else {
        Err(FormatError::Unsupported(format!(
            "Alpine packages cannot hold a recipe with {}: Alpine has no systemd",
            systemd.join(", ")
        )))
    }
}

/// The control and data streams of the package a recipe describes.
fn build_streams(build: &RecipeBuild<'_>) -> Result<(Vec<u8>, Vec<u8>), FormatError> {
    let recipe = build.recipe;
    check_supported(recipe)?;
    let arch = alpine_arch(build.architecture).ok_or_else(|| {
        FormatError::Unsupported(format!(
            "no Alpine architecture for the Debian {}",
            build.architecture
        ))
    })?;
    let files: Vec<ApkFile> = recipe_layout::files(
        recipe,
        build.repository,
        build.binary.clone(),
        build.extras.clone(),
    )
    .into_iter()
    .map(|f| ApkFile {
        path: f.path.trim_start_matches('/').to_owned(),
        mode: f.mode,
        data: f.data,
    })
    .collect();
    let installed_size: u64 = files.iter().map(|f| f.data.len() as u64).sum();
    let data = data_stream(&files, build.mtime)?;
    let datahash = hex(&Sha256::digest(&data));
    let control = control_stream(
        &pkginfo(build, arch, installed_size, &datahash),
        build.mtime,
    )?;
    Ok((control, data))
}

/// The Alpine package a recipe describes: refused for a recipe needing
/// systemd (a user, a service or directories).
pub fn build_recipe_apk(build: RecipeBuild<'_>) -> Result<Vec<u8>, FormatError> {
    let (mut control, data) = build_streams(&build)?;
    control.extend_from_slice(&data);
    Ok(control)
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use base64::Engine;
    use shelf_core::model::PackageFormat;
    use shelf_core::recipe::RecipeAsset;

    use super::*;

    fn recipe() -> Recipe {
        Recipe {
            package_name: "tool".into(),
            description: Some("A tool\n\nIt does things.".into()),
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
            depends: vec![],
            conflicts: vec![],
            rpm_requires: vec![],
            rpm_conflicts: vec![],
            arch_depends: vec![],
            arch_conflicts: vec![],
            alpine_depends: vec!["ca-certificates".into(), "musl >= 1.2".into()],
            alpine_conflicts: vec!["oldtool".into()],
            verify: None,
            user: None,
            service: None,
            directories: vec![],
            files: vec![],
        }
    }

    fn build_of(recipe: &Recipe) -> RecipeBuild<'_> {
        RecipeBuild {
            recipe,
            upstream: "1.2.3~rc1",
            revision: 2,
            architecture: "amd64",
            repository: "owner/tool",
            binary: b"\x7fELF program".to_vec(),
            extras: vec![],
            mtime: 1_700_000_000,
        }
    }

    fn build() -> Vec<u8> {
        build_recipe_apk(build_of(&recipe())).unwrap()
    }

    #[test]
    fn packages_are_reproducible() {
        assert_eq!(build(), build());
    }

    #[tokio::test]
    async fn the_parser_reads_what_is_written() {
        let apk = build();
        let size = apk.len() as u64;
        let (meta, _) = crate::parse_package(PackageFormat::Alpine, Box::new(apk), size).await;
        let meta = meta.unwrap();
        assert_eq!(meta.summary.name, "tool");
        assert_eq!(meta.summary.version, "1.2.3_rc1-r2");
        assert_eq!(meta.summary.arch, "x86_64");
    }

    #[test]
    fn the_index_checksum_is_the_control_stream_sha1() {
        let r = recipe();
        let (control, data) = build_streams(&build_of(&r)).unwrap();
        let mut apk = control.clone();
        apk.extend_from_slice(&data);
        let p = crate::alpine::parse_prefix(&apk).unwrap().unwrap();
        assert_eq!(
            p.checksum,
            format!(
                "Q1{}",
                base64::engine::general_purpose::STANDARD.encode(Sha1::digest(&control))
            )
        );
        assert_eq!(p.description, "A tool");
        assert_eq!(p.url, "https://example.org");
        assert_eq!(p.license, "MIT");
        assert_eq!(p.origin, "tool");
        assert_eq!(p.build_date, Some(1_700_000_000));
        assert_eq!(p.depends, ["ca-certificates", "musl>=1.2", "!oldtool"]);
        let copyright_len = recipe_layout::files(&r, "owner/tool", vec![], vec![])[1]
            .data
            .len() as u64;
        assert_eq!(p.installed_size, Some(12 + copyright_len));

        // The control segment has no end blocks; datahash names the data.
        let mut segment = Vec::new();
        flate2::read::GzDecoder::new(control.as_slice())
            .read_to_end(&mut segment)
            .unwrap();
        assert_eq!(segment.len() % 512, 0);
        assert!(segment[segment.len() - 512..].iter().any(|b| *b != 0));
        let text = String::from_utf8_lossy(&segment);
        assert!(
            text.contains(&format!("datahash = {}\n", hex(&Sha256::digest(&data)))),
            "{text}"
        );
    }

    #[test]
    fn files_carry_their_sha1() {
        let r = recipe();
        let (_, data) = build_streams(&build_of(&r)).unwrap();
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(data.as_slice()));
        let mut seen = Vec::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let path = entry.path().unwrap().to_string_lossy().into_owned();
            let checksum = entry
                .pax_extensions()
                .unwrap()
                .into_iter()
                .flatten()
                .map(|e| e.unwrap())
                .find(|e| e.key() == Ok("APK-TOOLS.checksum.SHA1"))
                .map(|e| e.value().unwrap().to_owned());
            let mode = entry.header().mode().unwrap();
            let mut content = Vec::new();
            entry.read_to_end(&mut content).unwrap();
            if path == "usr/bin/tl" {
                assert_eq!(checksum, Some(hex(&Sha1::digest(&content))));
            }
            seen.push((path, mode, checksum.is_some()));
        }
        let seen: Vec<(&str, u32, bool)> =
            seen.iter().map(|(p, m, c)| (p.as_str(), *m, *c)).collect();
        assert_eq!(
            seen,
            [
                ("usr/", 0o755, false),
                ("usr/bin/", 0o755, false),
                ("usr/share/", 0o755, false),
                ("usr/share/doc/", 0o755, false),
                ("usr/share/doc/tool/", 0o755, false),
                ("usr/bin/tl", 0o755, true),
                ("usr/share/doc/tool/copyright", 0o644, true),
            ]
        );
    }

    #[test]
    fn pax_records_count_their_own_length() {
        let record = pax_record("APK-TOOLS.checksum.SHA1", &"a".repeat(40));
        assert_eq!(record.len(), 68);
        assert!(record.starts_with("68 "));
        let short = pax_record("k", "v");
        assert_eq!(short, "6 k=v\n");
    }

    #[test]
    fn recipes_needing_systemd_are_refused() {
        let mut r = recipe();
        r.service = Some(shelf_core::recipe::Service {
            arguments: vec![],
            environment_file: None,
            working_directory: None,
            restart: Default::default(),
            enable: true,
            restart_on_upgrade: true,
        });
        let err = build_recipe_apk(build_of(&r)).unwrap_err();
        assert!(
            matches!(&err, FormatError::Unsupported(m) if m.contains("service")),
            "{err}"
        );
    }

    #[test]
    fn unknown_architectures_are_refused() {
        let r = recipe();
        let mut build = build_of(&r);
        build.architecture = "mips";
        assert!(matches!(
            build_recipe_apk(build),
            Err(FormatError::Unsupported(_))
        ));
    }
}
