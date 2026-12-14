//! Finding the binary to package in a release asset: the asset itself, a
//! compressed copy of it, or one file of a tar or zip archive.

use std::io::{Cursor, Read};

use crate::FormatError;

/// Largest binary packaged, once decompressed.
pub const MAX_BINARY_SIZE: u64 = 1 << 30;

/// How a release asset holds its binary, from its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetKind {
    Bare,
    Gz,
    Xz,
    Zst,
    TarGz,
    TarXz,
    TarZst,
    Tar,
    Zip,
}

impl AssetKind {
    pub fn of(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        let ends = |s: &str| lower.ends_with(s);
        if ends(".tar.gz") || ends(".tgz") {
            Self::TarGz
        } else if ends(".tar.xz") || ends(".txz") {
            Self::TarXz
        } else if ends(".tar.zst") || ends(".tzst") {
            Self::TarZst
        } else if ends(".tar") {
            Self::Tar
        } else if ends(".zip") {
            Self::Zip
        } else if ends(".gz") {
            Self::Gz
        } else if ends(".xz") {
            Self::Xz
        } else if ends(".zst") {
            Self::Zst
        } else {
            Self::Bare
        }
    }

    fn is_archive(self) -> bool {
        matches!(
            self,
            Self::TarGz | Self::TarXz | Self::TarZst | Self::Tar | Self::Zip
        )
    }
}

fn bad(what: &str) -> impl Fn(std::io::Error) -> FormatError + '_ {
    move |e| FormatError::invalid(format!("{what}: {e}"))
}

/// Read at most `MAX_BINARY_SIZE` bytes.
fn read_limited(reader: impl Read, what: &str) -> Result<Vec<u8>, FormatError> {
    let mut out = Vec::new();
    reader
        .take(MAX_BINARY_SIZE + 1)
        .read_to_end(&mut out)
        .map_err(bad(what))?;
    if out.len() as u64 > MAX_BINARY_SIZE {
        return Err(FormatError::TooLarge {
            limit: MAX_BINARY_SIZE,
        });
    }
    Ok(out)
}

fn decompress<'a>(kind: AssetKind, data: &'a [u8]) -> Result<Box<dyn Read + 'a>, FormatError> {
    Ok(match kind {
        AssetKind::Gz | AssetKind::TarGz => Box::new(flate2::read::GzDecoder::new(data)),
        AssetKind::Xz | AssetKind::TarXz => Box::new(lzma_rust2::XzReader::new(data, true)),
        AssetKind::Zst | AssetKind::TarZst => Box::new(
            ruzstd::decoding::StreamingDecoder::new(data)
                .map_err(|e| FormatError::invalid(format!("zstd: {e}")))?,
        ),
        AssetKind::Bare | AssetKind::Tar | AssetKind::Zip => Box::new(data),
    })
}

/// Whether `path` matches `pattern`: `*` and `?` within a path segment,
/// `**` for any number of segments.
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    let p: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let s: Vec<&str> = path
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    wildcard(
        &p,
        &s,
        |p| *p == "**",
        |p, s| {
            let (p, s) = (p.as_bytes(), s.as_bytes());
            wildcard(p, s, |c| *c == b'*', |c, b| *c == b'?' || c == b)
        },
    )
}

/// Wildcard matching in linear passes: `any` items of `pattern` match any
/// run of `items`, the others one item each when `one` accepts it.
fn wildcard<P, T>(
    pattern: &[P],
    items: &[T],
    any: impl Fn(&P) -> bool,
    one: impl Fn(&P, &T) -> bool,
) -> bool {
    let (mut p, mut i) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while i < items.len() {
        if p < pattern.len() && any(&pattern[p]) {
            star = Some((p, i));
            p += 1;
        } else if p < pattern.len() && one(&pattern[p], &items[i]) {
            p += 1;
            i += 1;
        } else if let Some((sp, si)) = star {
            // Let the last wildcard take one more item.
            p = sp + 1;
            i = si + 1;
            star = Some((sp, si + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(any)
}

/// Whether the bytes look like a program Linux can run: an ELF file or a
/// script with a `#!` line.
fn executable(data: &[u8]) -> bool {
    data.starts_with(b"\x7fELF") || data.starts_with(b"#!")
}

/// Picks the one file `wanted` accepts among an archive's regular files.
struct Picker<'a> {
    pattern: Option<&'a str>,
    name: &'a str,
    found: Vec<String>,
    bytes: Option<Vec<u8>>,
}

impl Picker<'_> {
    fn wants(&self, path: &str) -> bool {
        match self.pattern {
            Some(p) => glob_matches(p, path),
            None => path.rsplit('/').next() == Some(self.name),
        }
    }

    fn finish(self) -> Result<Vec<u8>, FormatError> {
        let what = match self.pattern {
            Some(p) => format!("matching {p:?}"),
            None => format!("named {:?}", self.name),
        };
        match self.found.len() {
            0 => Err(FormatError::invalid(format!(
                "no file {what} in the archive"
            ))),
            1 => Ok(self.bytes.unwrap_or_default()),
            _ => Err(FormatError::invalid(format!(
                "several files {what} in the archive ({}): set binaryPath",
                self.found.join(", ")
            ))),
        }
    }
}

/// The binary `asset_name` holds. In an archive it is the one regular file
/// matching `binary_path`, or when unset the one named `binary_name`.
pub fn extract_binary(
    asset_name: &str,
    data: &[u8],
    binary_path: Option<&str>,
    binary_name: &str,
) -> Result<Vec<u8>, FormatError> {
    let kind = AssetKind::of(asset_name);
    let mut picker = Picker {
        pattern: binary_path,
        name: binary_name,
        found: Vec::new(),
        bytes: None,
    };
    let binary = if !kind.is_archive() {
        read_limited(decompress(kind, data)?, asset_name)?
    } else if kind == AssetKind::Zip {
        let mut zip = zip::ZipArchive::new(Cursor::new(data))
            .map_err(|e| FormatError::invalid(format!("{asset_name}: {e}")))?;
        for i in 0..zip.len() {
            let mut file = zip
                .by_index(i)
                .map_err(|e| FormatError::invalid(format!("{asset_name}: {e}")))?;
            let Some(path) = file.enclosed_name() else {
                continue;
            };
            let path = path.to_string_lossy().replace('\\', "/");
            if !file.is_file() || file.is_symlink() || !picker.wants(&path) {
                continue;
            }
            if file.size() > MAX_BINARY_SIZE {
                return Err(FormatError::TooLarge {
                    limit: MAX_BINARY_SIZE,
                });
            }
            if picker.found.is_empty() {
                picker.bytes = Some(read_limited(&mut file, &path)?);
            }
            picker.found.push(path);
        }
        picker.finish()?
    } else {
        let mut archive = tar::Archive::new(decompress(kind, data)?);
        for entry in archive.entries().map_err(bad(asset_name))? {
            let mut entry = entry.map_err(bad(asset_name))?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry.path().map_err(bad(asset_name))?;
            let path = path.to_string_lossy().into_owned();
            if !picker.wants(&path) {
                continue;
            }
            if picker.found.is_empty() {
                picker.bytes = Some(read_limited(&mut entry, &path)?);
            }
            picker.found.push(path);
        }
        picker.finish()?
    };
    if !executable(&binary) {
        return Err(FormatError::invalid(format!(
            "{asset_name}: the binary is neither an ELF file nor a script"
        )));
    }
    Ok(binary)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    const ELF: &[u8] = b"\x7fELF fake program";

    fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, path, *data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    fn gz(data: &[u8]) -> Vec<u8> {
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (path, data) in files {
            writer
                .start_file(*path, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn kinds_come_from_the_name() {
        assert_eq!(AssetKind::of("tool_linux_amd64"), AssetKind::Bare);
        assert_eq!(AssetKind::of("tool.TAR.GZ"), AssetKind::TarGz);
        assert_eq!(AssetKind::of("tool.tgz"), AssetKind::TarGz);
        assert_eq!(AssetKind::of("tool-x86_64.gz"), AssetKind::Gz);
        assert_eq!(AssetKind::of("tool.tar.zst"), AssetKind::TarZst);
        assert_eq!(AssetKind::of("tool.zip"), AssetKind::Zip);
    }

    #[test]
    fn globs_match_segments() {
        assert!(glob_matches("tool-*/bin/tool", "tool-1.2/bin/tool"));
        assert!(glob_matches("tool-*/bin/tool", "./tool-1.2/bin/tool"));
        assert!(!glob_matches("tool-*/bin/tool", "tool-1.2/x/bin/tool"));
        assert!(glob_matches("**/tool", "a/b/c/tool"));
        assert!(glob_matches("**/tool", "tool"));
        assert!(glob_matches("too?", "tool"));
        assert!(!glob_matches("*", "a/b"));
    }

    #[test]
    fn bare_and_compressed_binaries_are_taken_whole() {
        assert_eq!(extract_binary("tool", ELF, None, "tool").unwrap(), ELF);
        assert_eq!(
            extract_binary("tool-linux.gz", &gz(ELF), None, "tool").unwrap(),
            ELF
        );
        let err = extract_binary("tool", b"<html>", None, "tool").unwrap_err();
        assert!(err.to_string().contains("neither an ELF"), "{err}");
    }

    #[test]
    fn the_binary_is_found_by_name_or_path_in_archives() {
        let files: &[(&str, &[u8])] = &[
            ("tool-1.0/README.md", b"# tool"),
            ("tool-1.0/tool", ELF),
            ("tool-1.0/completions/tool.bash", b"complete"),
        ];
        let targz = gz(&tar(files));
        assert_eq!(
            extract_binary("tool.tar.gz", &targz, None, "tool").unwrap(),
            ELF
        );
        assert_eq!(
            extract_binary("tool.tar.gz", &targz, Some("*/tool"), "x").unwrap(),
            ELF
        );
        assert_eq!(
            extract_binary("tool.zip", &zip(files), None, "tool").unwrap(),
            ELF
        );
        assert_eq!(
            extract_binary("tool.tar", &tar(files), Some("**/tool"), "tool").unwrap(),
            ELF
        );

        let err = extract_binary("tool.tar.gz", &targz, None, "other").unwrap_err();
        assert!(err.to_string().contains("no file named"), "{err}");
        let twice = gz(&tar(&[("a/tool", ELF), ("b/tool", ELF)]));
        let err = extract_binary("tool.tar.gz", &twice, None, "tool").unwrap_err();
        assert!(err.to_string().contains("a/tool, b/tool"), "{err}");
    }
}
