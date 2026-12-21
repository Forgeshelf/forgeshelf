//! Forge clients: release listing and ranged reads of release assets.
//!
//! GitHub, Forgejo, Gitea and GitLab; `ForgeSet` routes downloads to the forge
//! serving each URL.

mod anonymous;
pub mod checksums;
mod forgejo;
mod github;
mod gitlab;
mod guard;
mod origin;
mod private;
mod range;
mod set;
mod types;

pub use anonymous::Anonymous;
pub use forgejo::Forgejo;
pub use github::GitHub;
pub use gitlab::{GitLab, is_prerelease_tag};
pub use guard::{Guard, is_internal};
pub use range::HttpRangeReader;
pub use set::{ForgeEntry, ForgeSet};
pub use types::{
    Changed, Download, Forge, ForgeAsset, ForgeError, ForgeRelease, RateLimit, ReleaseList,
    RepoRef, RepoSummary,
};
