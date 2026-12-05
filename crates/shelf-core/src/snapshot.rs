//! Snapshots: immutable, signed states of a shelf channel.
//!
//! Every file of a snapshot is a content-addressed blob; the snapshot maps
//! served paths to blob hashes. The current snapshot of a channel is the
//! last one published: switching is a single insert.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::model::Channel;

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
}
