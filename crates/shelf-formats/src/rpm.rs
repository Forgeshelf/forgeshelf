//! RPM package headers.
//!
//! An `.rpm` starts with a 96-byte lead, then the signature header (padded
//! to 8 bytes), then the main header, then the compressed payload. Both
//! headers share one layout: a 16-byte intro (magic, index length, data
//! length), an index of 16-byte entries (tag, type, offset, count) and a
//! data store. Everything a repository's `primary`, `filelists` and
//! `other` metadata need is in the main header, so the payload is never
//! read.

use serde::{Deserialize, Serialize};
use shelf_core::range::{LadderReader, RangeReader};

use crate::FormatError;

const LEAD_LEN: u64 = 96;
const LEAD_MAGIC: [u8; 4] = [0xED, 0xAB, 0xEE, 0xDB];
const HEADER_MAGIC: [u8; 4] = [0x8E, 0xAD, 0xE8, 0x01];
const INTRO_LEN: u64 = 16;
const ENTRY_LEN: u64 = 16;
/// Index entries allowed in one header; real ones have a few hundred.
const MAX_ENTRIES: u64 = 100_000;
/// Total size of the file paths of a package once directories and base
/// names are joined. The largest real packages list a few megabytes.
pub const MAX_FILE_LIST_BYTES: u64 = 64 * 1024 * 1024;

mod tag {
    pub const NAME: u32 = 1000;
    pub const VERSION: u32 = 1001;
    pub const RELEASE: u32 = 1002;
    pub const EPOCH: u32 = 1003;
    pub const SUMMARY: u32 = 1004;
    pub const DESCRIPTION: u32 = 1005;
    pub const BUILDTIME: u32 = 1006;
    pub const BUILDHOST: u32 = 1007;
    pub const SIZE: u32 = 1009;
    pub const VENDOR: u32 = 1011;
    pub const LICENSE: u32 = 1014;
    pub const PACKAGER: u32 = 1015;
    pub const GROUP: u32 = 1016;
    pub const URL: u32 = 1020;
    pub const ARCH: u32 = 1022;
    pub const OLDFILENAMES: u32 = 1027;
    pub const FILEMODES: u32 = 1030;
    pub const FILEFLAGS: u32 = 1037;
    pub const SOURCERPM: u32 = 1044;
    pub const ARCHIVESIZE: u32 = 1046;
    pub const PROVIDENAME: u32 = 1047;
    pub const REQUIREFLAGS: u32 = 1048;
    pub const REQUIRENAME: u32 = 1049;
    pub const REQUIREVERSION: u32 = 1050;
    pub const CONFLICTFLAGS: u32 = 1053;
    pub const CONFLICTNAME: u32 = 1054;
    pub const CONFLICTVERSION: u32 = 1055;
    pub const CHANGELOGTIME: u32 = 1080;
    pub const CHANGELOGNAME: u32 = 1081;
    pub const CHANGELOGTEXT: u32 = 1082;
    pub const OBSOLETENAME: u32 = 1090;
    pub const PROVIDEFLAGS: u32 = 1112;
    pub const PROVIDEVERSION: u32 = 1113;
    pub const OBSOLETEFLAGS: u32 = 1114;
    pub const OBSOLETEVERSION: u32 = 1115;
    pub const DIRINDEXES: u32 = 1116;
    pub const BASENAMES: u32 = 1117;
    pub const DIRNAMES: u32 = 1118;
    pub const LONGARCHIVESIZE: u32 = 271;
    pub const LONGSIZE: u32 = 5009;
    pub const RECOMMENDNAME: u32 = 5046;
    pub const RECOMMENDVERSION: u32 = 5047;
    pub const RECOMMENDFLAGS: u32 = 5048;
    pub const SUGGESTNAME: u32 = 5049;
    pub const SUGGESTVERSION: u32 = 5050;
    pub const SUGGESTFLAGS: u32 = 5051;
    pub const SUPPLEMENTNAME: u32 = 5052;
    pub const SUPPLEMENTVERSION: u32 = 5053;
    pub const SUPPLEMENTFLAGS: u32 = 5054;
    pub const ENHANCENAME: u32 = 5055;
    pub const ENHANCEVERSION: u32 = 5056;
    pub const ENHANCEFLAGS: u32 = 5057;
}

/// `RPMSENSE_*` dependency flags.
pub mod sense {
    pub const LESS: u32 = 1 << 1;
    pub const GREATER: u32 = 1 << 2;
    pub const EQUAL: u32 = 1 << 3;
    pub const PREREQ: u32 = 1 << 6;
    pub const SCRIPT_PRE: u32 = 1 << 9;
    pub const SCRIPT_POST: u32 = 1 << 10;
    /// `rpmlib(...)` features: never listed in repository metadata.
    pub const RPMLIB: u32 = 1 << 24;
}

const FILE_GHOST: u32 = 1 << 6;
const MODE_TYPE: u16 = 0o170000;
const MODE_DIR: u16 = 0o040000;

/// What a repository needs from an RPM header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpmHeader {
    pub name: String,
    pub epoch: Option<u32>,
    pub version: String,
    pub release: String,
    pub arch: String,
    pub summary: String,
    pub description: String,
    pub url: Option<String>,
    pub license: Option<String>,
    pub group: Option<String>,
    pub vendor: Option<String>,
    pub packager: Option<String>,
    pub build_host: Option<String>,
    pub build_time: Option<u64>,
    pub source_rpm: Option<String>,
    /// Installed size, in bytes.
    pub installed_size: Option<u64>,
    /// Uncompressed payload size, in bytes.
    pub archive_size: Option<u64>,
    /// Byte range of the main header in the file (`rpm:header-range`).
    pub header_start: u64,
    pub header_end: u64,
    pub provides: Vec<Dependency>,
    pub requires: Vec<Dependency>,
    pub conflicts: Vec<Dependency>,
    pub obsoletes: Vec<Dependency>,
    pub recommends: Vec<Dependency>,
    pub suggests: Vec<Dependency>,
    pub supplements: Vec<Dependency>,
    pub enhances: Vec<Dependency>,
    pub files: Vec<RpmFile>,
    /// Newest first, as stored.
    pub changelog: Vec<ChangelogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependency {
    pub name: String,
    /// `RPMSENSE_*` bits, see [`sense`].
    pub flags: u32,
    /// `[epoch:]version[-release]`, empty when unversioned.
    pub version: String,
}

impl Dependency {
    /// Repository metadata comparison: `EQ`, `LT`, `LE`, `GT`, `GE`.
    pub fn comparison(&self) -> Option<&'static str> {
        let less = self.flags & sense::LESS != 0;
        let greater = self.flags & sense::GREATER != 0;
        let equal = self.flags & sense::EQUAL != 0;
        match (less, greater, equal) {
            (false, false, true) => Some("EQ"),
            (true, false, false) => Some("LT"),
            (true, false, true) => Some("LE"),
            (false, true, false) => Some("GT"),
            (false, true, true) => Some("GE"),
            _ => None,
        }
    }

    /// Needed before the package's own scripts run (`pre="1"`).
    pub fn is_prereq(&self) -> bool {
        self.flags & (sense::PREREQ | sense::SCRIPT_PRE | sense::SCRIPT_POST) != 0
    }

    pub fn is_rpmlib(&self) -> bool {
        self.flags & sense::RPMLIB != 0 || self.name.starts_with("rpmlib(")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileKind {
    File,
    Dir,
    /// Owned by the package but not shipped in it (`%ghost`).
    Ghost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpmFile {
    pub path: String,
    pub kind: FileKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangelogEntry {
    pub author: String,
    pub time: u64,
    pub text: String,
}

/// Reads the main header of an `.rpm`.
pub async fn read_header<R: RangeReader + ?Sized>(
    reader: &mut LadderReader<R>,
) -> Result<RpmHeader, FormatError> {
    // Magic first: a short file that is not an rpm is invalid, not truncated.
    if reader.read(0, 4).await? != LEAD_MAGIC {
        return Err(FormatError::invalid("not an rpm package"));
    }
    let lead = reader.read(0, LEAD_LEN).await?;
    if lead[4] != 3 {
        return Err(FormatError::Unsupported(format!(
            "rpm lead version {}",
            lead[4]
        )));
    }

    let signature_len = header_len(reader.read(LEAD_LEN, INTRO_LEN).await?)?;
    let header_start = (LEAD_LEN + signature_len).next_multiple_of(8);
    let header_len = header_len(reader.read(header_start, INTRO_LEN).await?)?;
    let bytes = reader.read(header_start, header_len).await?;
    let header = Header::parse(bytes);
    from_header(&header, header_start, header_start + header_len)
}

/// Total length of a header from its intro, after checking the magic.
fn header_len(intro: &[u8]) -> Result<u64, FormatError> {
    if intro[..4] != HEADER_MAGIC {
        return Err(FormatError::invalid("bad rpm header magic"));
    }
    let entries = u64::from(be32(&intro[8..12]));
    let store = u64::from(be32(&intro[12..16]));
    if entries > MAX_ENTRIES {
        return Err(FormatError::invalid("rpm header index too large"));
    }
    Ok(INTRO_LEN + entries * ENTRY_LEN + store)
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// A parsed header: its index and data store.
struct Header<'a> {
    entries: Vec<Entry>,
    store: &'a [u8],
}

#[derive(Clone, Copy)]
struct Entry {
    tag: u32,
    kind: u32,
    offset: usize,
    count: usize,
}

mod kind {
    pub const CHAR: u32 = 1;
    pub const INT8: u32 = 2;
    pub const INT16: u32 = 3;
    pub const INT32: u32 = 4;
    pub const INT64: u32 = 5;
    pub const STRING: u32 = 6;
    pub const BIN: u32 = 7;
    pub const STRING_ARRAY: u32 = 8;
    pub const I18NSTRING: u32 = 9;
}

impl<'a> Header<'a> {
    /// `bytes`: a whole header, whose length [`header_len`] checked.
    fn parse(bytes: &'a [u8]) -> Self {
        let count = be32(&bytes[8..12]) as usize;
        let index_end = INTRO_LEN as usize + count * ENTRY_LEN as usize;
        let (index, _) = bytes[INTRO_LEN as usize..index_end].as_chunks::<16>();
        let entries = index
            .iter()
            .map(|e| Entry {
                tag: be32(&e[0..4]),
                kind: be32(&e[4..8]),
                offset: be32(&e[8..12]) as usize,
                count: be32(&e[12..16]) as usize,
            })
            .collect();
        Self {
            entries,
            store: &bytes[index_end..],
        }
    }

    fn entry(&self, tag: u32) -> Option<Entry> {
        self.entries.iter().copied().find(|e| e.tag == tag)
    }

    fn data(&self, entry: Entry) -> Result<&'a [u8], FormatError> {
        self.store
            .get(entry.offset..)
            .ok_or_else(|| FormatError::invalid(format!("tag {} out of the header", entry.tag)))
    }

    /// The strings of a STRING, STRING_ARRAY or I18NSTRING tag. A missing
    /// tag gives none.
    fn strings(&self, tag: u32) -> Result<Vec<String>, FormatError> {
        let Some(entry) = self.entry(tag) else {
            return Ok(Vec::new());
        };
        let count = match entry.kind {
            kind::STRING => 1,
            kind::STRING_ARRAY | kind::I18NSTRING => entry.count,
            other => {
                return Err(FormatError::invalid(format!(
                    "tag {tag}: type {other} is not a string"
                )));
            }
        };
        let mut data = self.data(entry)?;
        let mut out = Vec::with_capacity(count.min(data.len()));
        for _ in 0..count {
            let end = data
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| FormatError::invalid(format!("tag {tag}: unterminated string")))?;
            // Old packages may carry Latin-1 text: keep what can be read.
            out.push(String::from_utf8_lossy(&data[..end]).into_owned());
            data = &data[end + 1..];
        }
        Ok(out)
    }

    /// First string (the C locale for I18NSTRING).
    fn string(&self, tag: u32) -> Result<Option<String>, FormatError> {
        Ok(self.strings(tag)?.into_iter().next())
    }

    fn required(&self, tag: u32, name: &'static str) -> Result<String, FormatError> {
        self.string(tag)?
            .filter(|s| !s.is_empty())
            .ok_or(FormatError::MissingField(name))
    }

    /// The integers of an INT8/16/32/64 (or CHAR) tag, widened.
    fn ints(&self, tag: u32) -> Result<Vec<u64>, FormatError> {
        let Some(entry) = self.entry(tag) else {
            return Ok(Vec::new());
        };
        let width = match entry.kind {
            kind::CHAR | kind::INT8 | kind::BIN => 1,
            kind::INT16 => 2,
            kind::INT32 => 4,
            kind::INT64 => 8,
            other => {
                return Err(FormatError::invalid(format!(
                    "tag {tag}: type {other} is not an integer"
                )));
            }
        };
        let data = self.data(entry)?;
        let len = entry
            .count
            .checked_mul(width)
            .filter(|&len| len <= data.len())
            .ok_or_else(|| FormatError::invalid(format!("tag {tag} out of the header")))?;
        Ok(data[..len]
            .chunks_exact(width)
            .map(|c| c.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b)))
            .collect())
    }

    fn int(&self, tag: u32) -> Result<Option<u64>, FormatError> {
        Ok(self.ints(tag)?.first().copied())
    }

    fn dependencies(
        &self,
        names: u32,
        flags: u32,
        versions: u32,
    ) -> Result<Vec<Dependency>, FormatError> {
        let names = self.strings(names)?;
        let flags = self.ints(flags)?;
        let versions = self.strings(versions)?;
        if flags.len() > names.len() || versions.len() > names.len() {
            return Err(FormatError::invalid(
                "dependency arrays of different lengths",
            ));
        }
        Ok(names
            .into_iter()
            .enumerate()
            .map(|(i, name)| Dependency {
                name,
                flags: flags.get(i).map_or(0, |&f| f as u32),
                version: versions.get(i).cloned().unwrap_or_default(),
            })
            .collect())
    }

    fn files(&self) -> Result<Vec<RpmFile>, FormatError> {
        let paths = {
            let basenames = self.strings(tag::BASENAMES)?;
            if basenames.is_empty() {
                self.strings(tag::OLDFILENAMES)?
            } else {
                let dirs = self.strings(tag::DIRNAMES)?;
                let indexes = self.ints(tag::DIRINDEXES)?;
                if indexes.len() != basenames.len() {
                    return Err(FormatError::invalid("file arrays of different lengths"));
                }
                // Each path repeats its directory: a long DIRNAMES entry shared
                // by many BASENAMES would expand far beyond the header size.
                // Add up the expanded size before building anything.
                let mut total: u64 = 0;
                for (base, &dir) in basenames.iter().zip(&indexes) {
                    let dir = dirs
                        .get(dir as usize)
                        .ok_or_else(|| FormatError::invalid("file directory index out of range"))?;
                    total += (dir.len() + base.len()) as u64;
                    if total > MAX_FILE_LIST_BYTES {
                        return Err(FormatError::TooLarge {
                            limit: MAX_FILE_LIST_BYTES,
                        });
                    }
                }
                basenames
                    .into_iter()
                    .zip(indexes)
                    .map(|(base, dir)| {
                        let dir = dirs.get(dir as usize).ok_or_else(|| {
                            FormatError::invalid("file directory index out of range")
                        })?;
                        Ok(format!("{dir}{base}"))
                    })
                    .collect::<Result<Vec<_>, FormatError>>()?
            }
        };
        let modes = self.ints(tag::FILEMODES)?;
        let flags = self.ints(tag::FILEFLAGS)?;
        Ok(paths
            .into_iter()
            .enumerate()
            .map(|(i, path)| {
                let ghost = flags.get(i).is_some_and(|&f| f as u32 & FILE_GHOST != 0);
                let dir = modes
                    .get(i)
                    .is_some_and(|&m| m as u16 & MODE_TYPE == MODE_DIR);
                let kind = if ghost {
                    FileKind::Ghost
                } else if dir {
                    FileKind::Dir
                } else {
                    FileKind::File
                };
                RpmFile { path, kind }
            })
            .collect())
    }

    fn changelog(&self) -> Result<Vec<ChangelogEntry>, FormatError> {
        let times = self.ints(tag::CHANGELOGTIME)?;
        let names = self.strings(tag::CHANGELOGNAME)?;
        let texts = self.strings(tag::CHANGELOGTEXT)?;
        if names.len() != times.len() || texts.len() != times.len() {
            return Err(FormatError::invalid(
                "changelog arrays of different lengths",
            ));
        }
        Ok(times
            .into_iter()
            .zip(names)
            .zip(texts)
            .map(|((time, author), text)| ChangelogEntry { author, time, text })
            .collect())
    }
}

/// Name, version, release and arch end up in paths and metadata: plain
/// tokens only (version and release cannot hold `-`, the EVR separator).
fn token(value: String, field: &'static str, allow_dash: bool) -> Result<String, FormatError> {
    let ok = value
        .chars()
        .all(|c| c.is_ascii_graphic() && c != '/' && (allow_dash || c != '-'));
    if ok {
        Ok(value)
    } else {
        Err(FormatError::invalid(format!("invalid {field} {value:?}")))
    }
}

fn from_header(header: &Header<'_>, start: u64, end: u64) -> Result<RpmHeader, FormatError> {
    let size = |long, short| -> Result<Option<u64>, FormatError> {
        Ok(header.int(long)?.or(header.int(short)?))
    };
    let epoch = header
        .int(tag::EPOCH)?
        .map(|e| u32::try_from(e).map_err(|_| FormatError::invalid("invalid Epoch")))
        .transpose()?;
    Ok(RpmHeader {
        name: token(header.required(tag::NAME, "Name")?, "Name", true)?,
        epoch,
        version: token(header.required(tag::VERSION, "Version")?, "Version", false)?,
        release: token(header.required(tag::RELEASE, "Release")?, "Release", false)?,
        arch: token(header.required(tag::ARCH, "Arch")?, "Arch", true)?,
        summary: header.string(tag::SUMMARY)?.unwrap_or_default(),
        description: header.string(tag::DESCRIPTION)?.unwrap_or_default(),
        url: header.string(tag::URL)?,
        license: header.string(tag::LICENSE)?,
        group: header.string(tag::GROUP)?,
        vendor: header.string(tag::VENDOR)?,
        packager: header.string(tag::PACKAGER)?,
        build_host: header.string(tag::BUILDHOST)?,
        build_time: header.int(tag::BUILDTIME)?,
        source_rpm: header.string(tag::SOURCERPM)?,
        installed_size: size(tag::LONGSIZE, tag::SIZE)?,
        archive_size: size(tag::LONGARCHIVESIZE, tag::ARCHIVESIZE)?,
        header_start: start,
        header_end: end,
        provides: header.dependencies(tag::PROVIDENAME, tag::PROVIDEFLAGS, tag::PROVIDEVERSION)?,
        requires: header.dependencies(tag::REQUIRENAME, tag::REQUIREFLAGS, tag::REQUIREVERSION)?,
        conflicts: header.dependencies(
            tag::CONFLICTNAME,
            tag::CONFLICTFLAGS,
            tag::CONFLICTVERSION,
        )?,
        obsoletes: header.dependencies(
            tag::OBSOLETENAME,
            tag::OBSOLETEFLAGS,
            tag::OBSOLETEVERSION,
        )?,
        recommends: header.dependencies(
            tag::RECOMMENDNAME,
            tag::RECOMMENDFLAGS,
            tag::RECOMMENDVERSION,
        )?,
        suggests: header.dependencies(tag::SUGGESTNAME, tag::SUGGESTFLAGS, tag::SUGGESTVERSION)?,
        supplements: header.dependencies(
            tag::SUPPLEMENTNAME,
            tag::SUPPLEMENTFLAGS,
            tag::SUPPLEMENTVERSION,
        )?,
        enhances: header.dependencies(tag::ENHANCENAME, tag::ENHANCEFLAGS, tag::ENHANCEVERSION)?,
        files: header.files()?,
        changelog: header.changelog()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dep(flags: u32) -> Dependency {
        Dependency {
            name: "libc.so.6".into(),
            flags,
            version: "2.34".into(),
        }
    }

    #[test]
    fn comparisons_follow_the_sense_bits() {
        assert_eq!(dep(sense::EQUAL).comparison(), Some("EQ"));
        assert_eq!(dep(sense::LESS).comparison(), Some("LT"));
        assert_eq!(dep(sense::LESS | sense::EQUAL).comparison(), Some("LE"));
        assert_eq!(dep(sense::GREATER).comparison(), Some("GT"));
        assert_eq!(dep(sense::GREATER | sense::EQUAL).comparison(), Some("GE"));
        assert_eq!(dep(0).comparison(), None);
    }

    #[test]
    fn prereq_and_rpmlib_are_detected() {
        assert!(dep(sense::SCRIPT_POST).is_prereq());
        assert!(!dep(sense::EQUAL).is_prereq());
        assert!(dep(sense::RPMLIB).is_rpmlib());
        let feature = Dependency {
            name: "rpmlib(PayloadIsZstd)".into(),
            flags: 0,
            version: String::new(),
        };
        assert!(feature.is_rpmlib());
    }
}
