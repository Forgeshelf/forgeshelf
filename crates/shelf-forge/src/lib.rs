//! Forge clients: release listing and asset download URLs.
//!
//! GitHub is the first implementation; Forgejo and GitLab come later.

mod github;
mod types;

pub use github::GitHub;
pub use types::{
    Changed, Forge, ForgeAsset, ForgeError, ForgeRelease, RateLimit, ReleaseList, RepoRef,
};
