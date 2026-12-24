//! The lazy binary cache index: which package files are stored, verified,
//! and how they are used.

use chrono::{DateTime, Utc};
use uuid::Uuid;

/// A package file in the cache. It exists only once the stored bytes
/// matched the forge's SHA-256. It is served only through the origins that
/// downloaded and verified it themselves (see [`CacheOrigin`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntry {
    pub sha256: String,
    pub size: u64,
    /// Key of the blob in the store.
    pub storage_key: String,
    pub created_at: DateTime<Utc>,
    pub last_access_at: DateTime<Utc>,
    /// Requests served from the cache.
    pub hit_count: u64,
}

/// A forge and repository a cached file was downloaded from and verified
/// against: proof that the file is theirs to serve. A digest another source
/// only claims proves nothing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheOrigin {
    pub forge_id: Uuid,
    pub owner: String,
    pub repo: String,
}

impl From<&crate::source::Source> for CacheOrigin {
    fn from(source: &crate::source::Source) -> Self {
        Self {
            forge_id: source.forge_id,
            owner: source.owner.clone(),
            repo: source.repo.clone(),
        }
    }
}

/// Limits of the binary cache, enforced by the janitor. No limit by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CachePolicy {
    /// Total size above which the least recently used files go.
    pub max_bytes: Option<u64>,
    /// Files unused for longer than this go.
    pub max_idle: Option<chrono::Duration>,
}

impl CachePolicy {
    /// The entries to evict, from `entries` sorted by last access (oldest
    /// first): idle ones, then the least recently used until the rest fits.
    pub fn select<'a>(&self, entries: &'a [CacheEntry], now: DateTime<Utc>) -> Vec<&'a CacheEntry> {
        let mut total: u64 = entries.iter().map(|e| e.size).sum();
        let mut evict = Vec::new();
        for entry in entries {
            let idle = self
                .max_idle
                .is_some_and(|max| now - entry.last_access_at > max);
            let over = self.max_bytes.is_some_and(|max| total > max);
            if idle || over {
                total -= entry.size;
                evict.push(entry);
            }
        }
        evict
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sha: &str, size: u64, idle_days: i64, now: DateTime<Utc>) -> CacheEntry {
        CacheEntry {
            sha256: sha.into(),
            size,
            storage_key: sha.into(),
            created_at: now,
            last_access_at: now - chrono::Duration::days(idle_days),
            hit_count: 0,
        }
    }

    #[test]
    fn no_limit_evicts_nothing() {
        let now = Utc::now();
        let entries = [entry("a", 10, 400, now)];
        assert!(CachePolicy::default().select(&entries, now).is_empty());
    }

    #[test]
    fn least_recently_used_go_first_until_the_rest_fits() {
        let now = Utc::now();
        let entries = [
            entry("old", 40, 9, now),
            entry("mid", 40, 5, now),
            entry("new", 40, 1, now),
        ];
        let policy = CachePolicy {
            max_bytes: Some(90),
            max_idle: None,
        };
        let evicted: Vec<_> = policy
            .select(&entries, now)
            .iter()
            .map(|e| e.sha256.as_str())
            .collect();
        assert_eq!(evicted, ["old"]);
    }

    #[test]
    fn idle_files_go_whatever_the_size() {
        let now = Utc::now();
        let entries = [entry("old", 1, 31, now), entry("new", 1, 2, now)];
        let policy = CachePolicy {
            max_bytes: None,
            max_idle: Some(chrono::Duration::days(30)),
        };
        let evicted: Vec<_> = policy
            .select(&entries, now)
            .iter()
            .map(|e| e.sha256.as_str())
            .collect();
        assert_eq!(evicted, ["old"]);
    }
}
