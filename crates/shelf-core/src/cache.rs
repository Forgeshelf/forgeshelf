//! The lazy binary cache index: which package files are stored, verified,
//! and how they are used.

use chrono::{DateTime, Utc};

/// A package file in the cache. It exists only once the stored bytes
/// matched the forge's SHA-256: an entry is the proof a file is servable.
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
