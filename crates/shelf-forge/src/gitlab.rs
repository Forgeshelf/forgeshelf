//! GitLab API v4 client (gitlab.com and self-managed instances).
//!
//! Release files are links. Their size and SHA-256 come from the generic
//! package registry when a link points at it; otherwise the size comes
//! from a `HEAD` request and the SHA-256 from the checksum files of the
//! release. The token goes as `Authorization: Bearer`, which never
//! follows a redirect to another host; ranged reads never send it to the
//! URL such a redirect landed on either. GitLab has no prerelease flag: a
//! tag with a semver pre-release part (`v2.0.0-rc.1`, `1.0-beta`) marks
//! one. Upcoming releases (dated in the future) are left out, like drafts.
//! Projects in subgroups have an owner such as `group/subgroup`.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue};
use reqwest::{Client, StatusCode, Url};
use serde::Deserialize;
use shelf_core::model::ForgeKind;
use shelf_core::range::RangeReader;

use crate::checksums;
use crate::guard::Guard;
use crate::origin::Origin;
use crate::range::HttpRangeReader;
use crate::types::{
    Changed, Download, Forge, ForgeAsset, ForgeError, ForgeRelease, RateLimit, ReleaseList,
    RepoRef, RepoSummary,
};

const PAGE: usize = 50;
const MAX_RELEASES: usize = 1000;

pub struct GitLab {
    api: Client,
    downloads: Client,
    anonymous: Client,
    base_url: String,
    /// Scheme, host and port the token may go to.
    origin: Origin,
    /// Keeps downloads off internal addresses but the forge's.
    guard: Guard,
    /// Keeps anonymous downloads off internal addresses, the forge's too.
    anonymous_guard: Guard,
    /// Size and SHA-256 of release files, by URL: looked up once.
    files: Mutex<HashMap<String, (u64, Option<String>)>>,
    /// Parsed checksum files, by URL.
    checksum_files: Mutex<HashMap<String, HashMap<String, String>>>,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    name: Option<String>,
    released_at: Option<DateTime<Utc>>,
    #[serde(default)]
    upcoming_release: bool,
    #[serde(default)]
    assets: ApiAssets,
    #[serde(rename = "_links", default)]
    links: ApiReleaseLinks,
}

#[derive(Deserialize, Default)]
struct ApiReleaseLinks {
    #[serde(rename = "self")]
    page: Option<String>,
}

#[derive(Deserialize, Default)]
struct ApiAssets {
    #[serde(default)]
    links: Vec<ApiLink>,
}

#[derive(Deserialize)]
struct ApiLink {
    id: u64,
    name: String,
    url: String,
    direct_asset_url: Option<String>,
}

#[derive(Deserialize)]
struct ApiPackage {
    id: u64,
}

#[derive(Deserialize)]
struct ApiPackageFile {
    file_name: String,
    size: u64,
    file_sha256: Option<String>,
}

#[derive(Deserialize)]
struct ApiProject {
    path_with_namespace: String,
    description: Option<String>,
    #[serde(default)]
    star_count: u64,
    visibility: Option<String>,
}

/// `{project}/packages/generic/{name}/{version}/{file}` of a generic
/// package URL on this instance.
struct GenericFile {
    project: String,
    name: String,
    version: String,
    file: String,
}

impl GitLab {
    /// `base_url`: the web root (`https://gitlab.com`); the API is at
    /// `{base_url}/api/v4`.
    pub fn new(base_url: &str, token: Option<String>) -> Result<Self, ForgeError> {
        Self::with_guard(base_url, token, Guard::for_forge(base_url))
    }

    /// Like `new`, with the hosts exempt from the internal-address check
    /// given: tests whose servers all listen on the loopback.
    pub fn with_guard(
        base_url: &str,
        token: Option<String>,
        guard: Guard,
    ) -> Result<Self, ForgeError> {
        let base_url = base_url.trim_end_matches('/').to_owned();
        let origin = Origin::parse(&base_url)
            .ok_or_else(|| ForgeError::Decode(format!("invalid forge address {base_url}")))?;
        let mut headers = HeaderMap::new();
        if let Some(token) = token.filter(|t| !t.is_empty()) {
            // `Authorization`, not `PRIVATE-TOKEN`: reqwest drops it when a
            // redirect leaves the host (object storage, a link elsewhere).
            let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| ForgeError::Decode("invalid token".into()))?;
            value.set_sensitive(true);
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
        let anonymous_guard = guard.without_forge();
        let build = |guard: &Guard, headers: HeaderMap, overall: bool| {
            let builder = guard
                .client()
                .default_headers(headers)
                .connect_timeout(std::time::Duration::from_secs(10));
            let builder = if overall {
                builder.timeout(std::time::Duration::from_secs(30))
            } else {
                builder.read_timeout(std::time::Duration::from_secs(60))
            };
            builder
                .build()
                .map_err(|e| ForgeError::Network(e.to_string()))
        };
        Ok(Self {
            api: build(&guard, headers.clone(), true)?,
            downloads: build(&guard, headers, false)?,
            anonymous: build(&anonymous_guard, HeaderMap::new(), false)?,
            base_url,
            origin,
            guard: guard.clone(),
            anonymous_guard,
            files: Mutex::default(),
            checksum_files: Mutex::default(),
        })
    }

    fn client_for(&self, url: &str) -> (&Client, &Guard) {
        if self.serves(url) {
            (&self.downloads, &self.guard)
        } else {
            (&self.anonymous, &self.anonymous_guard)
        }
    }

    fn api_url(&self, path: &str) -> String {
        format!("{}/api/v4{path}", self.base_url)
    }

    async fn get(&self, url: &str) -> Result<reqwest::Response, ForgeError> {
        let resp = self
            .api
            .get(url)
            .header(ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| ForgeError::Network(e.without_url().to_string()))?;
        check_status(resp.status(), resp.headers())?;
        Ok(resp)
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, ForgeError> {
        self.get(url)
            .await?
            .json()
            .await
            .map_err(|e| ForgeError::Decode(e.without_url().to_string()))
    }

    /// The generic package file a URL of this instance points at.
    fn generic_file(&self, url: &str) -> Option<GenericFile> {
        if !self.serves(url) {
            return None;
        }
        let parsed = Url::parse(url).ok()?;
        let path = parsed.path();
        let rest = path.split_once("/api/v4/projects/")?.1;
        let (project, rest) = rest.split_once("/packages/generic/")?;
        let mut parts = rest.splitn(3, '/');
        Some(GenericFile {
            project: project.to_owned(),
            name: parts.next()?.to_owned(),
            version: parts.next()?.to_owned(),
            file: parts.next()?.to_owned(),
        })
    }

    /// Size and SHA-256 of the file behind `url`, once per URL.
    async fn file_info(&self, url: &str) -> Option<(u64, Option<String>)> {
        if let Some(known) = self.files.lock().expect("files lock").get(url) {
            return Some(known.clone());
        }
        let info = match self.generic_file(url) {
            Some(generic) => self.package_file(&generic).await,
            None => None,
        };
        let info = match info {
            Some(info) => Some(info),
            None => self.head_size(url).await.map(|size| (size, None)),
        };
        if let Some(info) = &info {
            self.files
                .lock()
                .expect("files lock")
                .insert(url.to_owned(), info.clone());
        }
        info
    }

    async fn package_file(&self, generic: &GenericFile) -> Option<(u64, Option<String>)> {
        let mut url =
            Url::parse(&self.api_url(&format!("/projects/{}/packages", generic.project))).ok()?;
        url.query_pairs_mut()
            .append_pair("package_type", "generic")
            .append_pair("package_name", &generic.name)
            .append_pair("package_version", &generic.version);
        let packages: Vec<ApiPackage> = self.get_json(url.as_str()).await.ok()?;
        for package in packages {
            let files: Vec<ApiPackageFile> = self
                .get_json(&self.api_url(&format!(
                    "/projects/{}/packages/{}/package_files?per_page=100",
                    generic.project, package.id
                )))
                .await
                .ok()?;
            let file_name = percent_decode(&generic.file);
            if let Some(file) = files.into_iter().rev().find(|f| f.file_name == file_name) {
                let sha = file
                    .file_sha256
                    .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                    .map(|h| h.to_ascii_lowercase());
                return Some((file.size, sha));
            }
        }
        None
    }

    async fn head_size(&self, url: &str) -> Option<u64> {
        let (client, guard) = self.client_for(url);
        guard.check(url).ok()?;
        let resp = client
            .head(url)
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.headers()
            .get(reqwest::header::CONTENT_LENGTH)?
            .to_str()
            .ok()?
            .parse()
            .ok()
    }

    async fn checksum_file(&self, name: &str, url: &str) -> Option<HashMap<String, String>> {
        if let Some(parsed) = self.checksum_files.lock().expect("checksum lock").get(url) {
            return Some(parsed.clone());
        }
        let (client, guard) = self.client_for(url);
        let text = checksums::read_capped(client, guard, url).await.ok()?;
        let parsed = checksums::parse(name, &text);
        self.checksum_files
            .lock()
            .expect("checksum lock")
            .insert(url.to_owned(), parsed.clone());
        Some(parsed)
    }
}

#[async_trait]
impl Forge for GitLab {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Gitlab
    }

    fn serves(&self, url: &str) -> bool {
        self.origin.contains(url)
    }

    async fn list_releases(
        &self,
        repo: &RepoRef,
        _etag: Option<&str>,
        max_releases: usize,
    ) -> Result<ReleaseList, ForgeError> {
        let project = project_id(repo);
        let now = Utc::now();
        let mut api_releases = Vec::new();
        let mut stable = 0;
        let mut rate_limit = None;
        for page in 1.. {
            let resp = self
                .get(&self.api_url(&format!(
                    "/projects/{project}/releases?per_page={PAGE}&page={page}&order_by=released_at&sort=desc"
                )))
                .await?;
            rate_limit = parse_rate_limit(resp.headers()).or(rate_limit);
            let batch: Vec<ApiRelease> = resp
                .json()
                .await
                .map_err(|e| ForgeError::Decode(e.without_url().to_string()))?;
            let last = batch.len() < PAGE;
            for release in batch {
                let Some(at) = release
                    .released_at
                    .filter(|at| *at <= now && !release.upcoming_release)
                else {
                    continue;
                };
                let prerelease = is_prerelease_tag(&release.tag_name);
                if !prerelease {
                    stable += 1;
                }
                api_releases.push((release, at, prerelease));
                if stable >= max_releases.max(1) {
                    break;
                }
            }
            if last || stable >= max_releases.max(1) || api_releases.len() >= MAX_RELEASES {
                break;
            }
        }
        api_releases.truncate(MAX_RELEASES);

        let mut releases = Vec::with_capacity(api_releases.len());
        for (release, published_at, prerelease) in api_releases {
            let mut files = Vec::new();
            let mut assets = Vec::new();
            for link in release.assets.links {
                let url = link
                    .direct_asset_url
                    .clone()
                    .unwrap_or_else(|| link.url.clone());
                if checksums::is_checksum_file(&link.name) {
                    if let Some(parsed) = self.checksum_file(&link.name, &url).await {
                        files.push(parsed);
                    }
                    continue;
                }
                // The package registry knows the file behind `url`, not
                // behind the release's permalink.
                let Some((size, sha256)) = self.file_info(&link.url).await else {
                    log::warn!("{repo}: size of {} unknown, left out", link.name);
                    continue;
                };
                assets.push(ForgeAsset {
                    id: link.id.to_string(),
                    name: link.name,
                    size,
                    sha256,
                    download_url: url,
                    content_type: None,
                });
            }
            checksums::fill(&mut assets, &files);
            releases.push(ForgeRelease {
                id: release.tag_name.clone(),
                name: release.name.filter(|n| !n.is_empty()),
                tag: release.tag_name,
                prerelease,
                published_at,
                assets,
                url: release.links.page.clone(),
            });
        }
        Ok(ReleaseList {
            releases: Changed::Modified {
                value: releases,
                etag: None,
            },
            rate_limit,
        })
    }

    fn range_reader(&self, download_url: &str) -> Box<dyn RangeReader> {
        Box::new(
            HttpRangeReader::new(
                self.anonymous.clone(),
                self.anonymous_guard.clone(),
                download_url,
            )
            .with_credentials(
                self.downloads.clone(),
                self.guard.clone(),
                self.origin.clone(),
            ),
        )
    }

    async fn download(&self, download_url: &str) -> Result<Download, ForgeError> {
        let (client, guard) = self.client_for(download_url);
        crate::anonymous::stream(client, guard, download_url).await
    }

    async fn search_repositories(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<RepoSummary>, ForgeError> {
        let q = query.trim();
        let (owner, name) = match q.rsplit_once('/') {
            Some((o, n)) => (Some(o.trim()), n.trim()),
            None => (None, q),
        };
        if name.is_empty() {
            return Ok(Vec::new());
        }
        let mut url = Url::parse(&self.api_url("/projects"))
            .map_err(|e| ForgeError::Decode(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("search", name)
            .append_pair("per_page", &limit.clamp(1, 50).to_string())
            .append_pair("order_by", "star_count")
            .append_pair("simple", "true");
        let found: Vec<ApiProject> = self.get_json(url.as_str()).await?;
        Ok(found
            .into_iter()
            .filter_map(|p| {
                let (namespace, repo) = p.path_with_namespace.rsplit_once('/')?;
                owner
                    .is_none_or(|o| namespace.eq_ignore_ascii_case(o))
                    .then(|| RepoSummary {
                        owner: namespace.to_owned(),
                        repo: repo.to_owned(),
                        description: p.description.filter(|d| !d.trim().is_empty()),
                        stars: p.star_count,
                        private: p.visibility.as_deref() == Some("private"),
                    })
            })
            .collect())
    }
}

/// The URL-encoded path of a project, as the API takes it.
fn project_id(repo: &RepoRef) -> String {
    format!("{}/{}", repo.owner, repo.repo)
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A semver pre-release part, or the usual words after a dash or a dot.
pub fn is_prerelease_tag(tag: &str) -> bool {
    let lower = tag.to_ascii_lowercase();
    let version = lower.trim_start_matches('v');
    [
        "alpha", "beta", "rc", "pre", "dev", "nightly", "snapshot", "preview", "canary",
    ]
    .iter()
    .any(|word| {
        version.match_indices(word).any(|(i, _)| {
            i == 0
                || matches!(version.as_bytes()[i - 1], b'-' | b'.' | b'_' | b'+' | b'~')
                || version.as_bytes()[i - 1].is_ascii_digit()
        })
    })
}

fn check_status(status: StatusCode, headers: &HeaderMap) -> Result<(), ForgeError> {
    match status {
        s if s.is_success() => Ok(()),
        StatusCode::NOT_FOUND | StatusCode::FORBIDDEN => Err(ForgeError::NotFound),
        StatusCode::UNAUTHORIZED => Err(ForgeError::Unauthorized),
        StatusCode::TOO_MANY_REQUESTS => Err(ForgeError::RateLimited {
            reset_at: parse_rate_limit(headers)
                .map(|r| r.reset_at)
                .unwrap_or_else(|| Utc::now() + chrono::Duration::minutes(1)),
        }),
        other => Err(ForgeError::Status {
            status: other.as_u16(),
        }),
    }
}

fn parse_rate_limit(headers: &HeaderMap) -> Option<RateLimit> {
    let get = |name: &str| -> Option<i64> { headers.get(name)?.to_str().ok()?.trim().parse().ok() };
    let remaining = get("ratelimit-remaining")?;
    let reset = get("ratelimit-reset")?;
    Some(RateLimit {
        remaining: u32::try_from(remaining).unwrap_or(0),
        reset_at: Utc.timestamp_opt(reset, 0).single()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prerelease_tags_are_recognized() {
        for yes in [
            "v2.0.0-rc.1",
            "1.0-beta",
            "v3.1.0-alpha2",
            "2.0.0rc1",
            "v1.2.3+dev",
            "nightly-2026",
        ] {
            assert!(is_prerelease_tag(yes), "{yes}");
        }
        for no in ["v2.0.0", "1.4.1", "release-2026.11", "v10"] {
            assert!(!is_prerelease_tag(no), "{no}");
        }
    }

    #[test]
    fn projects_are_encoded_with_their_groups() {
        assert_eq!(
            project_id(&RepoRef::new("group/sub", "tool")),
            "group%2Fsub%2Ftool"
        );
        assert_eq!(percent_decode("tool%201.0.deb"), "tool 1.0.deb");
    }
}
