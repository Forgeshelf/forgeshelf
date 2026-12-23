//! Shelves: the repositories clients see, and which packages they hold.
//!
//! MVP: one `default` shelf per format that aggregates every enabled source
//! that ticked the format (`auto_include`). The model already carries
//! explicit source lists for the multi-shelf phase.

use chrono::{DateTime, Utc};
use regex::Regex;
use uuid::Uuid;

use crate::model::{Channel, PackageFormat, ShelfFormat, Visibility};
use crate::package::{IndexState, PackageSummary, ParserVersions};
use crate::release::{Asset, Release};
use crate::repository::{
    PackageMetaRepository, ReleaseRepository, Result, ShelfRepository, SourceRepository,
};
use crate::source::Source;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shelf {
    pub id: Uuid,
    pub format: ShelfFormat,
    pub slug: String,
    pub name: String,
    pub visibility: Visibility,
    /// Every enabled source with the shelf's package format, instead of an
    /// explicit list.
    pub auto_include: bool,
    /// Set for the shelf managed for one source, served at
    /// `/gh/{owner}/{repo}/{format}`; administrators manage the others.
    pub source_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// The editable fields of a shelf. Format and slug are set at creation
/// and never change: clients' addresses contain them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfInput {
    pub name: String,
    pub visibility: Visibility,
    pub auto_include: bool,
    /// Sources it publishes when not `auto_include`.
    pub source_ids: Vec<Uuid>,
}

/// A shelf managed for one source: its format, slug and source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceShelf {
    pub format: ShelfFormat,
    pub slug: String,
    pub name: String,
    pub source_id: Uuid,
}

/// Prefix of the slugs of the shelves managed for a source, which
/// administrators cannot use.
pub const SOURCE_SHELF_PREFIX: &str = "gh-";

/// Slug of the shelf managed for `owner/repo` on forge `forge_id`:
/// `gh-<owner>-<repo>`, lowercase, other characters as dashes, cut to stay
/// short, then a hash of the forge and the exact `owner/repo`: `foo.bar`
/// and `foo-bar`, `Tool` and `tool`, or one repository on two forges never
/// share one.
pub fn source_shelf_slug(forge_id: Uuid, owner: &str, repo: &str) -> String {
    use sha2::{Digest, Sha256};
    let readable: String = format!("{SOURCE_SHELF_PREFIX}{}", source_shelf_name(owner, repo))
        .chars()
        .take(31)
        .collect();
    let hash = Sha256::digest(format!("{forge_id}/{owner}/{repo}").as_bytes());
    let hex: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{hex}", readable.trim_end_matches('-'))
}

/// Name of the shelf managed for `owner/repo`: `<owner>-<repo>`, lowercase,
/// other characters as dashes.
fn source_shelf_name(owner: &str, repo: &str) -> String {
    format!("{owner}-{repo}")
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// The shelves to manage: one per enabled public source and package
/// format it publishes.
pub fn source_shelves(sources: &[Source]) -> Vec<SourceShelf> {
    let mut out = Vec::new();
    for source in sources.iter().filter(|s| s.enabled && !s.private) {
        for format in ShelfFormat::ALL.iter().copied() {
            if source.rules.formats.contains(&format.package_format()) {
                out.push(SourceShelf {
                    format,
                    slug: source_shelf_slug(source.forge_id, &source.owner, &source.repo),
                    name: source_shelf_name(&source.owner, &source.repo),
                    source_id: source.id,
                });
            }
        }
    }
    out
}

/// Whether `slug` can name a shelf: 1 to 32 lowercase letters, digits and
/// dashes, starting with a letter, outside the `gh-` prefix of the shelves
/// managed for sources.
pub fn valid_slug(slug: &str) -> bool {
    (1..=32).contains(&slug.len())
        && !slug.starts_with(SOURCE_SHELF_PREFIX)
        && slug.starts_with(|c: char| c.is_ascii_lowercase())
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// An asset a shelf channel publishes, before its header is checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected<'a> {
    pub source: &'a Source,
    pub release: &'a Release,
    pub asset: &'a Asset,
}

/// The assets `source` publishes in `channel` of a shelf of `format`, from
/// its stored releases (newest first): prereleases only in the prerelease
/// channel and if the source accepts them, the N newest releases, the
/// format and name patterns. Architectures need the parsed header: see
/// [`arch_matches`].
pub fn select<'a>(
    source: &'a Source,
    releases: &'a [Release],
    format: PackageFormat,
    channel: Channel,
) -> Vec<Selected<'a>> {
    let rules = &source.rules;
    if !source.enabled || !rules.formats.contains(&format) {
        return Vec::new();
    }
    let with_prereleases = channel == Channel::Prerelease && rules.include_prereleases;
    let include = rules
        .include_pattern
        .as_deref()
        .and_then(|p| Regex::new(p).ok());
    let exclude = rules
        .exclude_pattern
        .as_deref()
        .and_then(|p| Regex::new(p).ok());
    kept_releases(source, releases, with_prereleases)
        .flat_map(|release| {
            release
                .assets
                .iter()
                .filter(|a| a.format == format)
                .filter(|a| crate::release::safe_asset_name(&a.name))
                // The patterns pick among the forge's assets; a built
                // package was already picked by its recipe.
                .filter(|a| a.is_built() || include.as_ref().is_none_or(|re| re.is_match(&a.name)))
                .filter(|a| a.is_built() || exclude.as_ref().is_none_or(|re| !re.is_match(&a.name)))
                .map(move |asset| Selected {
                    source,
                    release,
                    asset,
                })
        })
        .collect()
}

/// The releases a source keeps, newest first: the N newest stable
/// releases and, with `with_prereleases`, the prereleases published since
/// the oldest of them. Prereleases never push stable releases out.
pub fn kept_releases<'a>(
    source: &Source,
    releases: &'a [Release],
    with_prereleases: bool,
) -> impl Iterator<Item = &'a Release> {
    let keep = source
        .rules
        .keep_releases
        .map_or(usize::MAX, |n| usize::try_from(n).unwrap_or(usize::MAX));
    let mut stable_seen = 0;
    releases
        .iter()
        .take_while(move |r| {
            let more = stable_seen < keep;
            if !r.prerelease {
                stable_seen += 1;
            }
            more
        })
        .filter(move |r| with_prereleases || !r.prerelease)
}

/// Debian and RPM names of the same architectures.
const ARCH_ALIASES: &[&[&str]] = &[
    &["amd64", "x86_64", "x86-64"],
    &["arm64", "aarch64", "arm64-v8a"],
    &["armhf", "armv7hl", "armv7l", "armeabi-v7a"],
    &["armel", "armv6hl", "armv6l"],
    &["i386", "i686", "i586", "x86"],
    &["ppc64el", "ppc64le"],
    &["all", "noarch"],
];

/// Whether a package of architecture `arch` passes the source's
/// `architectures` rule (empty: everything). Architecture-independent
/// packages always pass; an Android package lists its ABIs
/// (`arm64-v8a,armeabi-v7a`) and passes when one of them does.
pub fn arch_matches(wanted: &[String], arch: &str) -> bool {
    if arch.contains(',') {
        return arch.split(',').any(|a| arch_matches(wanted, a.trim()));
    }
    if wanted.is_empty() || matches!(arch, "all" | "noarch") {
        return true;
    }
    let family = ARCH_ALIASES
        .iter()
        .find(|names| names.iter().any(|n| n.eq_ignore_ascii_case(arch)));
    wanted.iter().any(|w| {
        w.eq_ignore_ascii_case(arch)
            || family.is_some_and(|names| names.iter().any(|n| n.eq_ignore_ascii_case(w)))
    })
}

/// A package a shelf channel publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfPackage {
    pub source_id: Uuid,
    /// The forge of the source: F-Droid links to the repository there.
    pub forge_id: Uuid,
    pub repo: String,
    pub tag: String,
    /// When the release holding the package was published.
    pub published_at: chrono::DateTime<chrono::Utc>,
    pub asset: Asset,
    pub summary: PackageSummary,
}

/// What a shelf channel holds right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShelfContent {
    pub packages: Vec<ShelfPackage>,
    /// Selected packages whose header is not indexed yet (or failed with a
    /// retry ahead): publishing waits for them, never ships a partial index.
    pub pending: usize,
    /// Selected files that are not valid packages: left out.
    pub invalid: usize,
}

impl ShelfContent {
    pub fn is_complete(&self) -> bool {
        self.pending == 0
    }

    /// Adds a selected asset given its index state.
    pub fn add(&mut self, selected: &Selected<'_>, state: IndexState) {
        match state {
            IndexState::Indexed(summary) => {
                if arch_matches(&selected.source.rules.architectures, &summary.arch) {
                    self.packages.push(ShelfPackage {
                        source_id: selected.source.id,
                        forge_id: selected.source.forge_id,
                        repo: format!("{}/{}", selected.source.owner, selected.source.repo),
                        tag: selected.release.tag.clone(),
                        published_at: selected.release.published_at,
                        asset: selected.asset.clone(),
                        summary,
                    });
                }
            }
            IndexState::Failed { retry_at: None, .. } => self.invalid += 1,
            IndexState::Pending | IndexState::Failed { .. } => self.pending += 1,
        }
    }
}

/// The sources a shelf aggregates: with `auto_include`, every public
/// source that ticked the shelf's package format; otherwise its explicit
/// list, without its source once private for a source's own shelf.
pub async fn shelf_sources(
    shelf: &Shelf,
    shelves: &dyn ShelfRepository,
    sources: &dyn SourceRepository,
) -> Result<Vec<Source>> {
    let format = shelf.format.package_format();
    let all = sources.list_sources().await?;
    if shelf.auto_include {
        return Ok(all
            .into_iter()
            .filter(|s| !s.private && s.rules.formats.contains(&format))
            .collect());
    }
    let ids = shelves.shelf_source_ids(shelf.id).await?;
    // A source's own /gh/ shelf goes once it is private: until then it
    // serves nothing, whenever the publisher deletes it.
    let managed = shelf.source_id.is_some();
    Ok(all
        .into_iter()
        .filter(|s| ids.contains(&s.id) && !(managed && s.private))
        .collect())
}

/// What a shelf channel publishes: the selected assets of its sources,
/// checked against their indexed headers.
pub async fn shelf_content(
    shelf: &Shelf,
    channel: Channel,
    versions: &ParserVersions,
    shelves: &dyn ShelfRepository,
    sources: &dyn SourceRepository,
    releases: &dyn ReleaseRepository,
    meta: &dyn PackageMetaRepository,
) -> Result<ShelfContent> {
    let format = shelf.format.package_format();
    let mut content = ShelfContent::default();
    for source in shelf_sources(shelf, shelves, sources).await? {
        let stored = releases.list_releases(source.id).await?;
        let selected = select(&source, &stored, format, channel);
        let Some(version) = versions.get(format) else {
            // No parser for the format yet: nothing can be published.
            content.pending += selected.len();
            continue;
        };
        let keys: Vec<_> = selected
            .iter()
            .map(|s| crate::package::MetaKey {
                format,
                parser_version: version,
                sha256: s.asset.sha256.clone(),
                scope: source.id,
            })
            .collect();
        let states = meta.index_states(&keys).await?;
        for (s, state) in selected.iter().zip(states) {
            content.add(s, state);
        }
    }
    content.packages.sort_by(|a, b| {
        (
            &a.summary.name,
            &a.summary.arch,
            &a.summary.version,
            &a.asset.sha256,
        )
            .cmp(&(
                &b.summary.name,
                &b.summary.arch,
                &b.summary.version,
                &b.asset.sha256,
            ))
    });
    // The same file in two releases or sources is listed once.
    content
        .packages
        .dedup_by(|a, b| a.asset.sha256 == b.asset.sha256);
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SelectionRules;

    fn source(rules: SelectionRules) -> Source {
        Source {
            id: Uuid::nil(),
            forge_id: Uuid::nil(),
            owner: "o".into(),
            repo: "r".into(),
            enabled: true,
            private: false,
            rules,
            poll_interval_secs: 3600,
            etag: None,
            last_polled_at: None,
            last_error: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn rules() -> SelectionRules {
        SelectionRules {
            formats: vec![PackageFormat::Deb],
            architectures: vec![],
            include_pattern: None,
            exclude_pattern: None,
            keep_releases: None,
            include_prereleases: true,
        }
    }

    fn asset(name: &str, format: PackageFormat) -> Asset {
        Asset {
            id: Uuid::now_v7(),
            forge_asset_id: name.into(),
            name: name.into(),
            size: 1,
            sha256: "a".repeat(64),
            sha256_claimed: false,
            download_url: String::new(),
            content_type: None,
            format,
        }
    }

    fn release(tag: &str, prerelease: bool) -> Release {
        Release {
            id: Uuid::now_v7(),
            source_id: Uuid::nil(),
            forge_release_id: tag.into(),
            tag: tag.into(),
            name: None,
            prerelease,
            published_at: Utc::now(),
            assets: vec![
                asset(&format!("tool_{tag}_amd64.deb"), PackageFormat::Deb),
                asset(&format!("tool-musl_{tag}_amd64.deb"), PackageFormat::Deb),
                asset(&format!("tool-{tag}.x86_64.rpm"), PackageFormat::Rpm),
            ],
        }
    }

    fn names(selected: &[Selected<'_>]) -> Vec<String> {
        selected.iter().map(|s| s.asset.name.clone()).collect()
    }

    fn releases() -> Vec<Release> {
        vec![
            release("v3-rc1", true),
            release("v2", false),
            release("v1", false),
        ]
    }

    #[test]
    fn prereleases_only_reach_the_prerelease_channel_when_accepted() {
        let src = source(rules());
        let rel = releases();
        let stable = select(&src, &rel, PackageFormat::Deb, Channel::Stable);
        assert_eq!(stable.len(), 4);
        assert!(stable.iter().all(|s| !s.release.prerelease));
        let pre = select(&src, &rel, PackageFormat::Deb, Channel::Prerelease);
        assert_eq!(pre.len(), 6);

        let src = source(SelectionRules {
            include_prereleases: false,
            ..rules()
        });
        assert_eq!(
            select(&src, &rel, PackageFormat::Deb, Channel::Prerelease).len(),
            4
        );
    }

    #[test]
    fn kept_releases_patterns_and_formats_apply() {
        let src = source(SelectionRules {
            keep_releases: Some(1),
            exclude_pattern: Some("musl".into()),
            ..rules()
        });
        let rel = releases();
        assert_eq!(
            names(&select(&src, &rel, PackageFormat::Deb, Channel::Stable)),
            ["tool_v2_amd64.deb"]
        );
        assert_eq!(
            names(&select(&src, &rel, PackageFormat::Deb, Channel::Prerelease)),
            ["tool_v3-rc1_amd64.deb", "tool_v2_amd64.deb"]
        );
        // The source did not tick rpm.
        assert!(select(&src, &rel, PackageFormat::Rpm, Channel::Stable).is_empty());

        let src = source(SelectionRules {
            include_pattern: Some("musl".into()),
            ..rules()
        });
        assert_eq!(
            names(&select(&src, &rel, PackageFormat::Deb, Channel::Stable)),
            ["tool-musl_v2_amd64.deb", "tool-musl_v1_amd64.deb"]
        );
    }

    #[test]
    fn nightly_prereleases_never_push_stable_releases_out() {
        let src = source(SelectionRules {
            keep_releases: Some(1),
            exclude_pattern: Some("musl".into()),
            ..rules()
        });
        let rel = vec![
            release("nightly-2", true),
            release("nightly-1", true),
            release("v2", false),
            release("v1", false),
        ];
        assert_eq!(
            names(&select(&src, &rel, PackageFormat::Deb, Channel::Stable)),
            ["tool_v2_amd64.deb"]
        );
        assert_eq!(
            names(&select(&src, &rel, PackageFormat::Deb, Channel::Prerelease)),
            [
                "tool_nightly-2_amd64.deb",
                "tool_nightly-1_amd64.deb",
                "tool_v2_amd64.deb"
            ]
        );
    }

    #[test]
    fn assets_stored_with_unsafe_names_are_left_out() {
        let mut rel = releases();
        rel[1]
            .assets
            .push(asset("x\n\nPackage: evil\n.deb", PackageFormat::Deb));
        rel[1].assets.push(asset("../x.deb", PackageFormat::Deb));
        let src = source(rules());
        let selected = select(&src, &rel, PackageFormat::Deb, Channel::Stable);
        assert_eq!(selected.len(), 4);
    }

    #[test]
    fn disabled_sources_publish_nothing() {
        let mut src = source(rules());
        src.enabled = false;
        assert!(select(&src, &releases(), PackageFormat::Deb, Channel::Stable).is_empty());
    }

    #[test]
    fn only_enabled_public_sources_get_their_own_shelves() {
        let mut public = source(rules());
        public.id = Uuid::now_v7();
        let mut private = source(rules());
        private.id = Uuid::now_v7();
        private.private = true;
        let mut disabled = source(rules());
        disabled.id = Uuid::now_v7();
        disabled.enabled = false;
        let shelves = source_shelves(&[public.clone(), private, disabled]);
        assert!(!shelves.is_empty());
        assert!(shelves.iter().all(|s| s.source_id == public.id));
        assert_eq!(
            shelves.len(),
            source_shelves(std::slice::from_ref(&public)).len()
        );
    }

    #[test]
    fn source_shelf_slugs_are_safe_and_distinct() {
        let f = Uuid::nil();
        assert_ne!(
            source_shelf_slug(f, "cli", "cli"),
            source_shelf_slug(Uuid::now_v7(), "cli", "cli"),
            "one repository on two forges"
        );
        let cli = source_shelf_slug(f, "cli", "cli");
        assert!(cli.starts_with("gh-cli-cli-") && cli.len() == 27, "{cli}");
        assert!(source_shelf_slug(f, "Sharkdp", "bat.rs_x").starts_with("gh-sharkdp-bat-rs-x-"));
        for (a, b) in [
            (("acme", "foo.bar"), ("acme", "foo-bar")),
            (("acme", "foo_bar"), ("acme", "foo-bar")),
            (("Acme", "Tool"), ("acme", "tool")),
            (("a-b", "c"), ("a", "b-c")),
        ] {
            assert_ne!(
                source_shelf_slug(f, a.0, a.1),
                source_shelf_slug(f, b.0, b.1)
            );
        }
        let a = source_shelf_slug(
            f,
            "organization-with-a-long-name",
            "project-with-a-long-name-a",
        );
        let b = source_shelf_slug(
            f,
            "organization-with-a-long-name",
            "project-with-a-long-name-b",
        );
        assert!(a.len() <= 48 && a != b, "{a} {b}");
    }

    #[test]
    fn slugs_are_short_lowercase_words() {
        for ok in ["team", "mobile-apps", "x2"] {
            assert!(valid_slug(ok), "{ok}");
        }
        for bad in [
            "",
            "Team",
            "2x",
            "a_b",
            "a/b",
            "gh-cli-cli",
            &"x".repeat(33),
        ] {
            assert!(!valid_slug(bad), "{bad}");
        }
    }

    #[test]
    fn android_abi_lists_match_when_one_abi_does() {
        let wanted = vec!["arm64".to_owned()];
        assert!(arch_matches(&wanted, "arm64-v8a,armeabi-v7a"));
        assert!(!arch_matches(&wanted, "x86,armeabi-v7a"));
        assert!(arch_matches(&["armhf".to_owned()], "armeabi-v7a"));
    }

    #[test]
    fn architectures_match_across_naming_schemes() {
        let amd64 = vec!["amd64".to_owned()];
        assert!(arch_matches(&amd64, "amd64"));
        assert!(arch_matches(&amd64, "x86_64"));
        assert!(arch_matches(&amd64, "noarch"));
        assert!(!arch_matches(&amd64, "aarch64"));
        assert!(arch_matches(&["aarch64".to_owned()], "arm64"));
        assert!(arch_matches(&[], "riscv64"));
        assert!(!arch_matches(&amd64, "musl-linux-amd64"));
    }

    #[test]
    fn content_waits_for_pending_headers_and_drops_invalid_files() {
        let src = source(SelectionRules {
            architectures: vec!["amd64".into()],
            ..rules()
        });
        let rel = releases();
        let selected = select(&src, &rel, PackageFormat::Deb, Channel::Stable);
        let summary = |arch: &str| PackageSummary {
            name: "tool".into(),
            version: "2".into(),
            arch: arch.into(),
        };
        let mut content = ShelfContent::default();
        content.add(&selected[0], IndexState::Indexed(summary("amd64")));
        content.add(&selected[1], IndexState::Indexed(summary("arm64")));
        content.add(
            &selected[2],
            IndexState::Failed {
                error: "not an ar archive".into(),
                retry_at: None,
            },
        );
        assert!(content.is_complete());
        assert_eq!((content.packages.len(), content.invalid), (1, 1));
        assert_eq!(content.packages[0].repo, "o/r");

        content.add(&selected[3], IndexState::Pending);
        assert!(!content.is_complete());
    }
}
