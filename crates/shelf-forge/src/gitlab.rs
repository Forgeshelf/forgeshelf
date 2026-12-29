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
/// Pages read at most: a server answering full pages of upcoming
/// releases, or the same page whatever is asked, must not be read forever.
const MAX_PAGES: usize = 2 * MAX_RELEASES / PAGE;

pub struct GitLab {
    api: Client,
    clients: Clients,
    base_url: String,
    projects: Projects,
    /// Size and SHA-256 of release files, by project and URL: looked up once.
    files: Mutex<crate::body::Memo<FileInfo>>,
    /// Parsed checksum files, by project and URL.
    checksum_files: Mutex<crate::body::Memo<HashMap<String, String>>>,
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

/// `{name}/{version}/{file}` of a generic package URL.
struct GenericFile {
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

    /// The path of `url` below the instance's root (which may live in a
    /// subdirectory), when `url` is on the instance.
    fn relative<'u>(&self, url: &'u Url) -> Option<&'u str> {
        if url.scheme() != self.base.scheme()
            || url.host_str() != self.base.host_str()
            || url.port_or_known_default() != self.base.port_or_known_default()
        {
            return None;
        }
        let path = url
            .path()
            .strip_prefix(self.base.path().trim_end_matches('/'))?;
        path.starts_with('/').then_some(path)
    }

    /// The project whose file `url` is, on this instance.
    fn file_of(&self, url: &Url) -> Option<ProjectRef> {
        file_route(self.relative(url)?, url.query())
    }

    /// Whether `url` is a file of `repo`'s project on this instance.
    fn owns(&self, repo: &RepoRef, url: &str) -> bool {
        Url::parse(url).is_ok_and(|url| {
            self.file_of(&url)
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
        match (self.file_of(first), self.file_of(next)) {
            (Some(a), Some(b)) => self.same(&a, &b),
            _ => false,
        }
    }

    /// Learns the id of `repo`'s project unless known, or again when
    /// `again`: a renamed project's path may be taken by another one. The
    /// id known stays until a new one is read.
    async fn learn(&self, repo: &RepoRef, again: bool) {
        let path = repo_path(repo);
        if !again
            && self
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
            crate::body::json::<ApiProjectId>(resp).await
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

/// Whether `query` only holds parameters named in `allowed`. Rack also
/// splits parameters on `;`: a query holding one is refused.
fn query_only(query: Option<&str>, allowed: &[&str]) -> bool {
    query.is_none_or(|q| {
        q.is_empty()
            || !q.contains(';')
                && q.split('&').all(|pair| {
                    let name = pair.split_once('=').map_or(pair, |(name, _)| name);
                    allowed.contains(&name)
                })
    })
}

/// Whether `rest` is a job's artifacts: on the web
/// `jobs/<id>/artifacts/raw/…` or `jobs/<id>/artifacts/download`, through
/// the API `jobs/<id>/artifacts` or `jobs/<id>/artifacts/…`.
fn job_artifact(rest: &str, api: bool) -> bool {
    let Some((id, rest)) = rest.strip_prefix("jobs/").and_then(|r| r.split_once('/')) else {
        return false;
    };
    let file = if api {
        rest == "artifacts" || rest.starts_with("artifacts/")
    } else {
        rest.starts_with("artifacts/raw/") || rest == "artifacts/download"
    };
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && file
}

/// The project whose file a path below the instance's root (and its
/// query) names, for the routes release files take: generic packages,
/// release permalinks, uploads, raw repository files, job artifacts and
/// package file downloads, on the web or through the API. Any other route
/// of a project (its settings, variables…), or a query parameter these
/// routes do not take, names no file: the token never goes there.
fn file_route(path: &str, query: Option<&str>) -> Option<ProjectRef> {
    if let Some(rest) = path.strip_prefix("/api/v4/projects/") {
        let (raw, rest) = rest.split_once('/')?;
        let file = if rest.starts_with("jobs/artifacts/") {
            (rest.contains("/raw/") || rest.ends_with("/download")) && query_only(query, &["job"])
        } else if rest.starts_with("repository/files/") {
            rest.ends_with("/raw") && query_only(query, &["ref", "lfs"])
        } else {
            query_only(query, &[])
                && (rest.starts_with("packages/generic/")
                    || (rest.starts_with("releases/") && rest.contains("/downloads/"))
                    || job_artifact(rest, true))
        };
        if raw.is_empty() || !file {
            return None;
        }
        let decoded = percent_decode(raw);
        return Some(match decoded.parse() {
            Ok(id) => ProjectRef::Id(id),
            Err(_) => ProjectRef::Path(decoded.to_ascii_lowercase()),
        });
    }
    if let Some(rest) = path.strip_prefix("/-/project/") {
        let (id, rest) = rest.split_once('/')?;
        return (rest.starts_with("uploads/") && query_only(query, &[]))
            .then(|| id.parse().ok().map(ProjectRef::Id))
            .flatten();
    }
    let (project, file) = match path.split_once("/-/") {
        Some((project, rest)) => {
            let file = if rest.starts_with("jobs/artifacts/") {
                query_only(query, &["job"])
            } else if rest.starts_with("raw/") {
                query_only(query, &["inline"])
            } else {
                query_only(query, &[])
                    && ((rest.starts_with("releases/") && rest.contains("/downloads/"))
                        || job_artifact(rest, false)
                        || (rest.starts_with("package_files/") && rest.ends_with("/download")))
            };
            (project, file)
        }
        None => (path.split_once("/uploads/")?.0, query_only(query, &[])),
    };
    let project = percent_decode(project.trim_start_matches('/')).to_ascii_lowercase();
    (file && project.contains('/')).then_some(ProjectRef::Path(project))
}

/// The generic package file an API path below the instance's root names;
/// its project is `file_route`'s.
fn generic_of(path: &str) -> Option<GenericFile> {
    let rest = path.strip_prefix("/api/v4/projects/")?;
    let (_, rest) = rest.split_once('/')?;
    let mut parts = rest.strip_prefix("packages/generic/")?.splitn(3, '/');
    Some(GenericFile {
        name: parts.next().filter(|s| !s.is_empty())?.to_owned(),
        version: parts.next().filter(|s| !s.is_empty())?.to_owned(),
        file: parts.next().filter(|s| !s.is_empty())?.to_owned(),
    })
}

fn repo_path(repo: &RepoRef) -> String {
    format!("{}/{}", repo.owner, repo.repo).to_ascii_lowercase()
}

/// The clients reading release files, with the token and without.
#[derive(Clone)]
struct Clients {
    /// With the token: files of a source's own project only.
    downloads: Client,
    /// With the token, following no redirect: where a file leads.
    probe: Client,
    /// Without the token, on the instance's own origin (another project's
    /// file): under the forge's guard, which lets its address through.
    forge_anonymous: Client,
    /// Without the token, anywhere else.
    anonymous: Client,
    /// Keeps downloads off internal addresses but the forge's.
    guard: Guard,
    /// Keeps anonymous downloads off internal addresses, the forge's too.
    anonymous_guard: Guard,
    /// Scheme, host and port the token may go to.
    origin: Origin,
}

impl Clients {
    /// A client without the token for `url`, and its guard.
    fn anonymous_for(&self, url: &str) -> (&Client, &Guard) {
        if self.origin.contains(url) {
            (&self.forge_anonymous, &self.guard)
        } else {
            (&self.anonymous, &self.anonymous_guard)
        }
    }

    fn for_url(&self, own: bool, url: &str) -> (&Client, &Guard) {
        if own {
            (&self.downloads, &self.guard)
        } else {
            self.anonymous_for(url)
        }
    }

    /// Ranged reads of `url`, with the token when `own`: then on the
    /// forge's origin only, never where a redirect landed elsewhere.
    fn reader(&self, own: bool, url: String) -> HttpRangeReader {
        if own {
            HttpRangeReader::new(self.anonymous.clone(), self.anonymous_guard.clone(), url)
                .with_credentials(
                    self.downloads.clone(),
                    self.guard.clone(),
                    self.origin.clone(),
                )
        } else {
            let (client, guard) = self.anonymous_for(&url);
            HttpRangeReader::new(client.clone(), guard.clone(), url)
        }
    }
}

/// Ranged reads of a release file, once the project's id is known and the
/// redirects followed: only then is it clear whether the token goes with
/// them.
struct ProjectRange {
    projects: Projects,
    repo: RepoRef,
    url: String,
    clients: Clients,
    reader: tokio::sync::OnceCell<HttpRangeReader>,
}

#[async_trait]
impl RangeReader for ProjectRange {
    async fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>, RangeError> {
        let reader = self
            .reader
            .get_or_init(|| async {
                let (own, url) =
                    resolve(&self.projects, &self.clients, &self.repo, &self.url).await;
                self.clients.reader(own, url)
            })
            .await;
        reader.read_at(offset, len).await
    }
}

/// Redirects a probe follows, at most.
const MAX_PROBE_HOPS: usize = 10;

/// Whether to read `url` of `repo` with the token, and from where: with it
/// for the project's own files, whose redirects on the instance stay in
/// the project; without it from where such a redirect leaves the project,
/// and for any other URL. The redirects are followed on the instance only:
/// another host never sees the token anyway.
async fn resolve(
    projects: &Projects,
    clients: &Clients,
    repo: &RepoRef,
    url: &str,
) -> (bool, String) {
    projects.learn(repo, false).await;
    if !projects.owns(repo, url) || clients.guard.check(url).is_err() {
        return (false, url.to_owned());
    }
    let Ok(first) = Url::parse(url) else {
        return (false, url.to_owned());
    };
    let mut current = first.clone();
    for _ in 0..MAX_PROBE_HOPS {
        let Ok(resp) = clients
            .probe
            .get(current.clone())
            .header(reqwest::header::RANGE, "bytes=0-0")
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .send()
            .await
        else {
            break;
        };
        let next = resp
            .status()
            .is_redirection()
            .then(|| resp.headers().get(reqwest::header::LOCATION)?.to_str().ok())
            .flatten()
            .and_then(|location| current.join(location).ok());
        let Some(next) = next else {
            break;
        };
        if !clients.origin.contains(next.as_str()) {
            break;
        }
        if !projects.hop_allowed(&first, &next) {
            return (false, next.into());
        }
        current = next;
    }
    (true, url.to_owned())
}

impl GitLab {
    /// `base_url`: the web root (`https://gitlab.com`); the API is at
    /// `{base_url}/api/v4`.
    pub fn new(base_url: &str, token: Option<String>) -> Result<Self, ForgeError> {
        Self::with_guard(base_url, token, Guard::for_forge(base_url))
    }

    /// Like `new`, with the guard given: a proxy (`Guard::through`), or
    /// hosts exempt from the internal-address check for tests whose
    /// servers all listen on the loopback.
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
        let probe = build(
            guard.client().redirect(reqwest::redirect::Policy::none()),
            headers.clone(),
            true,
        )?;
        let projects = Projects {
            base: Url::parse(&base_url).map_err(|e| ForgeError::Decode(e.to_string()))?,
            api: api.clone(),
            ids: Arc::default(),
        };
        let hops = projects.clone();
        Ok(Self {
            api,
            clients: Clients {
                downloads: build(
                    guard.client_following(move |first, next| hops.hop_allowed(first, next)),
                    headers,
                    false,
                )?,
                probe,
                forge_anonymous: build(guard.client(), HeaderMap::new(), false)?,
                anonymous: build(anonymous_guard.client(), HeaderMap::new(), false)?,
                guard: guard.clone(),
                anonymous_guard,
                origin,
            },
            base_url,
            projects,
            files: Mutex::default(),
            checksum_files: Mutex::default(),
        })
    }

    /// The client, guard and URL to read `url` of `repo` with.
    async fn resolve(&self, repo: &RepoRef, url: &str) -> (&Client, &Guard, String) {
        let (own, url) = resolve(&self.projects, &self.clients, repo, url).await;
        let (client, guard) = self.clients.for_url(own, &url);
        (client, guard, url)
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
        crate::body::json(self.get(url).await?).await
    }

    /// The generic package file of `repo`'s own project `url` points at.
    fn generic_file(&self, repo: &RepoRef, url: &str) -> Option<GenericFile> {
        if !self.projects.owns(repo, url) {
            return None;
        }
        let parsed = Url::parse(url).ok()?;
        generic_of(self.projects.relative(&parsed)?)
    }

    /// Size and SHA-256 of the file behind `url`, once per project and
    /// URL. The package registry is asked about `repo`'s own files only.
    async fn file_info(&self, repo: &RepoRef, url: &str) -> Option<(u64, Option<String>)> {
        let key = (repo_path(repo), url.to_owned());
        if let Some(known) = self.files.lock().expect("files lock").get(&key) {
            return Some(known.clone());
        }
        let info = match self.generic_file(repo, url) {
            Some(generic) => self.package_file(repo, &generic).await,
            None => None,
        };
        let info = match info {
            Some(info) => Some(info),
            None => self.head_size(repo, url).await.map(|size| (size, None)),
        };
        if let Some(info) = &info {
            crate::body::remember(
                &mut self.files.lock().expect("files lock"),
                key,
                info.clone(),
            );
        }
        info
    }

    /// Asks `repo`'s own package registry, never the project a URL names.
    async fn package_file(
        &self,
        repo: &RepoRef,
        generic: &GenericFile,
    ) -> Option<(u64, Option<String>)> {
        let project = project_id(repo);
        let mut url = Url::parse(&self.api_url(&format!("/projects/{project}/packages"))).ok()?;
        url.query_pairs_mut()
            .append_pair("package_type", "generic")
            .append_pair("package_name", &generic.name)
            .append_pair("package_version", &generic.version);
        let packages: Vec<ApiPackage> = self.get_json(url.as_str()).await.ok()?;
        for package in packages {
            let files: Vec<ApiPackageFile> = self
                .get_json(&self.api_url(&format!(
                    "/projects/{project}/packages/{}/package_files?per_page=100",
                    package.id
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
        let (client, guard, url) = self.resolve(repo, url).await;
        guard.check(&url).ok()?;
        let resp = client
            .head(&url)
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
        let (client, guard, resolved) = self.resolve(repo, url).await;
        let text = checksums::read_capped(client, guard, &resolved)
            .await
            .ok()?;
        let parsed = checksums::parse(name, &text);
        crate::body::remember(
            &mut self.checksum_files.lock().expect("checksum lock"),
            key,
            parsed.clone(),
        );
        Some(parsed)
    }
}

#[async_trait]
impl Forge for GitLab {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Gitlab
    }

    fn serves(&self, url: &str) -> bool {
        self.clients.origin.contains(url)
    }

    async fn list_releases(
        &self,
        repo: &RepoRef,
        _etag: Option<&str>,
        max_releases: usize,
    ) -> Result<ReleaseList, ForgeError> {
        let project = project_id(repo);
        self.projects.learn(repo, true).await;
        let now = Utc::now();
        let mut api_releases = Vec::new();
        let mut stable = 0;
        let mut rate_limit = None;
        let mut complete = false;
        for page in 1..=MAX_PAGES {
            let resp = self
                .get(&self.api_url(&format!(
                    "/projects/{project}/releases?per_page={PAGE}&page={page}&order_by=released_at&sort=desc"
                )))
                .await?;
            rate_limit = parse_rate_limit(resp.headers()).or(rate_limit);
            let batch: Vec<ApiRelease> = crate::body::json(resp).await?;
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
                complete = true;
                break;
            }
        }
        if !complete {
            return Err(crate::body::too_many_pages(repo, MAX_PAGES));
        }
        api_releases.truncate(MAX_RELEASES);

        let mut releases = Vec::with_capacity(api_releases.len());
        let mut listed = std::collections::HashSet::new();
        for (release, published_at, prerelease) in api_releases {
            let mut files = Vec::new();
            let mut assets = Vec::new();
            for link in release.assets.links {
                let url = link
                    .direct_asset_url
                    .clone()
                    .unwrap_or_else(|| link.url.clone());
                listed.insert(url.clone());
                listed.insert(link.url.clone());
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
        let path = repo_path(repo);
        crate::body::keep_listed(&mut self.files.lock().expect("files lock"), &path, &listed);
        crate::body::keep_listed(
            &mut self.checksum_files.lock().expect("checksum lock"),
            &path,
            &listed,
        );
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
            clients: self.clients.clone(),
            reader: tokio::sync::OnceCell::new(),
        })
    }

    async fn download(
        &self,
        origin: &SourceOrigin,
        download_url: &str,
    ) -> Result<Download, ForgeError> {
        let (own, url) = resolve(&self.projects, &self.clients, &origin.repo, download_url).await;
        let (client, guard) = self.clients.for_url(own, &url);
        crate::anonymous::stream(client, guard, &url).await
    }

    async fn is_private(&self, repo: &RepoRef) -> Result<Option<bool>, ForgeError> {
        let url = self.api_url(&format!("/projects/{}", project_id(repo)));
        let found: ApiProject = self.get_json(&url).await?;
        Ok(found.visibility.map(|v| v != "public"))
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
                        private: p.visibility.as_deref().is_none_or(|v| v != "public"),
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
    fn file_urls_name_their_project() {
        let path = |p: &str| Some(ProjectRef::Path(p.into()));
        let route = |p: &str| file_route(p, None);
        assert_eq!(
            route("/Group/Sub/Tool/-/releases/v1/downloads/x.deb"),
            path("group/sub/tool")
        );
        assert_eq!(route("/g/p/uploads/abc/x.deb"), path("g/p"));
        assert_eq!(route("/g/p/-/raw/main/dist/x.deb"), path("g/p"));
        assert_eq!(route("/g/p/-/package_files/7/download"), path("g/p"));
        assert_eq!(
            route("/g/p/-/jobs/12/artifacts/raw/dist/x.apk"),
            path("g/p")
        );
        assert_eq!(route("/g/p/-/jobs/12/artifacts/download"), path("g/p"));
        assert_eq!(
            file_route("/g/p/-/raw/main/x.deb", Some("inline=false")),
            path("g/p")
        );
        let id = Some(ProjectRef::Id(42));
        for (api, query) in [
            ("/api/v4/projects/42/releases/v1/downloads/x.deb", None),
            ("/api/v4/projects/42/jobs/12/artifacts/dist/x.apk", None),
            ("/api/v4/projects/42/jobs/12/artifacts", None),
            (
                "/api/v4/projects/42/jobs/artifacts/main/raw/x.apk",
                Some("job=build"),
            ),
            (
                "/api/v4/projects/42/jobs/artifacts/main/download",
                Some("job=build"),
            ),
            (
                "/api/v4/projects/42/repository/files/dist%2Fx.deb/raw",
                Some("ref=main"),
            ),
        ] {
            assert_eq!(file_route(api, query), id, "{api}");
        }
        assert_eq!(
            file_route("/g/p/-/jobs/artifacts/main/raw/x.deb", Some("job=build")),
            path("g/p")
        );
        assert_eq!(
            route("/api/v4/projects/g%2Fp/packages/generic/t/1/x.deb"),
            path("g/p")
        );
        assert_eq!(
            route("/api/v4/projects/42/packages/generic/t/1/x.deb"),
            Some(ProjectRef::Id(42))
        );
        assert_eq!(
            route("/-/project/42/uploads/abc/x.deb"),
            Some(ProjectRef::Id(42))
        );
        for none in [
            "/x.deb",
            "/p/-/raw/x",
            "/api/v4/projects/",
            "/g/p/raw/main/x",
            "/api/v4/projects/42/variables",
            "/api/v4/projects/42/repository/files/x",
            "/api/v4/projects/42/jobs/12",
            "/g/p/-/jobs/12/artifacts/browse",
            "/g/p/-/jobs/x/artifacts/download",
            "/g/p/-/settings/ci_cd",
            "/g/p/-/releases/v1",
            "/g/p/-/variables",
            "/-/project/42/settings",
        ] {
            assert_eq!(route(none), None, "{none}");
        }
        for query in [
            ("/g/p/-/raw/main/x.deb", "private_token=x"),
            (
                "/api/v4/projects/42/packages/generic/t/1/x.deb",
                "select=package_file",
            ),
            (
                "/g/p/-/jobs/artifacts/main/raw/x.deb",
                "job=build&private_token=x",
            ),
            ("/g/p/-/raw/main/x.deb", "inline=false&ref=x"),
            ("/g/p/-/raw/main/x.deb", "inline=false;private_token=x"),
            (
                "/g/p/-/jobs/artifacts/main/raw/x.deb",
                "job=build;private_token=x",
            ),
            (
                "/api/v4/projects/42/repository/files/x/raw",
                "ref=main&private_token=x",
            ),
            ("/g/p/-/jobs/12/artifacts/download", "file_type=archive"),
        ] {
            assert_eq!(file_route(query.0, Some(query.1)), None, "{query:?}");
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
            "https://gitlab.example/api/v4/projects/42/variables",
            "https://gitlab.example/api/v4/projects/g%2Fp/variables",
            "https://gitlab.example/g/p/-/settings/repository",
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
    fn only_the_project_s_own_api_paths_name_generic_files() {
        let projects = scope("https://gitlab.example", &[("g/p", 42)]);
        let repo = RepoRef::new("g", "p");
        let generic = |url: &str| {
            let url = Url::parse(url).unwrap();
            projects.relative(&url).and_then(generic_of).map(|g| g.file)
        };
        assert_eq!(
            generic("https://gitlab.example/api/v4/projects/42/packages/generic/t/1/x.deb"),
            Some("x.deb".into())
        );
        let smuggled =
            "https://gitlab.example/g/p/-/x/api/v4/projects/43/packages/generic/a/1/f.deb";
        assert!(!projects.owns(&repo, smuggled));
        assert!(generic(smuggled).is_none());
        // An upload of the project itself, whatever its file path.
        let upload =
            "https://gitlab.example/g/p/uploads/x/api/v4/projects/43/packages/generic/a/1/f.deb";
        assert!(projects.owns(&repo, upload));
        assert!(generic(upload).is_none());
    }

    #[test]
    fn an_instance_in_a_subdirectory_counts_from_its_root() {
        let projects = scope("https://example.org/gitlab", &[("g/p", 42)]);
        let repo = RepoRef::new("g", "p");
        assert!(projects.owns(
            &repo,
            "https://example.org/gitlab/g/p/-/releases/v1/downloads/x.deb"
        ));
        assert!(projects.owns(
            &repo,
            "https://example.org/gitlab/api/v4/projects/42/packages/generic/t/1/x.deb"
        ));
        assert!(!projects.owns(
            &repo,
            "https://example.org/g/p/-/releases/v1/downloads/x.deb"
        ));
        assert!(!projects.owns(
            &repo,
            "https://example.org/gitlabx/g/p/-/releases/v1/downloads/x.deb"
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
            "https://gitlab.example/api/v4/projects/42/variables",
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
        assert_eq!(percent_decode("tool%41"), "toolA");
        assert_eq!(percent_decode("tool%4"), "tool%4");
    }
}
