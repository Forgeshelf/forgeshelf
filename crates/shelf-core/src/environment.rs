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
    /// When its metadata was last signed: `promoted_at`, or a later
    /// signature renewing an apt `Valid-Until`. Served as `Last-Modified`.
    pub signed_at: DateTime<Utc>,
    /// The apt `Valid-Until` of its `Release`, if any.
    pub valid_until: Option<DateTime<Utc>>,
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
    /// The apt `Valid-Until` of its `Release`, if any.
    pub valid_until: Option<DateTime<Utc>>,
}

/// A limit asking `environment_versions` for every version.
pub const ALL_VERSIONS: u64 = i64::MAX as u64;

/// The version a rollback goes back to, given every version of an
/// environment, newest first: the promotion before the one served, each
/// rollback undoing one more, as an undo stack. `None` when the served
/// version is the first promotion left.
pub fn rollback_target(versions: &[EnvironmentVersion]) -> Option<&EnvironmentVersion> {
    // Promotions push, rollbacks pop: what is left is the chain of
    // promotions the served one sits on.
    let mut stack: Vec<&EnvironmentVersion> = Vec::new();
    for v in versions.iter().rev() {
        match v.source {
            VersionSource::Snapshot { .. } => stack.push(v),
            VersionSource::Rollback { .. } => {
                stack.pop();
            }
        }
    }
    stack.len().checked_sub(2).map(|i| stack[i])
}

#[cfg(test)]
mod tests {
    use super::{EnvironmentVersion, VersionSource, rollback_target, valid_name};
    use chrono::Utc;
    use uuid::Uuid;

    fn version(source: Option<Uuid>) -> EnvironmentVersion {
        EnvironmentVersion {
            id: Uuid::now_v7(),
            environment_id: Uuid::nil(),
            source: match source {
                Some(version_id) => VersionSource::Rollback { version_id },
                None => VersionSource::Snapshot {
                    id: Uuid::now_v7(),
                    published_at: Utc::now(),
                },
            },
            packages: 0,
            files: Default::default(),
            promoted_at: Utc::now(),
            promoted_by: None,
            signed_at: Utc::now(),
            valid_until: None,
        }
    }

    #[test]
    fn each_rollback_goes_one_promotion_further_back() {
        let a = version(None);
        let b = version(None);
        let c = version(None);
        // Newest first.
        let mut history = vec![c.clone(), b.clone(), a.clone()];
        assert_eq!(rollback_target(&history).unwrap().id, b.id);
        history.insert(0, version(Some(b.id)));
        assert_eq!(rollback_target(&history).unwrap().id, a.id);
        history.insert(0, version(Some(a.id)));
        assert!(rollback_target(&history).is_none(), "a is the first");
        // A new promotion stacks on what is served.
        let d = version(None);
        history.insert(0, d);
        assert_eq!(rollback_target(&history).unwrap().id, a.id);
        assert!(rollback_target(&history[..0]).is_none());
        assert!(rollback_target(&[a]).is_none());
    }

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
