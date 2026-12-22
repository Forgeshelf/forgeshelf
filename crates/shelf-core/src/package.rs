//! Parsed package headers (`package_meta`) and the indexing state of assets.
//!
//! Headers are stored once per `{format}/v{parser_version}/{sha256}`: assets
//! sharing the same bytes share the entry, and bumping a parser version
//! makes every package of that format pending again. A digest only claimed
//! by a checksum file proves nothing about the bytes behind another
//! source's URL: its header is kept per source (`scope`).

use chrono::{DateTime, Duration, Utc};

use crate::model::PackageFormat;

/// Identifies a parsed header.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MetaKey {
    pub format: PackageFormat,
    pub parser_version: u32,
    pub sha256: String,
    /// The source a claimed digest belongs to; None for a forge's digest.
    pub scope: Option<uuid::Uuid>,
}

impl std::fmt::Display for MetaKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}/v{}/{}",
            self.format.as_str(),
            self.parser_version,
            self.sha256
        )?;
        match self.scope {
            Some(scope) => write!(f, "@{scope}"),
            None => Ok(()),
        }
    }
}

/// Current parser version of each format; formats without a parser yet are
/// absent and never indexed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParserVersions(pub Vec<(PackageFormat, u32)>);

impl ParserVersions {
    pub fn get(&self, format: PackageFormat) -> Option<u32> {
        self.0.iter().find(|(f, _)| *f == format).map(|(_, v)| *v)
    }

    /// The key of a digest the forge computed.
    pub fn key(&self, format: PackageFormat, sha256: &str) -> Option<MetaKey> {
        Some(MetaKey {
            format,
            parser_version: self.get(format)?,
            sha256: sha256.to_owned(),
            scope: None,
        })
    }

    /// The key of `asset`, published by `source_id`.
    pub fn asset_key(
        &self,
        asset: &crate::release::Asset,
        source_id: uuid::Uuid,
    ) -> Option<MetaKey> {
        Some(MetaKey {
            scope: asset.meta_scope(source_id),
            ..self.key(asset.format, &asset.sha256)?
        })
    }
}

/// A header to parse: one per distinct key, whichever asset carries it,
/// read through the forge and repository of that asset's source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexJob {
    pub key: MetaKey,
    pub download_url: String,
    pub size: u64,
    pub forge_id: uuid::Uuid,
    pub owner: String,
    pub repo: String,
}

/// Name, version and architecture, as the package declares them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageSummary {
    pub name: String,
    pub version: String,
    pub arch: String,
}

/// A successfully parsed header, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMeta {
    pub summary: PackageSummary,
    /// The parser's full output, as JSON.
    pub data: String,
}

/// Where an asset stands in indexing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexState {
    /// Not parsed yet (or the parser changed since).
    Pending,
    Indexed(PackageSummary),
    /// The last attempt failed. `retry_at` is None when retrying cannot
    /// help (not a valid package); otherwise the indexer tries again then.
    Failed {
        error: String,
        retry_at: Option<DateTime<Utc>>,
    },
}

/// Transient failures retried at most this many times (about 8 hours with
/// the growing delay): past it the file is treated as invalid, so one
/// unreachable asset cannot hold a whole channel back for ever.
pub const MAX_INDEX_ATTEMPTS: u32 = 10;

/// Delay before retrying a transient failure: 1 min, doubling per attempt,
/// capped at 6 hours.
pub fn retry_delay(attempts: u32) -> Duration {
    let minutes = 1i64 << attempts.saturating_sub(1).min(9);
    Duration::minutes(minutes.min(6 * 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_follow_the_parser_versions() {
        let versions = ParserVersions(vec![(PackageFormat::Deb, 2)]);
        let key = versions.key(PackageFormat::Deb, "ab").unwrap();
        assert_eq!(key.to_string(), "deb/v2/ab");
        assert_eq!(versions.key(PackageFormat::Apk, "ab"), None);
    }

    #[test]
    fn retries_back_off_up_to_six_hours() {
        assert_eq!(retry_delay(1), Duration::minutes(1));
        assert_eq!(retry_delay(2), Duration::minutes(2));
        assert_eq!(retry_delay(5), Duration::minutes(16));
        assert_eq!(retry_delay(40), Duration::hours(6));
    }
}
