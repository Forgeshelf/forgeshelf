//! Forge clients: release listing and ranged reads of release assets.
//!
//! GitHub is the first implementation; Forgejo and GitLab come later.

mod github;
mod private;
mod range;
mod types;

pub use github::GitHub;
pub use range::HttpRangeReader;
pub use types::{
    Changed, Download, Forge, ForgeAsset, ForgeError, ForgeRelease, RateLimit, ReleaseList,
    RepoRef, RepoSummary,
};
