//! Forge clients: release listing and ranged reads of release assets.
//!
//! GitHub, Forgejo and Gitea; `ForgeSet` routes downloads to the forge
//! serving each URL.

mod anonymous;
pub mod checksums;
mod forgejo;
mod github;
mod private;
mod range;
mod set;
mod types;

pub use anonymous::Anonymous;
pub use forgejo::Forgejo;
pub use github::GitHub;
pub use range::HttpRangeReader;
pub use set::{ForgeEntry, ForgeSet};
pub use types::{
    Changed, Download, Forge, ForgeAsset, ForgeError, ForgeRelease, RateLimit, ReleaseList,
    RepoRef, RepoSummary,
};
