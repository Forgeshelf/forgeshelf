//! Environments: a shelf's published state pinned under a name (`prod`,
//! `staging`…), promoted from a channel and rolled back at will.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::model::Channel;

/// Names that would clash with the repository paths.
pub const RESERVED_NAMES: &[&str] = &[
    "stable",
    "prerelease",
    "repo",
    "pool",
    "dists",
    "repodata",
    "icons",
];

/// Whether `name` can name an environment: 1 to 32 lowercase letters,
/// digits and dashes, starting with a letter, not a reserved word.
pub fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !RESERVED_NAMES.contains(&name)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    pub id: Uuid,
    pub shelf_id: Uuid,
    pub name: String,
    /// The channel it is promoted from.
    pub channel: Channel,
    pub created_at: DateTime<Utc>,
}

/// One promotion: the files the environment serves from then on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentVersion {
    pub id: Uuid,
    pub environment_id: Uuid,
    /// What was promoted: the channel snapshot, or the version a rollback
    /// went back to.
    pub source: VersionSource,
    pub packages: usize,
    /// Served path to blob SHA-256.
    pub files: BTreeMap<String, String>,
    pub promoted_at: DateTime<Utc>,
    pub promoted_by: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionSource {
    /// A snapshot of the channel, published at that date.
    Snapshot {
        id: Uuid,
        published_at: DateTime<Utc>,
    },
    /// An earlier version of the environment.
    Rollback { version_id: Uuid },
}

/// A promotion to store, with the bytes of its files.
#[derive(Debug, Clone)]
pub struct NewEnvironmentVersion {
    pub environment_id: Uuid,
    pub source: VersionSource,
    pub packages: usize,
    pub files: Vec<(String, Vec<u8>)>,
    pub promoted_by: Option<Uuid>,
}

#[cfg(test)]
mod tests {
    use super::valid_name;

    #[test]
    fn names_are_short_lowercase_and_not_reserved() {
        for ok in ["prod", "staging", "eu-west-2"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in [
            "",
            "Prod",
            "2prod",
            "stable",
            "repo",
            "a b",
            "x".repeat(33).as_str(),
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
}
