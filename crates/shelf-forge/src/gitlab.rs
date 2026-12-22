//! GitLab API v4 client (gitlab.com and self-managed instances).
//!
//! Release files are links. Their size and SHA-256 come from the generic
//! package registry when a link points at it; otherwise the size comes
//! from a `HEAD` request and the SHA-256 from the checksum files of the
//! release. The token goes as `Authorization: Bearer`, which never
//! follows a redirect to another host, and only to the files of the
//! source's own project: release links are free text, and may name any
//! project of the instance. Ranged reads never send it to the URL a
//! redirect landed on elsewhere. GitLab has no prerelease flag: a tag with
//! a semver pre-release part (`v2.0.0-rc.1`, `1.0-beta`) marks one.
//! Upcoming releases (dated in the future) are left out, like drafts.
//! Projects in subgroups have an owner such as `group/subgroup`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue};
use reqwest::{Client, ClientBuilder, StatusCode, Url};
use serde::Deserialize;
use shelf_core::model::ForgeKind;
use shelf_core::range::{RangeError, RangeReader};

use crate::checksums;
use crate::guard::Guard;
use crate::origin::Origin;
use crate::range::HttpRangeReader;
use crate::types::{
    Changed, Download, Forge, ForgeAsset, ForgeError, ForgeRelease, RateLimit, ReleaseList,
    RepoRef, RepoSummary, SourceOrigin,
};

const PAGE: usize = 50;
const MAX_RELEASES: usize = 1000;

pub struct GitLab {
    api: Client,
    /// With the token: files of a source's own project only.
    downloads: Client,
    anonymous: Client,
    base_url: String,
    /// Scheme, host and port the token may go to.
    origin: Origin,
    /// Keeps downloads off internal addresses but the forge's.
    guard: Guard,
    /// Keeps anonymous downloads off internal addresses, the forge's too.
    anonymous_guard: Guard,
    projects: Projects,
    /// Size and SHA-256 of release files, by project and URL: looked up once.
    files: Mutex<HashMap<(String, String), FileInfo>>,
    /// Parsed checksum files, by project and URL.
    checksum_files: Mutex<HashMap<(String, String), HashMap<String, String>>>,
}

/// Size and SHA-256 of a release file.
type FileInfo = (u64, Option<String>);

/// A project of the instance, as a URL names it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProjectRef {
    /// `group/sub/name`, lower case: GitLab paths ignore case.
    Path(String),
    Id(u64),
}

#[derive(Deserialize)]
struct ApiProjectId {
    id: u64,
}

/// Which project a URL belongs to: the token only goes to the files of
/// the source's own project, and only follows redirects that stay in it.
#[derive(Clone)]
struct Projects {
    base: Url,
    api: Client,
    /// Numeric ids learnt from the API, by path: release links often name
    /// their project by id.
    ids: Arc<Mutex<HashMap<String, u64>>>,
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

impl Projects {
    fn id(&self, project: &ProjectRef) -> Option<u64> {
        match project {
            ProjectRef::Id(id) => Some(*id),
            ProjectRef::Path(path) => self
                .ids
                .lock()
                .expect("project ids lock")
                .get(path)
                .copied(),
        }
    }

    fn same(&self, a: &ProjectRef, b: &ProjectRef) -> bool {
        a == b || self.id(a).is_some_and(|id| self.id(b) == Some(id))
    }

    /// Whether `url` is a file of `repo`'s project on this instance.
    fn owns(&self, repo: &RepoRef, url: &str) -> bool {
        Url::parse(url).is_ok_and(|url| {
            url.scheme() == self.base.scheme()
                && url.host_str() == self.base.host_str()
                && url.port_or_known_default() == self.base.port_or_known_default()
                && project_of(url.path())
                    .is_some_and(|p| self.same(&p, &ProjectRef::Path(repo_path(repo))))
        })
    }

    /// Whether a request with the token may follow a redirect from `first`
    /// to `next`: to another host (reqwest drops the token), or within the
    /// project it started in.
    fn hop_allowed(&self, first: &Url, next: &Url) -> bool {
        if next.host_str() != self.base.host_str() {
            return true;
        }
        match (project_of(first.path()), project_of(next.path())) {
            (Some(a), Some(b)) => self.same(&a, &b),
            _ => false,
        }
    }

    /// Learns the numeric id of `repo`'s project, once.
    async fn learn(&self, repo: &RepoRef) {
        let path = repo_path(repo);
        if self
            .ids
            .lock()
            .expect("project ids lock")
            .contains_key(&path)
        {
            return;
        }
        let url = format!(
            "{}/api/v4/projects/{}",
            self.base.as_str().trim_end_matches('/'),
            project_id(repo)
        );
        let found = async {
            let resp = self
                .api
                .get(&url)
                .header(ACCEPT, "application/json")
                .send()
                .await
                .map_err(|e| ForgeError::Network(e.without_url().to_string()))?;
            check_status(resp.status(), resp.headers())?;
            resp.json::<ApiProjectId>()
                .await
                .map_err(|e| ForgeError::Decode(e.without_url().to_string()))
        }
        .await;
        match found {
            Ok(project) => {
                self.ids
                    .lock()
                    .expect("project ids lock")
                    .insert(path, project.id);
            }
            Err(e) => log::debug!("{repo}: project id unknown: {e}"),
        }
    }
}

/// The project a path of the instance names: API paths by path or id,
/// web paths before their `/-/` (or `/uploads/`), upload paths by id.
fn project_of(path: &str) -> Option<ProjectRef> {
    if let Some(rest) = path.strip_prefix("/api/v4/projects/") {
        let raw = rest.split('/').next().filter(|s| !s.is_empty())?;
        let decoded = percent_decode(raw);
        return Some(match decoded.parse() {
            Ok(id) => ProjectRef::Id(id),
            Err(_) => ProjectRef::Path(decoded.to_ascii_lowercase()),
        });
    }
    if let Some(rest) = path.strip_prefix("/-/project/") {
        return rest.split('/').next()?.parse().ok().map(ProjectRef::Id);
    }
    let (project, _) = path
        .split_once("/-/")
        .or_else(|| path.split_once("/uploads/"))?;
    let project = percent_decode(project.trim_start_matches('/')).to_ascii_lowercase();
    project.contains('/').then_some(ProjectRef::Path(project))
}

fn repo_path(repo: &RepoRef) -> String {
    format!("{}/{}", repo.owner, repo.repo).to_ascii_lowercase()
}

/// Ranged reads of a release file, once the project's id is known: only
/// then is it clear whether the token goes with them.
struct ProjectRange {
    projects: Projects,
    repo: RepoRef,
    url: String,
    downloads: Client,
    anonymous: Client,
    guard: Guard,
    anonymous_guard: Guard,
    origin: Origin,
    reader: tokio::sync::OnceCell<HttpRangeReader>,
}

#[async_trait]
impl RangeReader for ProjectRange {
    async fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>, RangeError> {
        let reader = self
            .reader
            .get_or_init(|| async {
                self.projects.learn(&self.repo).await;
                let reader = HttpRangeReader::new(
                    self.anonymous.clone(),
                    self.anonymous_guard.clone(),
                    self.url.clone(),
                );
                if self.projects.owns(&self.repo, &self.url) {
                    reader.with_credentials(
                        self.downloads.clone(),
                        self.guard.clone(),
                        self.origin.clone(),
                    )
                } else {
                    reader
                }
            })
            .await;
        reader.read_at(offset, len).await
    }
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
        let build = |builder: ClientBuilder, headers: HeaderMap, overall: bool| {
            let builder = builder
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
        let api = build(guard.client(), headers.clone(), true)?;
        let projects = Projects {
            base: Url::parse(&base_url).map_err(|e| ForgeError::Decode(e.to_string()))?,
            api: api.clone(),
            ids: Arc::default(),
        };
        let hops = projects.clone();
        Ok(Self {
            api,
            downloads: build(
                guard.client_following(move |first, next| hops.hop_allowed(first, next)),
                headers,
                false,
            )?,
            anonymous: build(anonymous_guard.client(), HeaderMap::new(), false)?,
            base_url,
            origin,
            guard: guard.clone(),
            anonymous_guard,
            projects,
            files: Mutex::default(),
            checksum_files: Mutex::default(),
        })
    }

    fn client_for(&self, repo: &RepoRef, url: &str) -> (&Client, &Guard) {
        if self.projects.owns(repo, url) {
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

    /// Size and SHA-256 of the file behind `url`, once per project and
    /// URL. The package registry is asked about `repo`'s own files only.
    async fn file_info(&self, repo: &RepoRef, url: &str) -> Option<(u64, Option<String>)> {
        let key = (repo_path(repo), url.to_owned());
        if let Some(known) = self.files.lock().expect("files lock").get(&key) {
            return Some(known.clone());
        }
        let info = match self
            .generic_file(url)
            .filter(|_| self.projects.owns(repo, url))
        {
            Some(generic) => self.package_file(&generic).await,
            None => None,
        };
        let info = match info {
            Some(info) => Some(info),
            None => self.head_size(repo, url).await.map(|size| (size, None)),
        };
        if let Some(info) = &info {
            self.files
                .lock()
                .expect("files lock")
                .insert(key, info.clone());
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

    async fn head_size(&self, repo: &RepoRef, url: &str) -> Option<u64> {
        let (client, guard) = self.client_for(repo, url);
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

    async fn checksum_file(
        &self,
        repo: &RepoRef,
        name: &str,
        url: &str,
    ) -> Option<HashMap<String, String>> {
        let key = (repo_path(repo), url.to_owned());
        if let Some(parsed) = self.checksum_files.lock().expect("checksum lock").get(&key) {
            return Some(parsed.clone());
        }
        let (client, guard) = self.client_for(repo, url);
        let text = checksums::read_capped(client, guard, url).await.ok()?;
        let parsed = checksums::parse(name, &text);
        self.checksum_files
            .lock()
            .expect("checksum lock")
            .insert(key, parsed.clone());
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
        self.projects.learn(repo).await;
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
                    if let Some(parsed) = self.checksum_file(repo, &link.name, &url).await {
                        files.push(parsed);
                    }
                    continue;
                }
                // The package registry knows the file behind `url`, not
                // behind the release's permalink.
                let Some((size, sha256)) = self.file_info(repo, &link.url).await else {
                    log::warn!("{repo}: size of {} unknown, left out", link.name);
                    continue;
                };
                assets.push(ForgeAsset {
                    id: link.id.to_string(),
                    name: link.name,
                    size,
                    sha256,
                    sha256_claimed: false,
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

    fn range_reader(&self, origin: &SourceOrigin, download_url: &str) -> Box<dyn RangeReader> {
        Box::new(ProjectRange {
            projects: self.projects.clone(),
            repo: origin.repo.clone(),
            url: download_url.to_owned(),
            downloads: self.downloads.clone(),
            anonymous: self.anonymous.clone(),
            guard: self.guard.clone(),
            anonymous_guard: self.anonymous_guard.clone(),
            origin: self.origin.clone(),
            reader: tokio::sync::OnceCell::new(),
        })
    }

    async fn download(
        &self,
        origin: &SourceOrigin,
        download_url: &str,
    ) -> Result<Download, ForgeError> {
        self.projects.learn(&origin.repo).await;
        let (client, guard) = self.client_for(&origin.repo, download_url);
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

    fn scope(base: &str, ids: &[(&str, u64)]) -> Projects {
        Projects {
            base: Url::parse(base).unwrap(),
            api: Client::new(),
            ids: Arc::new(Mutex::new(
                ids.iter().map(|(p, id)| ((*p).to_owned(), *id)).collect(),
            )),
        }
    }

    #[test]
    fn urls_name_their_project() {
        let path = |p: &str| Some(ProjectRef::Path(p.into()));
        assert_eq!(
            project_of("/Group/Sub/Tool/-/releases/v1/downloads/x.deb"),
            path("group/sub/tool")
        );
        assert_eq!(project_of("/g/p/uploads/abc/x.deb"), path("g/p"));
        assert_eq!(
            project_of("/api/v4/projects/g%2Fp/packages/generic/t/1/x.deb"),
            path("g/p")
        );
        assert_eq!(
            project_of("/api/v4/projects/42/packages/generic/t/1/x.deb"),
            Some(ProjectRef::Id(42))
        );
        assert_eq!(
            project_of("/-/project/42/uploads/abc/x.deb"),
            Some(ProjectRef::Id(42))
        );
        for none in [
            "/x.deb",
            "/p/-/raw/x",
            "/api/v4/projects/",
            "/g/p/raw/main/x",
        ] {
            assert_eq!(project_of(none), None, "{none}");
        }
    }

    #[test]
    fn the_token_goes_to_the_source_s_own_project_only() {
        let projects = scope("https://gitlab.example", &[("g/p", 42)]);
        let repo = RepoRef::new("G", "P");
        for own in [
            "https://gitlab.example/g/p/-/releases/v1/downloads/x.deb",
            "https://gitlab.example/api/v4/projects/42/packages/generic/t/1/x.deb",
            "https://gitlab.example/api/v4/projects/g%2Fp/packages/generic/t/1/x.deb",
            "https://gitlab.example:443/-/project/42/uploads/abc/x.deb",
        ] {
            assert!(projects.owns(&repo, own), "{own}");
        }
        for foreign in [
            "https://gitlab.example/g/other/-/releases/v1/downloads/x.deb",
            "https://gitlab.example/api/v4/projects/43/packages/generic/t/1/x.deb",
            "https://gitlab.example/g/p/../other/-/raw/main/x.deb",
            "https://gitlab.example/api/v4/projects/g%2Fp%2F..%2Fother/packages/generic/t/1/x",
            "http://gitlab.example/g/p/-/releases/v1/downloads/x.deb",
            "https://gitlab.example:8443/g/p/-/releases/v1/downloads/x.deb",
            "https://github.com/g/p/-/releases/v1/downloads/x.deb",
        ] {
            assert!(!projects.owns(&repo, foreign), "{foreign}");
        }
        // An id not learnt yet is nobody's.
        let unknown = scope("https://gitlab.example", &[]);
        assert!(!unknown.owns(
            &repo,
            "https://gitlab.example/api/v4/projects/42/packages/generic/t/1/x.deb"
        ));
    }

    #[test]
    fn redirects_with_the_token_stay_in_the_project() {
        let projects = scope("https://gitlab.example", &[("g/p", 42)]);
        let url = |s: &str| Url::parse(s).unwrap();
        let first = url("https://gitlab.example/g/p/-/releases/v1/downloads/x.deb");
        for allowed in [
            "https://gitlab.example/api/v4/projects/42/packages/generic/t/1/x.deb",
            "https://gitlab.example/g/p/-/package_files/7/download",
            "https://storage.example/bucket/x.deb",
        ] {
            assert!(projects.hop_allowed(&first, &url(allowed)), "{allowed}");
        }
        for refused in [
            "https://gitlab.example/api/v4/projects/43/packages/generic/t/1/x.deb",
            "https://gitlab.example/other/private/-/raw/main/secret.deb",
            "https://gitlab.example/users/sign_in",
        ] {
            assert!(!projects.hop_allowed(&first, &url(refused)), "{refused}");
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
