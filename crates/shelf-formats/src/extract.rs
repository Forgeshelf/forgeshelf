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

/// Most bytes an asset decompresses to: beyond, it is a bomb.
pub const MAX_DECOMPRESSED_SIZE: u64 = 2 * MAX_BINARY_SIZE;
/// Largest file taken besides the binary (licence, configuration, man
/// page, completion).
pub const MAX_EXTRA_SIZE: u64 = 64 << 20;
/// Most entries read from an archive.
pub const MAX_ENTRIES: usize = 100_000;

/// Set to stop an extraction in progress (a build that took too long).
pub type Cancel = std::sync::Arc<std::sync::atomic::AtomicBool>;

/// Fails once more than `limit` bytes went through, or once cancelled.
struct Bounded<R> {
    inner: R,
    read: u64,
    limit: u64,
    cancel: Option<Cancel>,
}

impl<R: Read> Read for Bounded<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self
            .cancel
            .as_ref()
            .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
        {
            return Err(std::io::Error::other("cancelled"));
        }
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        if self.read > self.limit {
            return Err(std::io::Error::other(format!(
                "decompresses to more than {} bytes",
                self.limit
            )));
        }
        Ok(n)
    }
}

/// Every frame of a zstd stream, one after the other: the decoder reads
/// one, and a binary split in several would be cut short.
struct ZstdFrames<'a> {
    current: Option<ruzstd::decoding::StreamingDecoder<&'a [u8], ruzstd::decoding::FrameDecoder>>,
}

impl<'a> ZstdFrames<'a> {
    fn new(data: &'a [u8]) -> Result<Self, FormatError> {
        Ok(Self {
            current: Some(
                ruzstd::decoding::StreamingDecoder::new(data)
                    .map_err(|e| FormatError::invalid(format!("zstd: {e}")))?,
            ),
        })
    }
}

impl Read for ZstdFrames<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while let Some(decoder) = &mut self.current {
            let n = decoder.read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            let rest = self.current.take().expect("just read").into_inner();
            if !rest.is_empty() {
                self.current = Some(
                    ruzstd::decoding::StreamingDecoder::new(rest)
                        .map_err(|e| std::io::Error::other(format!("zstd: {e}")))?,
                );
            }
        }
        Ok(0)
    }
}

fn decompress<'a>(
    kind: AssetKind,
    data: &'a [u8],
    limit: u64,
    cancel: Option<Cancel>,
) -> Result<Box<dyn Read + 'a>, FormatError> {
    let inner: Box<dyn Read + 'a> = match kind {
        // Every member: a binary split in several would be cut short.
        AssetKind::Gz | AssetKind::TarGz => Box::new(flate2::read::MultiGzDecoder::new(data)),
        AssetKind::Xz | AssetKind::TarXz => Box::new(lzma_rust2::XzReader::new(data, true)),
        AssetKind::Zst | AssetKind::TarZst => Box::new(ZstdFrames::new(data)?),
        AssetKind::Bare | AssetKind::Tar | AssetKind::Zip => Box::new(data),
    };
    Ok(Box::new(Bounded {
        inner,
        read: 0,
        limit,
        cancel,
    }))
}

/// Largest zip central directory read.
pub const MAX_ZIP_DIRECTORY: u64 = 64 << 20;

fn le(bytes: &[u8], at: usize, len: usize) -> Option<u64> {
    let slice = bytes.get(at..at + len)?;
    Some(slice.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b)))
}

/// Whether a zip's end records (every candidate, zip64 included) declare
/// more entries or a larger central directory than allowed, or cannot be
/// read: checked before the zip crate loads the directory, as it would
/// allocate for every declared entry.
fn zip_too_large(data: &[u8]) -> bool {
    let tail = data.len().saturating_sub(22 + 0xFFFF);
    let too_large =
        |entries: u64, size: u64| entries > MAX_ENTRIES as u64 || size > MAX_ZIP_DIRECTORY;
    data[tail..]
        .windows(4)
        .enumerate()
        .filter(|(_, w)| *w == b"PK\x05\x06")
        .map(|(i, _)| tail + i)
        .any(|eocd| {
            let fields = (
                le(data, eocd + 10, 2),
                le(data, eocd + 12, 4),
                le(data, eocd + 16, 4),
            );
            let (Some(entries), Some(size), Some(offset)) = fields else {
                return false;
            };
            // The zip crate turns to the zip64 records when any field is
            // at its maximum.
            if entries != 0xFFFF && size != 0xFFFF_FFFF && offset != 0xFFFF_FFFF {
                return too_large(entries, size);
            }
            let zip64 = || -> Option<(u64, u64)> {
                let locator = eocd.checked_sub(20)?;
                if data.get(locator..locator + 4)? != b"PK\x06\x07" {
                    return None;
                }
                let at = usize::try_from(le(data, locator + 8, 8)?).ok()?;
                if data.get(at..at + 4)? != b"PK\x06\x06" {
                    return None;
                }
                Some((le(data, at + 32, 8)?, le(data, at + 40, 8)?))
            };
            // Unreadable zip64 records: the crate would search for them.
            zip64().is_none_or(|(entries, size)| too_large(entries, size))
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
                "several files {what} in the archive ({}…): make the path stricter",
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
    Ok(extract_files(asset_name, data, binary_path, binary_name, &[])?.0)
}

/// The binary, as [`extract_binary`] finds it, and one file per pattern of
/// `extras` (each must match exactly one regular file of the archive).
pub fn extract_files(
    asset_name: &str,
    data: &[u8],
    binary_path: Option<&str>,
    binary_name: &str,
    extras: &[&str],
) -> Result<(Vec<u8>, Vec<Vec<u8>>), FormatError> {
    extract_bounded(
        asset_name,
        data,
        binary_path,
        binary_name,
        extras,
        MAX_DECOMPRESSED_SIZE,
        None,
    )
}

/// [`extract_files`], stopping early once `cancel` is set.
pub fn extract_files_cancellable(
    asset_name: &str,
    data: &[u8],
    binary_path: Option<&str>,
    binary_name: &str,
    extras: &[&str],
    cancel: Cancel,
) -> Result<(Vec<u8>, Vec<Vec<u8>>), FormatError> {
    extract_bounded(
        asset_name,
        data,
        binary_path,
        binary_name,
        extras,
        MAX_DECOMPRESSED_SIZE,
        Some(cancel),
    )
}

fn extract_bounded(
    asset_name: &str,
    data: &[u8],
    binary_path: Option<&str>,
    binary_name: &str,
    extras: &[&str],
    limit: u64,
    cancel: Option<Cancel>,
) -> Result<(Vec<u8>, Vec<Vec<u8>>), FormatError> {
    let kind = AssetKind::of(asset_name);
    let mut pickers: Vec<Picker> = std::iter::once(Picker {
        pattern: binary_path,
        name: binary_name,
        found: Vec::new(),
        bytes: None,
    })
    .chain(extras.iter().map(|p| Picker {
        pattern: Some(p),
        name: "",
        found: Vec::new(),
        bytes: None,
    }))
    .collect();
    let too_many = || {
        FormatError::invalid(format!(
            "{asset_name}: more than {MAX_ENTRIES} entries in the archive"
        ))
    };
    // Hands an archive entry to every picker that wants it; a second match
    // for one of them settles it, so reading stops there.
    let mut offer = |path: String,
                     read: &mut dyn FnMut() -> Result<Vec<u8>, FormatError>|
     -> Result<(), FormatError> {
        let mut bytes: Option<Vec<u8>> = None;
        for picker in pickers.iter_mut().filter(|p| p.wants(&path)) {
            if picker.found.is_empty() {
                if bytes.is_none() {
                    bytes = Some(read()?);
                }
                picker.bytes = bytes.clone();
            }
            picker.found.push(path.clone());
            if picker.found.len() > 1 {
                let picker = std::mem::replace(
                    picker,
                    Picker {
                        pattern: None,
                        name: "",
                        found: Vec::new(),
                        bytes: None,
                    },
                );
                return Err(picker.finish().unwrap_err());
            }
        }
        Ok(())
    };
    let mut files = if !kind.is_archive() {
        if !extras.is_empty() {
            return Err(FormatError::invalid(format!(
                "{asset_name}: files can only be taken from an archive"
            )));
        }
        vec![read_limited(
            decompress(kind, data, limit, cancel.clone())?,
            asset_name,
        )?]
    } else {
        if kind == AssetKind::Zip {
            if zip_too_large(data) {
                return Err(too_many());
            }
            let unpacked = std::cell::Cell::new(0u64);
            let mut zip = zip::ZipArchive::new(Cursor::new(data))
                .map_err(|e| FormatError::invalid(format!("{asset_name}: {e}")))?;
            if zip.len() > MAX_ENTRIES {
                return Err(too_many());
            }
            for i in 0..zip.len() {
                let mut file = zip
                    .by_index(i)
                    .map_err(|e| FormatError::invalid(format!("{asset_name}: {e}")))?;
                let Some(path) = file.enclosed_name() else {
                    continue;
                };
                let path = path.to_string_lossy().replace('\\', "/");
                if !file.is_file() || file.is_symlink() {
                    continue;
                }
                let size = file.size();
                let what = path.clone();
                let cancel = cancel.clone();
                offer(path, &mut || {
                    // Only the entries a picker wants are read, so only
                    // they must fit, together within the limit.
                    if size > MAX_BINARY_SIZE || unpacked.get() + size > limit {
                        return Err(FormatError::TooLarge {
                            limit: MAX_BINARY_SIZE.min(limit),
                        });
                    }
                    unpacked.set(unpacked.get() + size);
                    if cancel
                        .as_ref()
                        .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
                    {
                        return Err(FormatError::invalid("cancelled"));
                    }
                    read_limited(&mut file, &what)
                })?;
            }
        } else {
            let mut archive = tar::Archive::new(decompress(kind, data, limit, cancel.clone())?);
            for (n, entry) in archive.entries().map_err(bad(asset_name))?.enumerate() {
                if n >= MAX_ENTRIES {
                    return Err(too_many());
                }
                let mut entry = entry.map_err(bad(asset_name))?;
                if !entry.header().entry_type().is_file() {
                    continue;
                }
                let path = entry
                    .path()
                    .map_err(bad(asset_name))?
                    .to_string_lossy()
                    .into_owned();
                let what = path.clone();
                offer(path, &mut || {
                    let size = entry.header().size().map_err(bad(&what))?;
                    let bytes = read_limited(&mut entry, &what)?;
                    // The archive ended inside this entry.
                    if bytes.len() as u64 != size {
                        return Err(FormatError::invalid(format!(
                            "{what}: truncated in the archive"
                        )));
                    }
                    Ok(bytes)
                })?;
            }
        }
        pickers
            .into_iter()
            .map(Picker::finish)
            .collect::<Result<Vec<_>, _>>()?
    };
    let binary = files.remove(0);
    if let Some(big) = files.iter().position(|f| f.len() as u64 > MAX_EXTRA_SIZE) {
        return Err(FormatError::invalid(format!(
            "{}: larger than {MAX_EXTRA_SIZE} bytes, too large for a configuration, licence or documentation file",
            extras[big]
        )));
    }
    if !executable(&binary) {
        return Err(FormatError::invalid(format!(
            "{asset_name}: the binary is neither an ELF file nor a script"
        )));
    }
    Ok((binary, files))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_extensions_a_checksum_stem_drops_are_those_extraction_reads() {
        for ext in shelf_core::recipe::ARCHIVE_EXTENSIONS {
            assert_ne!(
                super::AssetKind::of(&format!("tool{ext}")),
                super::AssetKind::Bare,
                "{ext}"
            );
        }
    }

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

        // A binary gzipped in two members comes out whole.
        let mut two = gz(&ELF[..4]);
        two.extend(gz(&ELF[4..]));
        assert_eq!(extract_binary("tool.gz", &two, None, "tool").unwrap(), ELF);
    }

    #[test]
    fn archives_full_of_matches_stop_at_the_second() {
        let files: Vec<(String, &[u8])> = (0..1000).map(|i| (format!("d{i}/tool"), ELF)).collect();
        let refs: Vec<(&str, &[u8])> = files.iter().map(|(p, d)| (p.as_str(), *d)).collect();
        let err = extract_binary("tool.tar.gz", &gz(&tar(&refs)), None, "tool").unwrap_err();
        assert!(err.to_string().contains("d0/tool, d1/tool…"), "{err}");
    }

    #[test]
    fn zips_declaring_too_many_entries_are_refused_before_loading() {
        let files: &[(&str, &[u8])] = &[("tool", ELF)];
        let mut z = zip(files);
        assert!(!zip_too_large(&z));
        // Claim 20 million entries in the end record.
        let eocd = z.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
        z[eocd + 10..eocd + 12].copy_from_slice(&0xFFFEu16.to_le_bytes());
        z[eocd + 12..eocd + 16].copy_from_slice(&(100u32 << 20).to_le_bytes());
        let err = extract_binary("tool.zip", &z, None, "tool").unwrap_err();
        assert!(err.to_string().contains("entries"), "{err}");
    }

    #[test]
    fn zip64_markers_and_earlier_records_are_checked_too() {
        let z = zip(&[("tool", ELF)]);
        let eocd = z.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
        // Central directory offset at its maximum: the crate reads zip64
        // records, which are missing here.
        let mut offset = z.clone();
        offset[eocd + 16..eocd + 20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(zip_too_large(&offset));
        // A huge record before the real one.
        let mut earlier = z[..eocd].to_vec();
        let mut fake = z[eocd..eocd + 22].to_vec();
        fake[12..16].copy_from_slice(&(100u32 << 20).to_le_bytes());
        earlier.extend(&fake);
        earlier.extend(&z[eocd..]);
        assert!(zip_too_large(&earlier));
    }

    /// A zip entry declaring fewer bytes than it holds.
    fn lying_zip(declared: u32, data: &[u8]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file("tool", options).unwrap();
        writer.write_all(data).unwrap();
        let mut bytes = writer.finish().unwrap().into_inner();
        for (signature, at) in [(b"PK\x03\x04", 22), (b"PK\x01\x02", 24)] {
            let start = bytes.windows(4).position(|w| w == signature).unwrap();
            bytes[start + at..start + at + 4].copy_from_slice(&declared.to_le_bytes());
        }
        bytes
    }

    /// The declared sizes counted against the limit are the real ones:
    /// the zip reader refuses an entry holding more.
    #[test]
    fn zip_entries_hold_no_more_than_they_declare() {
        let mut big = ELF.to_vec();
        big.resize(4 << 20, 0);
        let err = extract_bounded(
            "tool.zip",
            &lying_zip(64, &big),
            None,
            "tool",
            &[],
            1 << 20,
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains("declared"), "{err}");
    }

    #[test]
    fn truncated_entries_are_refused() {
        let mut cut = tar(&[("tool", ELF)]);
        cut.truncate(512 + 4);
        let err = extract_binary("tool.tar", &cut, None, "tool").unwrap_err();
        assert!(err.to_string().contains("truncated"), "{err}");
    }

    #[test]
    fn a_cancelled_extraction_stops() {
        let cancel = Cancel::default();
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let err =
            extract_files_cancellable("tool.gz", &gz(ELF), None, "tool", &[], cancel).unwrap_err();
        assert!(err.to_string().contains("cancelled"), "{err}");
    }

    #[test]
    fn bombs_stop_at_the_decompression_limit() {
        // An entry announcing 64 MiB of zeros, skipped while looking for
        // the binary: reading it still counts.
        let mut header = tar::Header::new_gnu();
        header.set_path("junk").unwrap();
        header.set_size(64 << 20);
        header.set_cksum();
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(header.as_bytes()).unwrap();
        let chunk = vec![0u8; 1 << 20];
        for _ in 0..64 {
            enc.write_all(&chunk).unwrap();
        }
        let bomb = enc.finish().unwrap();
        let err =
            extract_bounded("tool.tar.gz", &bomb, None, "tool", &[], 8 << 20, None).unwrap_err();
        assert!(
            err.to_string().contains("decompresses to more than"),
            "{err}"
        );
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

    #[test]
    fn extra_files_come_from_the_same_archive() {
        let files: &[(&str, &[u8])] = &[
            ("tool-1.0/tool", ELF),
            ("tool-1.0/LICENSE", b"MIT"),
            ("tool-1.0/config.toml", b"port = 1"),
        ];
        let (binary, extras) = extract_files(
            "tool.tar.gz",
            &gz(&tar(files)),
            None,
            "tool",
            &["*/LICENSE", "**/config.toml"],
        )
        .unwrap();
        assert_eq!(binary, ELF);
        assert_eq!(extras, [b"MIT".to_vec(), b"port = 1".to_vec()]);
        let (_, extras) =
            extract_files("tool.zip", &zip(files), None, "tool", &["*/LICENSE"]).unwrap();
        assert_eq!(extras, [b"MIT".to_vec()]);

        let err =
            extract_files("tool.tar.gz", &gz(&tar(files)), None, "tool", &["README*"]).unwrap_err();
        assert!(err.to_string().contains("no file matching"), "{err}");
        let err = extract_files("tool", ELF, None, "tool", &["LICENSE"]).unwrap_err();
        assert!(
            err.to_string().contains("only be taken from an archive"),
            "{err}"
        );
    }
}
