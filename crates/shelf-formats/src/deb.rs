//! Debian package (`.deb`) headers.
//!
//! A `.deb` is an `ar` archive: `debian-binary`, then `control.tar[.gz|.xz|
//! .zst]`, then `data.tar.*`. The control member comes before the payload
//! and is small, so reading the first few kilobytes of the file is enough
//! to get the `control` file that apt indexes.

use std::io::Read;

use serde::{Deserialize, Serialize};
use shelf_core::range::{LadderReader, RangeReader};

use crate::FormatError;

const AR_MAGIC: &[u8] = b"!<arch>\n";
const AR_HEADER_LEN: u64 = 60;
/// Members allowed before `control.tar.*`: `debian-binary`, plus a few
/// vendor members some tools insert.
const MAX_MEMBERS_BEFORE_CONTROL: usize = 8;
/// Decompressed `control.tar` limit. Real ones are a few kilobytes, up to
/// a few megabytes when `md5sums` lists many files.
pub const MAX_CONTROL_TAR: u64 = 32 * 1024 * 1024;

/// The fields of a package's `control` file, in their original order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebControl {
    /// `(name, value)`. Multi-line values keep their continuation lines
    /// as written (each starting with a space), joined with `\n`.
    pub fields: Vec<(String, String)>,
}

impl DebControl {
    /// A field's value; names are case-insensitive.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn package(&self) -> &str {
        self.get("Package").expect("validated on parse")
    }

    pub fn version(&self) -> &str {
        self.get("Version").expect("validated on parse")
    }

    pub fn architecture(&self) -> &str {
        self.get("Architecture").expect("validated on parse")
    }

    /// Parses a `control` file (its first paragraph).
    pub fn parse(text: &str) -> Result<Self, FormatError> {
        // Valid control files are plain text; databases (PostgreSQL) cannot
        // store NUL characters either.
        if text.contains('\0') {
            return Err(FormatError::invalid("control contains a NUL character"));
        }
        let mut fields: Vec<(String, String)> = Vec::new();
        let mut names = std::collections::HashSet::new();
        for line in text.lines() {
            if line.trim().is_empty() {
                if fields.is_empty() {
                    continue;
                }
                break;
            }
            if line.starts_with([' ', '\t']) {
                let (_, value) = fields.last_mut().ok_or_else(|| {
                    FormatError::invalid("control starts with a continuation line")
                })?;
                value.push('\n');
                value.push_str(line.trim_end());
                continue;
            }
            if line.starts_with('#') {
                continue;
            }
            let (name, value) = line.split_once(':').ok_or_else(|| {
                FormatError::invalid(format!("control line without a field: {line:?}"))
            })?;
            if name.is_empty() || name.contains(char::is_whitespace) {
                return Err(FormatError::invalid(format!(
                    "invalid control field name {name:?}"
                )));
            }
            // apt reads the last occurrence, `get` the first: only one may
            // exist, or a second `Package:` would reach clients unchecked.
            if !names.insert(name.to_ascii_lowercase()) {
                return Err(FormatError::invalid(format!(
                    "duplicate control field {name:?}"
                )));
            }
            fields.push((name.to_owned(), value.trim().to_owned()));
        }

        let control = Self { fields };
        for required in ["Package", "Version", "Architecture"] {
            if control.get(required).is_none_or(str::is_empty) {
                return Err(FormatError::MissingField(required));
            }
        }
        // These end up in paths and in `Release`: one odd value must not
        // break the repository for every source.
        let checks: [(&str, FieldCheck); 3] = [
            ("Package", valid_package),
            ("Version", valid_version),
            ("Architecture", valid_architecture),
        ];
        for (name, valid) in checks {
            let value = control.get(name).unwrap_or_default();
            if !valid(value) {
                return Err(FormatError::invalid(format!("invalid {name} {value:?}")));
            }
        }
        Ok(control)
    }
}

type FieldCheck = fn(&str) -> bool;

fn lower_alnum(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit()
}

/// Debian policy: lower-case letters, digits, `+ - .`, two characters at
/// least, starting with a letter or digit.
fn valid_package(v: &str) -> bool {
    v.len() >= 2
        && v.starts_with(lower_alnum)
        && v.chars()
            .all(|c| lower_alnum(c) || matches!(c, '+' | '-' | '.'))
}

/// `[epoch:]upstream[-revision]`, starting with a digit.
fn valid_version(v: &str) -> bool {
    v.starts_with(|c: char| c.is_ascii_digit())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '~' | '-' | ':'))
}

/// One architecture name, such as `amd64` or `musl-linux-arm64`.
fn valid_architecture(v: &str) -> bool {
    v.starts_with(lower_alnum) && v.chars().all(|c| lower_alnum(c) || c == '-')
}

/// Reads the `control` file of a `.deb`.
pub async fn read_control<R: RangeReader + ?Sized>(
    reader: &mut LadderReader<R>,
) -> Result<DebControl, FormatError> {
    if reader.read(0, AR_MAGIC.len() as u64).await? != AR_MAGIC {
        return Err(FormatError::invalid("not an ar archive"));
    }
    let mut offset = AR_MAGIC.len() as u64;

    for index in 0..=MAX_MEMBERS_BEFORE_CONTROL {
        let header = reader.read(offset, AR_HEADER_LEN).await?;
        let member = MemberHeader::parse(header)?;
        let data_offset = offset + AR_HEADER_LEN;

        if index == 0 {
            if member.name != "debian-binary" {
                return Err(FormatError::invalid("first member is not debian-binary"));
            }
            let version = reader.read(data_offset, member.size.min(16)).await?;
            if !version.starts_with(b"2.") {
                return Err(FormatError::Unsupported(format!(
                    "deb format version {:?}",
                    String::from_utf8_lossy(version).trim()
                )));
            }
        } else if let Some(compression) = member.name.strip_prefix("control.tar") {
            let compressed = reader.read(data_offset, member.size).await?.to_vec();
            let tar = decompress(compression, &compressed)?;
            let control = control_from_tar(&tar)?;
            return DebControl::parse(&control);
        } else if member.name.starts_with("data.tar") {
            return Err(FormatError::invalid("data.tar comes before control.tar"));
        }

        // Members are padded to an even offset.
        offset = data_offset + member.size + (member.size & 1);
    }
    Err(FormatError::invalid("no control.tar member"))
}

struct MemberHeader {
    name: String,
    size: u64,
}

impl MemberHeader {
    /// `name[16] mtime[12] uid[6] gid[6] mode[8] size[10] "`\n"`
    fn parse(header: &[u8]) -> Result<Self, FormatError> {
        if &header[58..60] != b"`\n" {
            return Err(FormatError::invalid("bad ar member header"));
        }
        let text = |range: std::ops::Range<usize>| {
            std::str::from_utf8(&header[range])
                .map(str::trim_end)
                .map_err(|_| FormatError::invalid("non-ASCII ar member header"))
        };
        // GNU ar terminates names with '/'.
        let name = text(0..16)?.trim_end_matches('/').to_owned();
        let size = text(48..58)?
            .parse()
            .map_err(|_| FormatError::invalid("bad ar member size"))?;
        Ok(Self { name, size })
    }
}

fn decompress(compression: &str, data: &[u8]) -> Result<Vec<u8>, FormatError> {
    match compression {
        "" => limited(data),
        ".gz" => limited(flate2::read::GzDecoder::new(data)),
        ".xz" => limited(lzma_rust2::XzReader::new(data, true)),
        ".zst" => limited(
            ruzstd::decoding::StreamingDecoder::new(data)
                .map_err(|e| FormatError::invalid(format!("control.tar.zst: {e}")))?,
        ),
        other => Err(FormatError::Unsupported(format!("control.tar{other}"))),
    }
}

/// Reads everything, up to [`MAX_CONTROL_TAR`].
fn limited(source: impl Read) -> Result<Vec<u8>, FormatError> {
    let mut out = Vec::new();
    source
        .take(MAX_CONTROL_TAR + 1)
        .read_to_end(&mut out)
        .map_err(|e| FormatError::invalid(format!("control.tar decompression: {e}")))?;
    if out.len() as u64 > MAX_CONTROL_TAR {
        return Err(FormatError::TooLarge {
            limit: MAX_CONTROL_TAR,
        });
    }
    Ok(out)
}

fn control_from_tar(tar: &[u8]) -> Result<String, FormatError> {
    let bad = |e: std::io::Error| FormatError::invalid(format!("control.tar: {e}"));
    let mut archive = tar::Archive::new(tar);
    for entry in archive.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        let path = entry.path().map_err(bad)?;
        let name = path.to_string_lossy();
        if name.trim_start_matches("./") == "control" {
            let mut text = String::new();
            entry
                .read_to_string(&mut text)
                .map_err(|_| FormatError::invalid("control is not UTF-8"))?;
            return Ok(text);
        }
    }
    Err(FormatError::invalid("control.tar has no control file"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_fields_keep_order_and_continuations() {
        let control = DebControl::parse(
            "Package: bat\nVersion: 0.25.0\nArchitecture: amd64\nDepends: libc6 (>= 2.34)\n\
             Description: cat clone\n with wings.\n .\n Second paragraph.\n\nPackage: ignored\n",
        )
        .unwrap();
        assert_eq!(control.package(), "bat");
        assert_eq!(control.version(), "0.25.0");
        assert_eq!(control.architecture(), "amd64");
        assert_eq!(control.get("depends"), Some("libc6 (>= 2.34)"));
        assert_eq!(
            control.get("Description"),
            Some("cat clone\n with wings.\n .\n Second paragraph.")
        );
        assert_eq!(control.fields.len(), 5);
    }

    #[test]
    fn required_fields_are_checked() {
        assert_eq!(
            DebControl::parse("Package: x\nVersion: 1\n"),
            Err(FormatError::MissingField("Architecture"))
        );
        assert_eq!(
            DebControl::parse("Package: x\nVersion:\nArchitecture: all\n"),
            Err(FormatError::MissingField("Version"))
        );
    }

    #[test]
    fn malformed_controls_are_rejected() {
        assert!(DebControl::parse("Package: a\0b\nVersion: 1\nArchitecture: all\n").is_err());
        for bad in [
            "Package: Tool\nVersion: 1\nArchitecture: amd64\n",
            "Package: tool\nVersion: 1 2\nArchitecture: amd64\n",
            "Package: tool\nVersion: 1\nArchitecture: amd64 arm64\n",
            "Package: tool\nVersion: 1\nArchitecture: ../amd64\n",
        ] {
            assert!(
                matches!(DebControl::parse(bad), Err(FormatError::Invalid(_))),
                "{bad}"
            );
        }
        // Real-world values pass.
        DebControl::parse(
            "Package: bat-musl\nVersion: 1:0.25.0~rc1+dfsg-2\nArchitecture: musl-linux-amd64\n",
        )
        .unwrap();
        assert!(DebControl::parse(" leading continuation\n").is_err());
        assert!(DebControl::parse("Package bat\n").is_err());
        assert!(DebControl::parse("Bad Name: x\n").is_err());
    }

    #[test]
    fn duplicate_fields_are_rejected() {
        for dup in [
            "Package: tool\nVersion: 1\nArchitecture: amd64\nPackage: ../evil\n",
            "Package: tool\nVersion: 1\nArchitecture: amd64\nversion: 1 2\n",
            "Package: tool\nVersion: 1\nArchitecture: amd64\nArchitecture: x y\n",
            "Package: tool\nVersion: 1\nArchitecture: amd64\nDepends: a\nDepends: b\n",
        ] {
            let err = DebControl::parse(dup).unwrap_err();
            assert!(err.to_string().contains("duplicate"), "{dup}: {err}");
        }
    }
}
