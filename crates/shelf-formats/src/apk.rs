//! Android packages (`.apk`), read through HTTP ranges from their end:
//! end of central directory → central directory → APK Signing Block (the
//! signer certificate, just before the central directory) →
//! `AndroidManifest.xml` (binary XML, usually deflated).
//!
//! A few requests of a few kilobytes each, whatever the size of the APK.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shelf_core::range::{RangeError, RangeReader};

use crate::FormatError;

const EOCD_SIG: u32 = 0x0605_4b50;
const CD_SIG: u32 = 0x0201_4b50;
const LOCAL_SIG: u32 = 0x0403_4b50;
const EOCD_LEN: u64 = 22;
const MAX_COMMENT: u64 = 0xffff;
const LOCAL_HEADER_LEN: u64 = 30;

/// Limits against hostile or broken files.
const MAX_CENTRAL_DIRECTORY: u64 = 8 * 1024 * 1024;
const MAX_SIGNING_BLOCK: u64 = 8 * 1024 * 1024;
const MAX_MANIFEST_COMPRESSED: u64 = 4 * 1024 * 1024;
const MAX_MANIFEST: u64 = 8 * 1024 * 1024;

const SIGNING_BLOCK_MAGIC: &[u8; 16] = b"APK Sig Block 42";
/// Signature schemes whose signer blocks share one layout (v2, v3, v3.1).
const SCHEME_IDS: [u32; 3] = [0x7109_871a, 0xf053_68c0, 0x1b93_ad61];

/// Attribute resource ids of the Android framework, used when an
/// obfuscated APK stripped the attribute names.
const ATTR_LABEL: u32 = 0x0101_0001;
const ATTR_ICON: u32 = 0x0101_0002;
const ATTR_NAME: u32 = 0x0101_0003;
const ATTR_MIN_SDK: u32 = 0x0101_020c;
const ATTR_VERSION_CODE: u32 = 0x0101_021b;
const ATTR_VERSION_NAME: u32 = 0x0101_021c;
const ATTR_TARGET_SDK: u32 = 0x0101_0270;
const ATTR_MAX_SDK: u32 = 0x0101_0271;

/// What F-Droid needs from an APK.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApkManifest {
    /// Application id, e.g. `org.fdroid.fdroid`.
    pub package_name: String,
    pub version_code: u64,
    pub version_name: Option<String>,
    pub min_sdk: Option<u32>,
    pub target_sdk: Option<u32>,
    pub max_sdk: Option<u32>,
    /// The application label, when the manifest holds it as text (most
    /// APKs point at a resource instead).
    pub label: Option<String>,
    /// Resource id of the launcher icon, when set.
    pub icon_resource: Option<u32>,
    pub permissions: Vec<String>,
    /// ABIs of the native libraries (`lib/<abi>/`); empty when none.
    pub native_code: Vec<String>,
    /// SHA-256 of the first signer's certificate (DER), as F-Droid shows
    /// it; None for APKs signed only with the v1 (JAR) scheme.
    pub signer_sha256: Option<String>,
    /// SHA-256 and size of the launcher icon served beside the APK: F-Droid
    /// clients refuse an index whose icon has no hash. None without a
    /// bitmap icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_size: Option<u64>,
}

impl ApkManifest {
    /// `arm64-v8a,armeabi-v7a`, or `all` without native code.
    pub fn arch(&self) -> String {
        if self.native_code.is_empty() {
            "all".to_owned()
        } else {
            self.native_code.join(",")
        }
    }

    /// The version name, else the version code.
    pub fn version(&self) -> String {
        self.version_name
            .clone()
            .unwrap_or_else(|| self.version_code.to_string())
    }
}

/// A file of the APK, from the central directory.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub method: u16,
    pub compressed_size: u64,
    pub size: u64,
    pub local_offset: u64,
}

/// The central directory of an APK, by entry name.
pub(crate) struct Archive {
    pub entries: BTreeMap<String, Entry>,
    pub central_directory_offset: u64,
}

async fn read_exact<R: RangeReader + ?Sized>(
    reader: &R,
    offset: u64,
    len: u64,
) -> Result<Vec<u8>, FormatError> {
    let bytes = reader.read_at(offset, len).await?;
    if (bytes.len() as u64) < len {
        return Err(RangeError::UnexpectedEof {
            size: offset + bytes.len() as u64,
        }
        .into());
    }
    Ok(bytes)
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, FormatError> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| FormatError::invalid("truncated structure"))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, FormatError> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| FormatError::invalid("truncated structure"))
}

fn u64_at(b: &[u8], at: usize) -> Result<u64, FormatError> {
    b.get(at..at + 8)
        .map(|s| u64::from_le_bytes(s.try_into().expect("8 bytes")))
        .ok_or_else(|| FormatError::invalid("truncated structure"))
}

/// Reads the central directory of a ZIP file of `size` bytes.
pub(crate) async fn read_archive<R: RangeReader + ?Sized>(
    reader: &R,
    size: u64,
) -> Result<Archive, FormatError> {
    if size < EOCD_LEN {
        return Err(FormatError::invalid("too small for a ZIP file"));
    }
    let tail_len = size.min(EOCD_LEN + MAX_COMMENT);
    let tail_start = size - tail_len;
    let tail = read_exact(reader, tail_start, tail_len).await?;
    // The last signature whose comment reaches exactly the end.
    let eocd = (0..=tail.len() - EOCD_LEN as usize)
        .rev()
        .find(|&i| {
            u32_at(&tail, i).ok() == Some(EOCD_SIG)
                && u16_at(&tail, i + 20)
                    .is_ok_and(|c| i + EOCD_LEN as usize + c as usize == tail.len())
        })
        .ok_or_else(|| FormatError::invalid("no end of central directory"))?;
    let entries = u16_at(&tail, eocd + 10)?;
    let cd_size = u64::from(u32_at(&tail, eocd + 12)?);
    let cd_offset = u64::from(u32_at(&tail, eocd + 16)?);
    if entries == 0xffff || cd_size == 0xffff_ffff || cd_offset == 0xffff_ffff {
        return Err(FormatError::Unsupported("ZIP64 archive".into()));
    }
    if cd_size > MAX_CENTRAL_DIRECTORY {
        return Err(FormatError::TooLarge {
            limit: MAX_CENTRAL_DIRECTORY,
        });
    }
    if cd_offset + cd_size > tail_start + eocd as u64 {
        return Err(FormatError::invalid(
            "central directory past its end record",
        ));
    }
    // Usually within the tail already read.
    let cd = if cd_offset >= tail_start {
        let start = (cd_offset - tail_start) as usize;
        tail[start..start + cd_size as usize].to_vec()
    } else {
        read_exact(reader, cd_offset, cd_size).await?
    };

    let mut map = BTreeMap::new();
    let mut at = 0usize;
    for _ in 0..entries {
        if u32_at(&cd, at)? != CD_SIG {
            return Err(FormatError::invalid("bad central directory entry"));
        }
        let name_len = usize::from(u16_at(&cd, at + 28)?);
        let extra_len = usize::from(u16_at(&cd, at + 30)?);
        let comment_len = usize::from(u16_at(&cd, at + 32)?);
        let name = cd
            .get(at + 46..at + 46 + name_len)
            .ok_or_else(|| FormatError::invalid("truncated entry name"))?;
        map.insert(
            String::from_utf8_lossy(name).into_owned(),
            Entry {
                method: u16_at(&cd, at + 10)?,
                compressed_size: u64::from(u32_at(&cd, at + 20)?),
                size: u64::from(u32_at(&cd, at + 24)?),
                local_offset: u64::from(u32_at(&cd, at + 42)?),
            },
        );
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(Archive {
        entries: map,
        central_directory_offset: cd_offset,
    })
}

/// The uncompressed bytes of `entry` (stored or deflated), at most `limit`.
pub(crate) async fn read_entry<R: RangeReader + ?Sized>(
    reader: &R,
    entry: &Entry,
    limit: u64,
) -> Result<Vec<u8>, FormatError> {
    if entry.compressed_size > MAX_MANIFEST_COMPRESSED.max(limit) || entry.size > limit {
        return Err(FormatError::TooLarge { limit });
    }
    let header = read_exact(reader, entry.local_offset, LOCAL_HEADER_LEN).await?;
    if u32_at(&header, 0)? != LOCAL_SIG {
        return Err(FormatError::invalid("bad local file header"));
    }
    let data_offset = entry.local_offset
        + LOCAL_HEADER_LEN
        + u64::from(u16_at(&header, 26)?)
        + u64::from(u16_at(&header, 28)?);
    let compressed = read_exact(reader, data_offset, entry.compressed_size).await?;
    match entry.method {
        0 => Ok(compressed),
        8 => {
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(compressed.as_slice())
                .take(limit + 1)
                .read_to_end(&mut out)
                .map_err(|e| FormatError::invalid(format!("deflate: {e}")))?;
            if out.len() as u64 > limit {
                return Err(FormatError::TooLarge { limit });
            }
            Ok(out)
        }
        other => Err(FormatError::Unsupported(format!(
            "ZIP compression method {other}"
        ))),
    }
}

/// Reads what F-Droid needs from an APK of `size` bytes.
pub async fn read_manifest<R: RangeReader + ?Sized>(
    reader: &R,
    size: u64,
) -> Result<ApkManifest, FormatError> {
    let archive = read_archive(reader, size).await?;
    let entry = archive
        .entries
        .get("AndroidManifest.xml")
        .ok_or_else(|| FormatError::invalid("no AndroidManifest.xml"))?;
    let xml = read_entry(reader, entry, MAX_MANIFEST).await?;
    let mut manifest = parse_binary_manifest(&xml)?;
    manifest.native_code = native_code(archive.entries.keys());
    manifest.signer_sha256 = signer(reader, archive.central_directory_offset).await?;
    if let Some(id) = manifest.icon_resource {
        // A broken resource table loses the icon, not the package.
        if let Ok(Some(icon)) = icon_in(reader, &archive, id).await {
            manifest.icon_sha256 = Some(crate::output::sha256_hex(&icon.bytes));
            manifest.icon_size = Some(icon.bytes.len() as u64);
        }
    }
    Ok(manifest)
}

fn native_code<'a>(names: impl Iterator<Item = &'a String>) -> Vec<String> {
    names
        .filter_map(|n| {
            let rest = n.strip_prefix("lib/")?;
            let (abi, file) = rest.split_once('/')?;
            file.ends_with(".so").then(|| abi.to_owned())
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// SHA-256 of the first certificate of the APK Signing Block (v2, v3 or
/// v3.1), which sits right before the central directory.
async fn signer<R: RangeReader + ?Sized>(
    reader: &R,
    cd_offset: u64,
) -> Result<Option<String>, FormatError> {
    if cd_offset < 32 {
        return Ok(None);
    }
    let footer = read_exact(reader, cd_offset - 24, 24).await?;
    if &footer[8..24] != SIGNING_BLOCK_MAGIC {
        return Ok(None); // v1 (JAR) signature only
    }
    let block_size = u64_at(&footer, 0)?;
    if !(24..=MAX_SIGNING_BLOCK).contains(&block_size) || block_size + 8 > cd_offset {
        return Err(FormatError::invalid("bad APK Signing Block size"));
    }
    // size (8) + pairs + size (8) + magic (16)
    let block = read_exact(reader, cd_offset - block_size - 8, block_size + 8).await?;
    let pairs = &block[8..block.len() - 24];
    let mut at = 0usize;
    let mut by_scheme = BTreeMap::new();
    while at + 12 <= pairs.len() {
        let len = usize::try_from(u64_at(pairs, at)?)
            .map_err(|_| FormatError::invalid("bad signing block pair"))?;
        let value = (at + 8)
            .checked_add(len)
            .and_then(|end| pairs.get(at + 8..end))
            .ok_or_else(|| FormatError::invalid("truncated signing block pair"))?;
        let id = u32_at(value, 0)?;
        if SCHEME_IDS.contains(&id) {
            by_scheme.insert(id, value[4..].to_vec());
        }
        at += 8 + len;
    }
    // Oldest scheme first: its signer is the one every client verifies.
    for id in SCHEME_IDS {
        if let Some(value) = by_scheme.get(&id) {
            let cert = first_certificate(value)?;
            let digest = Sha256::digest(cert);
            return Ok(Some(digest.iter().map(|b| format!("{b:02x}")).collect()));
        }
    }
    Ok(None)
}

/// A `u32`-length-prefixed slice at `*at`, advancing past it.
fn prefixed<'a>(b: &'a [u8], at: &mut usize) -> Result<&'a [u8], FormatError> {
    let len = u32_at(b, *at)? as usize;
    let slice = b
        .get(*at + 4..*at + 4 + len)
        .ok_or_else(|| FormatError::invalid("truncated signature block"))?;
    *at += 4 + len;
    Ok(slice)
}

/// signers → first signer → signed data → digests, certificates → first.
fn first_certificate(scheme_value: &[u8]) -> Result<&[u8], FormatError> {
    let mut at = 0;
    let signers = prefixed(scheme_value, &mut at)?;
    let mut at = 0;
    let signer = prefixed(signers, &mut at)?;
    let mut at = 0;
    let signed_data = prefixed(signer, &mut at)?;
    let mut at = 0;
    let _digests = prefixed(signed_data, &mut at)?;
    let certificates = prefixed(signed_data, &mut at)?;
    let mut at = 0;
    let cert = prefixed(certificates, &mut at)?;
    if cert.is_empty() {
        return Err(FormatError::invalid("empty signer certificate"));
    }
    Ok(cert)
}

// --- Android binary XML ------------------------------------------------

const RES_STRING_POOL: u16 = 0x0001;
const RES_XML: u16 = 0x0003;
const RES_XML_START_ELEMENT: u16 = 0x0102;
const RES_XML_END_ELEMENT: u16 = 0x0103;
const RES_XML_RESOURCE_MAP: u16 = 0x0180;
const UTF8_FLAG: u32 = 1 << 8;

const TYPE_REFERENCE: u8 = 0x01;
const TYPE_STRING: u8 = 0x03;
const TYPE_INT_DEC: u8 = 0x10;
const TYPE_INT_HEX: u8 = 0x11;

/// Bytes of text one parse may decode: string pool offsets are free, so
/// every entry can point at the same large string.
const MAX_DECODED_TEXT: usize = 16 * 1024 * 1024;
const MAX_XML_DEPTH: usize = 256;
/// The manifest fields read sit at most this deep (`manifest/application`).
const READ_DEPTH: usize = 2;
const MIN_ATTRIBUTE_SIZE: usize = 20;

#[derive(Debug, Clone, Copy)]
enum Value {
    /// A string pool index.
    Text(u32),
    Int(u32),
    Reference(u32),
    Other,
}

struct Attribute {
    name: u32,
    resource_id: Option<u32>,
    value: Value,
}

/// A string pool decoded on demand, against a budget shared by one parse.
struct StringPool<'a> {
    chunk: &'a [u8],
    count: usize,
    utf8: bool,
    offsets_start: usize,
    strings_start: usize,
    budget: &'a Cell<usize>,
}

impl<'a> StringPool<'a> {
    fn empty(budget: &'a Cell<usize>) -> Self {
        Self {
            chunk: &[],
            count: 0,
            utf8: false,
            offsets_start: 0,
            strings_start: 0,
            budget,
        }
    }

    fn parse(chunk: &'a [u8], budget: &'a Cell<usize>) -> Result<Self, FormatError> {
        let count = u32_at(chunk, 8)? as usize;
        let flags = u32_at(chunk, 16)?;
        let strings_start = u32_at(chunk, 20)? as usize;
        let offsets_start = usize::from(u16_at(chunk, 2)?);
        if count
            .checked_mul(4)
            .and_then(|n| n.checked_add(offsets_start))
            .is_none_or(|end| end > chunk.len())
        {
            return Err(FormatError::invalid("truncated string pool"));
        }
        Ok(Self {
            chunk,
            count,
            utf8: flags & UTF8_FLAG != 0,
            offsets_start,
            strings_start,
            budget,
        })
    }

    /// String `i`, None past the end of the pool.
    fn get(&self, i: u32) -> Result<Option<String>, FormatError> {
        let i = i as usize;
        if i >= self.count {
            return Ok(None);
        }
        let offset = self
            .strings_start
            .checked_add(u32_at(self.chunk, self.offsets_start + 4 * i)? as usize)
            .ok_or_else(|| FormatError::invalid("bad string"))?;
        if self.utf8 {
            self.utf8_string(offset).map(Some)
        } else {
            self.utf16_string(offset).map(Some)
        }
    }

    fn text(&self, i: u32) -> Result<String, FormatError> {
        Ok(self.get(i)?.unwrap_or_default())
    }

    fn bytes(&self, at: usize, len: usize) -> Result<&'a [u8], FormatError> {
        let bytes = at
            .checked_add(len)
            .and_then(|end| self.chunk.get(at..end))
            .ok_or_else(|| FormatError::invalid("truncated string"))?;
        let left = self
            .budget
            .get()
            .checked_sub(len)
            .ok_or_else(|| FormatError::invalid("string pool decodes to too much text"))?;
        self.budget.set(left);
        Ok(bytes)
    }

    fn utf8_string(&self, mut at: usize) -> Result<String, FormatError> {
        let b = self.chunk;
        let length = |at: &mut usize| -> Result<usize, FormatError> {
            let first = *b
                .get(*at)
                .ok_or_else(|| FormatError::invalid("bad string"))?;
            *at += 1;
            if first & 0x80 == 0 {
                return Ok(usize::from(first));
            }
            let second = *b
                .get(*at)
                .ok_or_else(|| FormatError::invalid("bad string"))?;
            *at += 1;
            Ok((usize::from(first & 0x7f) << 8) | usize::from(second))
        };
        let _utf16_len = length(&mut at)?;
        let len = length(&mut at)?;
        Ok(String::from_utf8_lossy(self.bytes(at, len)?).into_owned())
    }

    fn utf16_string(&self, mut at: usize) -> Result<String, FormatError> {
        let mut len = usize::from(u16_at(self.chunk, at)?);
        at += 2;
        if len & 0x8000 != 0 {
            len = ((len & 0x7fff) << 16) | usize::from(u16_at(self.chunk, at)?);
            at += 2;
        }
        let units: Vec<u16> = self
            .bytes(at, 2 * len)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|u| u16::from_le_bytes(*u))
            .collect();
        Ok(String::from_utf16_lossy(&units))
    }
}

/// An element of the binary XML, its strings decoded on demand.
struct Element<'e, 'a> {
    strings: &'e StringPool<'a>,
    attrs: &'e [Attribute],
}

impl Element<'_, '_> {
    /// The attribute with resource `id`, else the one named `name` without
    /// a resource id (obfuscated APKs strip the names).
    fn attr(&self, id: u32, name: &str) -> Result<Option<Value>, FormatError> {
        if let Some(a) = self.attrs.iter().find(|a| a.resource_id == Some(id)) {
            return Ok(Some(a.value));
        }
        for a in self.attrs.iter().filter(|a| a.resource_id.is_none()) {
            if self.strings.text(a.name)? == name {
                return Ok(Some(a.value));
            }
        }
        Ok(None)
    }

    fn named(&self, name: &str) -> Result<Option<Value>, FormatError> {
        for a in self.attrs {
            if self.strings.text(a.name)? == name {
                return Ok(Some(a.value));
            }
        }
        Ok(None)
    }

    fn text(&self, v: Option<Value>) -> Result<Option<String>, FormatError> {
        Ok(match v {
            Some(Value::Text(i)) => Some(self.strings.text(i)?).filter(|t| !t.is_empty()),
            _ => None,
        })
    }

    fn int(&self, v: Option<Value>) -> Result<Option<u32>, FormatError> {
        Ok(match v {
            Some(Value::Int(i)) => Some(i),
            // Some build tools write numbers as text.
            Some(Value::Text(i)) => self.strings.text(i)?.parse().ok(),
            _ => None,
        })
    }
}

/// Walks the binary XML, calling `on_element` with the path (`manifest/uses-sdk`)
/// of each element up to `READ_DEPTH` deep.
fn walk_xml(
    xml: &[u8],
    mut on_element: impl FnMut(&str, &Element) -> Result<(), FormatError>,
) -> Result<(), FormatError> {
    if u16_at(xml, 0)? != RES_XML {
        return Err(FormatError::invalid(
            "AndroidManifest.xml is not binary XML",
        ));
    }
    let budget = Cell::new(MAX_DECODED_TEXT);
    let mut strings = StringPool::empty(&budget);
    let mut resource_ids: Vec<u32> = Vec::new();
    let mut depth = 0usize;
    let mut path: Vec<String> = Vec::new();
    let mut at = usize::from(u16_at(xml, 2)?);
    while at + 8 <= xml.len() {
        let kind = u16_at(xml, at)?;
        let header_size = usize::from(u16_at(xml, at + 2)?);
        let size = u32_at(xml, at + 4)? as usize;
        if size < 8 || at + size > xml.len() {
            return Err(FormatError::invalid("bad binary XML chunk"));
        }
        let chunk = &xml[at..at + size];
        at += size;
        match kind {
            RES_STRING_POOL => strings = StringPool::parse(chunk, &budget)?,
            RES_XML_RESOURCE_MAP => {
                resource_ids = (header_size..size)
                    .step_by(4)
                    .map(|i| u32_at(chunk, i))
                    .collect::<Result<_, _>>()?;
            }
            RES_XML_START_ELEMENT => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return Err(FormatError::invalid("binary XML nested too deep"));
                }
                if depth > READ_DEPTH {
                    continue;
                }
                let name_idx = u32_at(chunk, header_size + 4)?;
                let attr_start = usize::from(u16_at(chunk, header_size + 8)?);
                let attr_size = usize::from(u16_at(chunk, header_size + 10)?);
                let attr_count = usize::from(u16_at(chunk, header_size + 12)?);
                if attr_count > 0 && attr_size < MIN_ATTRIBUTE_SIZE {
                    return Err(FormatError::invalid("bad binary XML attribute size"));
                }
                let mut attrs = Vec::new();
                for n in 0..attr_count {
                    let a = header_size + attr_start + n * attr_size;
                    let name = u32_at(chunk, a + 4)?;
                    let raw = u32_at(chunk, a + 8)?;
                    let data_type = *chunk
                        .get(a + 15)
                        .ok_or_else(|| FormatError::invalid("truncated attribute"))?;
                    let data = u32_at(chunk, a + 16)?;
                    let value = match data_type {
                        TYPE_STRING => Value::Text(data),
                        TYPE_INT_DEC | TYPE_INT_HEX => Value::Int(data),
                        TYPE_REFERENCE => Value::Reference(data),
                        _ if raw != u32::MAX => Value::Text(raw),
                        _ => Value::Other,
                    };
                    attrs.push(Attribute {
                        name,
                        resource_id: resource_ids.get(name as usize).copied(),
                        value,
                    });
                }
                path.truncate(depth - 1);
                path.push(strings.text(name_idx)?);
                on_element(
                    &path.join("/"),
                    &Element {
                        strings: &strings,
                        attrs: &attrs,
                    },
                )?;
            }
            RES_XML_END_ELEMENT => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

fn parse_binary_manifest(xml: &[u8]) -> Result<ApkManifest, FormatError> {
    let mut m = ApkManifest {
        package_name: String::new(),
        version_code: 0,
        version_name: None,
        min_sdk: None,
        target_sdk: None,
        max_sdk: None,
        label: None,
        icon_resource: None,
        permissions: Vec::new(),
        native_code: Vec::new(),
        signer_sha256: None,
        icon_sha256: None,
        icon_size: None,
    };
    let mut version_code = None;
    walk_xml(xml, |path, e| {
        match path {
            "manifest" => {
                if let Some(Value::Text(p)) = e.named("package")? {
                    m.package_name = e.strings.text(p)?;
                }
                version_code = e.int(e.attr(ATTR_VERSION_CODE, "versionCode")?)?;
                m.version_name = e.text(e.attr(ATTR_VERSION_NAME, "versionName")?)?;
            }
            "manifest/uses-sdk" => {
                m.min_sdk = e.int(e.attr(ATTR_MIN_SDK, "minSdkVersion")?)?;
                m.target_sdk = e.int(e.attr(ATTR_TARGET_SDK, "targetSdkVersion")?)?;
                m.max_sdk = e.int(e.attr(ATTR_MAX_SDK, "maxSdkVersion")?)?;
            }
            "manifest/uses-permission" | "manifest/uses-permission-sdk-23" => {
                if let Some(name) = e.text(e.attr(ATTR_NAME, "name")?)? {
                    m.permissions.push(name);
                }
            }
            "manifest/application" => {
                m.label = e.text(e.attr(ATTR_LABEL, "label")?)?;
                m.icon_resource = match e.attr(ATTR_ICON, "icon")? {
                    Some(Value::Reference(id)) => Some(id),
                    _ => None,
                };
            }
            _ => {}
        }
        Ok(())
    })?;
    if m.package_name.is_empty() {
        return Err(FormatError::MissingField("package"));
    }
    m.version_code = u64::from(version_code.ok_or(FormatError::MissingField("versionCode"))?);
    m.permissions.sort();
    m.permissions.dedup();
    Ok(m)
}

// --- launcher icon -----------------------------------------------------

const MAX_RESOURCE_TABLE: u64 = 16 * 1024 * 1024;
const MAX_ICON: u64 = 2 * 1024 * 1024;
/// Distinct resources followed at each step of a reference chain.
const MAX_ICON_REFERENCES: usize = 8;

const RES_TABLE: u16 = 0x0002;
const RES_TABLE_PACKAGE: u16 = 0x0200;
const RES_TABLE_TYPE: u16 = 0x0201;
const FLAG_SPARSE: u8 = 0x01;
const FLAG_OFFSET16: u8 = 0x02;
const ENTRY_FLAG_COMPLEX: u16 = 0x0001;
const ENTRY_FLAG_COMPACT: u16 = 0x0008;
/// Densities without a bitmap meaning: `anydpi` and `nodpi`.
const DENSITY_ANY: u16 = 0xfffe;
const DENSITY_NONE: u16 = 0xffff;

/// A launcher icon extracted from an APK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    /// Path in the APK, e.g. `res/mipmap-xxxhdpi-v4/ic_launcher.png`.
    pub path: String,
    pub bytes: Vec<u8>,
}

impl Icon {
    pub fn content_type(&self) -> &'static str {
        if self.path.ends_with(".webp") {
            "image/webp"
        } else {
            "image/png"
        }
    }
}

/// One value of a resource in one configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ResValue {
    Path(String),
    Reference(u32),
}

/// Values of resource `id` in every configuration, with their density.
fn resource_values(
    table: &[u8],
    id: u32,
    budget: &Cell<usize>,
) -> Result<Vec<(u16, ResValue)>, FormatError> {
    if u16_at(table, 0)? != RES_TABLE {
        return Err(FormatError::invalid(
            "resources.arsc is not a resource table",
        ));
    }
    let (package_id, type_id, entry_id) =
        ((id >> 24) as u8, ((id >> 16) & 0xff) as u8, id & 0xffff);
    let mut strings = StringPool::empty(budget);
    let mut out = Vec::new();
    let mut at = usize::from(u16_at(table, 2)?);
    while at + 8 <= table.len() {
        let kind = u16_at(table, at)?;
        let size = u32_at(table, at + 4)? as usize;
        if size < 8 || at + size > table.len() {
            return Err(FormatError::invalid("bad resource table chunk"));
        }
        let chunk = &table[at..at + size];
        match kind {
            RES_STRING_POOL => strings = StringPool::parse(chunk, budget)?,
            RES_TABLE_PACKAGE if u32_at(chunk, 8)? == u32::from(package_id) => {
                package_values(chunk, type_id, entry_id, &strings, &mut out)?;
            }
            _ => {}
        }
        at += size;
    }
    Ok(out)
}

fn package_values(
    package: &[u8],
    type_id: u8,
    entry_id: u32,
    strings: &StringPool,
    out: &mut Vec<(u16, ResValue)>,
) -> Result<(), FormatError> {
    let mut at = usize::from(u16_at(package, 2)?);
    while at + 8 <= package.len() {
        let kind = u16_at(package, at)?;
        let header_size = usize::from(u16_at(package, at + 2)?);
        let size = u32_at(package, at + 4)? as usize;
        if size < 8 || at + size > package.len() {
            return Err(FormatError::invalid("bad resource package chunk"));
        }
        let chunk = &package[at..at + size];
        if kind == RES_TABLE_TYPE && chunk.get(8) == Some(&type_id) {
            let flags = *chunk
                .get(9)
                .ok_or_else(|| FormatError::invalid("truncated resource type"))?;
            let count = u32_at(chunk, 12)?;
            let entries_start = u32_at(chunk, 16)? as usize;
            // ResTable_config: size, imsi, locale, then screenType whose
            // last two bytes are the density.
            let density = u16_at(chunk, 20 + 14)?;
            let index_width = if flags & FLAG_OFFSET16 != 0 && flags & FLAG_SPARSE == 0 {
                2
            } else {
                4
            };
            if (count as usize)
                .checked_mul(index_width)
                .and_then(|n| n.checked_add(header_size))
                .is_none_or(|end| end > chunk.len())
            {
                return Err(FormatError::invalid("truncated resource type"));
            }
            let offset = if flags & FLAG_SPARSE != 0 {
                // (index, offset / 4) pairs, sorted by index.
                (0..count as usize).find_map(|i| {
                    let idx = u16_at(chunk, header_size + 4 * i).ok()?;
                    (u32::from(idx) == entry_id)
                        .then(|| {
                            u16_at(chunk, header_size + 4 * i + 2)
                                .ok()
                                .map(|o| usize::from(o) * 4)
                        })
                        .flatten()
                })
            } else if entry_id < count {
                if flags & FLAG_OFFSET16 != 0 {
                    let o = u16_at(chunk, header_size + 2 * entry_id as usize)?;
                    (o != 0xffff).then_some(usize::from(o) * 4)
                } else {
                    let o = u32_at(chunk, header_size + 4 * entry_id as usize)?;
                    (o != u32::MAX).then_some(o as usize)
                }
            } else {
                None
            };
            if let Some(offset) = offset
                && let Some(value) = entry_value(
                    chunk,
                    entries_start
                        .checked_add(offset)
                        .ok_or_else(|| FormatError::invalid("bad resource entry"))?,
                    strings,
                )?
            {
                out.push((density, value));
            }
        }
        at += size;
    }
    Ok(())
}

fn entry_value(
    chunk: &[u8],
    at: usize,
    strings: &StringPool,
) -> Result<Option<ResValue>, FormatError> {
    let flags = u16_at(chunk, at + 2)?;
    let (data_type, data) = if flags & ENTRY_FLAG_COMPACT != 0 {
        // key (u16), flags with the value type in the high byte, data.
        ((flags >> 8) as u8, u32_at(chunk, at + 4)?)
    } else if flags & ENTRY_FLAG_COMPLEX != 0 {
        return Ok(None); // a style or array, not a file
    } else {
        let value = at
            .checked_add(usize::from(u16_at(chunk, at)?))
            .ok_or_else(|| FormatError::invalid("bad resource entry"))?;
        (
            *chunk
                .get(value + 3)
                .ok_or_else(|| FormatError::invalid("truncated resource value"))?,
            u32_at(chunk, value + 4)?,
        )
    };
    Ok(match data_type {
        TYPE_STRING => strings.get(data)?.map(ResValue::Path),
        TYPE_REFERENCE => Some(ResValue::Reference(data)),
        _ => None,
    })
}

/// The bitmap to show for resource `id`: the highest density PNG or WebP,
/// following references; adaptive icons (XML) are skipped.
fn best_icon_path(table: &[u8], id: u32) -> Result<Option<String>, FormatError> {
    let budget = Cell::new(MAX_DECODED_TEXT);
    let mut ids = BTreeSet::from([id]);
    let mut candidates: Vec<(u16, String)> = Vec::new();
    for _ in 0..4 {
        let mut next = BTreeSet::new();
        for id in &ids {
            for (density, value) in resource_values(table, *id, &budget)? {
                match value {
                    ResValue::Path(p) if p.ends_with(".png") || p.ends_with(".webp") => {
                        candidates.push((density, p));
                    }
                    ResValue::Path(_) => {}
                    ResValue::Reference(r) => {
                        next.insert(r);
                    }
                }
            }
        }
        if !candidates.is_empty() || next.is_empty() {
            break;
        }
        ids = next.into_iter().take(MAX_ICON_REFERENCES).collect();
    }
    let rank = |d: u16| match d {
        DENSITY_ANY | DENSITY_NONE => 0,
        0 => 160, // default: mdpi
        d => u32::from(d),
    };
    Ok(candidates
        .into_iter()
        .max_by_key(|(d, _)| rank(*d))
        .map(|(_, p)| p))
}

/// The launcher icon of an APK whose manifest points at `icon_resource`.
pub async fn read_icon<R: RangeReader + ?Sized>(
    reader: &R,
    size: u64,
    icon_resource: u32,
) -> Result<Option<Icon>, FormatError> {
    let archive = read_archive(reader, size).await?;
    icon_in(reader, &archive, icon_resource).await
}

async fn icon_in<R: RangeReader + ?Sized>(
    reader: &R,
    archive: &Archive,
    icon_resource: u32,
) -> Result<Option<Icon>, FormatError> {
    let Some(table_entry) = archive.entries.get("resources.arsc") else {
        return Ok(None);
    };
    let table = read_entry(reader, table_entry, MAX_RESOURCE_TABLE).await?;
    let Some(path) = best_icon_path(&table, icon_resource)? else {
        return Ok(None);
    };
    let Some(entry) = archive.entries.get(&path) else {
        return Ok(None);
    };
    let bytes = read_entry(reader, entry, MAX_ICON).await?;
    Ok(Some(Icon { path, bytes }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: u16, header: &[u8], body: &[u8]) -> Vec<u8> {
        let mut c = Vec::new();
        c.extend(kind.to_le_bytes());
        c.extend(((8 + header.len()) as u16).to_le_bytes());
        c.extend(((8 + header.len() + body.len()) as u32).to_le_bytes());
        c.extend(header);
        c.extend(body);
        c
    }

    /// A UTF-16 pool of `count` entries all pointing at one string of
    /// `units` code units, then `manifest`.
    fn shared_pool(count: u32, units: u32) -> Vec<u8> {
        let mut header = Vec::new();
        header.extend((count + 1).to_le_bytes());
        header.extend(0u32.to_le_bytes());
        header.extend(0u32.to_le_bytes());
        header.extend((28 + 4 * (count + 1)).to_le_bytes());
        header.extend(0u32.to_le_bytes());
        let mut body = vec![0u8; 4 * count as usize];
        body.extend((4 + 2 * units).to_le_bytes());
        body.extend(((units >> 16) as u16 | 0x8000).to_le_bytes());
        body.extend((units as u16).to_le_bytes());
        body.extend(std::iter::repeat_n(b'a', 2 * units as usize));
        body.extend(8u16.to_le_bytes());
        body.extend("manifest".encode_utf16().flat_map(u16::to_le_bytes));
        chunk(RES_STRING_POOL, &header, &body)
    }

    fn start_element(name: u32, attr_size: u16, attrs: &[(u32, u8, u32)]) -> Vec<u8> {
        let mut header = Vec::new();
        header.extend(1u32.to_le_bytes());
        header.extend(u32::MAX.to_le_bytes());
        let mut body = Vec::new();
        body.extend(u32::MAX.to_le_bytes());
        body.extend(name.to_le_bytes());
        body.extend(20u16.to_le_bytes());
        body.extend(attr_size.to_le_bytes());
        body.extend((attrs.len() as u16).to_le_bytes());
        body.extend([0u8; 6]);
        for (name, ty, data) in attrs {
            body.extend(u32::MAX.to_le_bytes());
            body.extend(name.to_le_bytes());
            body.extend(u32::MAX.to_le_bytes());
            body.extend(8u16.to_le_bytes());
            body.push(0);
            body.push(*ty);
            body.extend(data.to_le_bytes());
        }
        chunk(RES_XML_START_ELEMENT, &header, &body)
    }

    fn xml(chunks: &[Vec<u8>]) -> Vec<u8> {
        chunk(RES_XML, &[], &chunks.concat())
    }

    #[test]
    fn pool_entries_sharing_one_large_string_stay_within_budget() {
        // Small enough to fail by assertion, not memory, without the budget.
        let count = 40u32;
        let attrs: Vec<_> = (0..count).map(|i| (i, TYPE_INT_DEC, 1)).collect();
        let doc = xml(&[
            shared_pool(count, 512 * 1024),
            start_element(count, 20, &attrs),
        ]);
        let err = parse_binary_manifest(&doc).unwrap_err();
        assert!(err.to_string().contains("too much text"), "{err}");
    }

    #[test]
    fn attributes_smaller_than_their_layout_are_refused() {
        let mut element = start_element(0, 0, &[]);
        let count_at = 8 + 8 + 12;
        element[count_at..count_at + 2].copy_from_slice(&u16::MAX.to_le_bytes());
        let doc = xml(&[shared_pool(1, 4), element]);
        let err = parse_binary_manifest(&doc).unwrap_err();
        assert!(err.to_string().contains("attribute size"), "{err}");
    }

    #[test]
    fn deeply_nested_elements_are_refused() {
        let elements = vec![start_element(0, 20, &[]); MAX_XML_DEPTH + 1];
        let doc = xml(&[vec![shared_pool(1, 4)], elements].concat());
        let err = parse_binary_manifest(&doc).unwrap_err();
        assert!(err.to_string().contains("nested too deep"), "{err}");
    }

    #[test]
    fn resource_type_counts_past_their_chunk_are_refused() {
        let mut type_header = vec![1u8, FLAG_SPARSE, 0, 0];
        type_header.extend(u32::MAX.to_le_bytes());
        type_header.extend(0u32.to_le_bytes());
        type_header.extend([0u8; 64]);
        let types = chunk(RES_TABLE_TYPE, &type_header, &[]);
        let mut package_header = 0x7fu32.to_le_bytes().to_vec();
        package_header.extend([0u8; 276]);
        let package = chunk(RES_TABLE_PACKAGE, &package_header, &types);
        let table = chunk(RES_TABLE, &1u32.to_le_bytes(), &package);
        let err = best_icon_path(&table, 0x7f01_0000).unwrap_err();
        assert!(err.to_string().contains("truncated resource type"), "{err}");
    }

    #[tokio::test]
    async fn signing_block_pair_lengths_cannot_overflow() {
        let mut pairs = (u64::MAX - 4).to_le_bytes().to_vec();
        pairs.extend(SCHEME_IDS[0].to_le_bytes());
        let block_size = (pairs.len() + 24) as u64;
        let mut file = block_size.to_le_bytes().to_vec();
        file.extend(&pairs);
        file.extend(block_size.to_le_bytes());
        file.extend(SIGNING_BLOCK_MAGIC);
        let err = signer(file.as_slice(), file.len() as u64)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("signing block pair"), "{err}");
    }
}
