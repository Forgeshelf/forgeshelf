//! A watched repository and the rules selecting which assets to publish.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::model::PackageFormat;

pub const MIN_POLL_INTERVAL_SECS: u32 = 300;
pub const MAX_POLL_INTERVAL_SECS: u32 = 7 * 24 * 3600;
pub const DEFAULT_POLL_INTERVAL_SECS: u32 = 3600;
/// Upper bound of `keep_releases`, and the number of releases fetched when
/// it is unset.
pub const MAX_KEPT_RELEASES: u32 = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub id: Uuid,
    pub forge_id: Uuid,
    pub owner: String,
    pub repo: String,
    pub enabled: bool,
    /// Published only by the shelves that list it: neither by those
    /// gathering every source of a format nor by its own `/gh/` shelves.
    pub private: bool,
    pub rules: SelectionRules,
    pub poll_interval_secs: u32,
    pub etag: Option<String>,
    pub last_polled_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Source {
    /// Whether a poll is due at `now`: enabled, and never polled or polled
    /// at least `poll_interval_secs` ago.
    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        self.enabled
            && self.last_polled_at.is_none_or(|last| {
                now - last >= chrono::Duration::seconds(i64::from(self.poll_interval_secs))
            })
    }

    /// Releases to fetch from the forge.
    pub fn release_limit(&self) -> usize {
        self.rules.keep_releases.unwrap_or(MAX_KEPT_RELEASES) as usize
    }
}

/// Outcome of a poll, stored on the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollRecord {
    /// The forge reported no change (HTTP 304).
    Unchanged,
    /// New release list, synchronized; keep `etag` for the next poll.
    Changed { etag: Option<String> },
    /// The poll failed; the message is shown to the user.
    Failed { message: String },
}

/// Which assets of which releases a source publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionRules {
    /// At least one.
    pub formats: Vec<PackageFormat>,
    /// Empty means every architecture.
    pub architectures: Vec<String>,
    /// Regex an asset name must match, if set.
    pub include_pattern: Option<String>,
    /// Regex excluding matching asset names, if set.
    pub exclude_pattern: Option<String>,
    /// Keep only the N newest releases; None keeps up to `MAX_KEPT_RELEASES`.
    pub keep_releases: Option<u32>,
    pub include_prereleases: bool,
}

/// User input to create or replace a source; validated before any write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceInput {
    pub owner: String,
    pub repo: String,
    pub enabled: bool,
    pub private: bool,
    pub rules: SelectionRules,
    pub poll_interval_secs: u32,
}

/// A validation failure, with a message fit for the API client.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidSource(pub String);

fn valid_name(value: &str) -> bool {
    let mut chars = value.chars();
    value.len() <= 100
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Whether two `(owner, repo)` name the same repository: GitHub, GitLab and
/// Forgejo match names whatever their case, and names are ASCII.
pub fn same_repository(a: (&str, &str), b: (&str, &str)) -> bool {
    a.0.eq_ignore_ascii_case(b.0) && a.1.eq_ignore_ascii_case(b.1)
}

/// Whether `owner` and `repo` name a repository: names of letters,
/// digits, dots, dashes and underscores; `owner` may hold subgroups
/// (`group/subgroup`).
pub fn valid_repository(owner: &str, repo: &str) -> bool {
    owner.len() <= 255 && owner.split('/').all(valid_name) && valid_name(repo)
}

fn check_pattern(field: &str, pattern: Option<&str>) -> Result<(), InvalidSource> {
    match pattern {
        Some("") => Err(InvalidSource(format!("{field} must not be empty"))),
        Some(p) => regex::Regex::new(p)
            .map(|_| ())
            .map_err(|e| InvalidSource(format!("{field} is not a valid regex: {e}"))),
        None => Ok(()),
    }
}

impl SourceInput {
    /// Trim names and patterns, deduplicate lists, then check every field.
    pub fn validated(mut self) -> Result<Self, InvalidSource> {
        self.owner = self.owner.trim().to_owned();
        self.repo = self.repo.trim().trim_end_matches(".git").to_owned();
        // GitLab projects in subgroups: `group/subgroup`.
        let owner_ok = self.owner.len() <= 255 && self.owner.split('/').all(valid_name);
        if !owner_ok {
            return Err(InvalidSource("owner is not a valid name".into()));
        }
        if !valid_name(&self.repo) {
            return Err(InvalidSource("repo is not a valid name".into()));
        }

        let rules = &mut self.rules;
        rules.formats.sort_by_key(|f| f.as_str());
        rules.formats.dedup();
        if rules.formats.is_empty() {
            return Err(InvalidSource("select at least one package format".into()));
        }
        if rules.formats.contains(&PackageFormat::Raw) {
            return Err(InvalidSource(
                "raw is not a package format: describe how to package raw assets with a recipe"
                    .into(),
            ));
        }
        rules.architectures = {
            let mut archs: Vec<String> = rules
                .architectures
                .iter()
                .map(|a| a.trim().to_owned())
                .filter(|a| !a.is_empty())
                .collect();
            archs.sort();
            archs.dedup();
            archs
        };
        if rules
            .architectures
            .iter()
            .any(|a| a.len() > 32 || !a.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        {
            return Err(InvalidSource(
                "architectures must be names like amd64 or aarch64".into(),
            ));
        }
        rules.include_pattern = rules.include_pattern.take().map(|p| p.trim().to_owned());
        rules.exclude_pattern = rules.exclude_pattern.take().map(|p| p.trim().to_owned());
        check_pattern("includePattern", rules.include_pattern.as_deref())?;
        check_pattern("excludePattern", rules.exclude_pattern.as_deref())?;
        if rules
            .keep_releases
            .is_some_and(|n| n == 0 || n > MAX_KEPT_RELEASES)
        {
            return Err(InvalidSource(format!(
                "keepReleases must be between 1 and {MAX_KEPT_RELEASES}"
            )));
        }
        if !(MIN_POLL_INTERVAL_SECS..=MAX_POLL_INTERVAL_SECS).contains(&self.poll_interval_secs) {
            return Err(InvalidSource(format!(
                "pollIntervalSecs must be between {MIN_POLL_INTERVAL_SECS} and {MAX_POLL_INTERVAL_SECS}"
            )));
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> SourceInput {
        SourceInput {
            owner: " neovim ".into(),
            repo: "neovim.git".into(),
            enabled: true,
            private: false,
            rules: SelectionRules {
                formats: vec![PackageFormat::Rpm, PackageFormat::Deb, PackageFormat::Rpm],
                architectures: vec![" amd64".into(), "arm64".into(), "amd64".into(), "".into()],
                include_pattern: Some(r" linux ".into()),
                exclude_pattern: None,
                keep_releases: Some(5),
                include_prereleases: false,
            },
            poll_interval_secs: DEFAULT_POLL_INTERVAL_SECS,
        }
    }

    #[test]
    fn raw_assets_are_not_a_published_format() {
        rejects(|i| i.rules.formats = vec![PackageFormat::Raw], "recipe");
    }

    fn rejects(change: impl FnOnce(&mut SourceInput), message: &str) {
        let mut i = input();
        change(&mut i);
        let err = i.validated().unwrap_err();
        assert!(err.0.contains(message), "{err} should mention {message:?}");
    }

    #[test]
    fn normalizes_names_and_lists() {
        let v = input().validated().unwrap();
        assert_eq!((v.owner.as_str(), v.repo.as_str()), ("neovim", "neovim"));
        assert_eq!(v.rules.formats, [PackageFormat::Deb, PackageFormat::Rpm]);
        assert_eq!(v.rules.architectures, ["amd64", "arm64"]);
        assert_eq!(v.rules.include_pattern.as_deref(), Some("linux"));
    }

    #[test]
    fn a_source_is_due_once_its_interval_elapsed() {
        let now = Utc::now();
        let v = input().validated().unwrap();
        let mut source = Source {
            id: Uuid::nil(),
            forge_id: Uuid::nil(),
            owner: v.owner,
            repo: v.repo,
            enabled: true,
            private: false,
            rules: v.rules,
            poll_interval_secs: 3600,
            etag: None,
            last_polled_at: None,
            last_error: None,
            created_at: now,
            updated_at: now,
        };
        assert!(source.is_due(now), "never polled");
        source.last_polled_at = Some(now - chrono::Duration::minutes(59));
        assert!(!source.is_due(now));
        source.last_polled_at = Some(now - chrono::Duration::minutes(60));
        assert!(source.is_due(now));
        source.enabled = false;
        assert!(!source.is_due(now), "disabled");
        assert_eq!(source.release_limit(), 5);
    }

    #[test]
    fn rejects_invalid_fields() {
        rejects(|i| i.owner = "neo vim".into(), "owner");
        rejects(|i| i.repo = "../etc".into(), "repo");
        rejects(|i| i.rules.formats.clear(), "at least one");
        rejects(
            |i| i.rules.architectures = vec!["x86-64; rm".into()],
            "architectures",
        );
        rejects(
            |i| i.rules.include_pattern = Some("(".into()),
            "includePattern",
        );
        rejects(
            |i| i.rules.exclude_pattern = Some(" ".into()),
            "excludePattern",
        );
        rejects(|i| i.rules.keep_releases = Some(0), "keepReleases");
        rejects(|i| i.poll_interval_secs = 60, "pollIntervalSecs");
    }
}
