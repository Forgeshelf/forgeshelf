//! Snapshots: immutable, signed states of a shelf channel.
//!
//! Every file of a snapshot is a content-addressed blob; the snapshot maps
//! served paths to blob hashes. The current snapshot of a channel is the
//! last one published: switching is a single insert.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::model::Channel;

/// Published snapshots kept per shelf channel: clients that fetched an
/// older `InRelease` or `repomd.xml` still find its `by-hash` files. The
/// janitor deletes older ones, and the blobs no snapshot lists anymore.
pub const KEPT_SNAPSHOTS: u64 = 20;

/// What a snapshot purge removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PruneSummary {
    pub snapshots: u64,
    pub blobs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub id: Uuid,
    pub shelf_id: Uuid,
    pub channel: Channel,
    /// Hash of what the snapshot was built from: an unchanged fingerprint
    /// means nothing to republish.
    pub fingerprint: String,
    /// Served path (from the shelf root) to blob SHA-256.
    pub files: BTreeMap<String, String>,
    pub packages: usize,
    pub published_at: DateTime<Utc>,
    /// When its metadata was last signed: `published_at`, or a later
    /// signature renewing an apt `Valid-Until`. Served as `Last-Modified`.
    pub signed_at: DateTime<Utc>,
    /// The apt `Valid-Until` of its `Release`, if any.
    pub valid_until: Option<DateTime<Utc>>,
}

/// A snapshot to publish, with the bytes of its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSnapshot {
    pub shelf_id: Uuid,
    pub channel: Channel,
    pub fingerprint: String,
    pub packages: usize,
    /// Served path to content.
    pub files: Vec<(String, Vec<u8>)>,
    /// The apt `Valid-Until` of its `Release`, if any.
    pub valid_until: Option<DateTime<Utc>>,
}
