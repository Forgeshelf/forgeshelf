//! Forgejo and Gitea API v1 client (Codeberg and self-hosted instances).
//!
//! Neither publishes a digest of release attachments: SHA-256 come from
//! the checksum files of the release (`checksums`). The token, when set,
//! goes only to the files of the source's own repository on the forge's
//! own origin (release links may point anywhere): reqwest drops it on a
//! redirect to another host (object storage), and ranged reads never send
//! it to the URL such a redirect landed on.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue};
use reqwest::{Client, ClientBuilder, StatusCode, Url};
use serde::Deserialize;
use shelf_core::model::ForgeKind;
use shelf_core::range::RangeReader;

use crate::checksums;
use crate::guard::Guard;
use crate::origin::Origin;
use crate::range::HttpRangeReader;
use crate::types::{
    Changed, Download, Forge, ForgeAsset, ForgeError, ForgeRelease, ReleaseList, RepoRef,
    RepoSummary, SourceOrigin,
};

const PAGE: usize = 50;
const MAX_RELEASES: usize = 1000;
/// Pages read at most: a server answering full pages of drafts, or the
/// same page whatever is asked, must not be read forever.
const MAX_PAGES: usize = 2 * MAX_RELEASES / PAGE;

pub struct Forgejo {
    /// API calls: with the token, when set.
    api: Client,
    /// Files of a source's own repository: with the token, no overall
    /// timeout.
    downloads: Client,
    /// Other files of the forge's own origin: without the token, under its
    /// guard, which lets its address through.
    forge_anonymous: Client,
    /// Downloads from any other host: never with the token.
    anonymous: Client,
    /// Web root, e.g. `https://codeberg.org`.
    base_url: String,
    /// Scheme, host and port the token may go to.
    origin: Origin,
    base: Url,
    /// Keeps downloads off internal addresses but the forge's.
    guard: Guard,
    /// Keeps anonymous downloads off internal addresses, the forge's too.
    anonymous_guard: Guard,
    /// Parsed checksum files, by repository and attachment id: read once.
    checksum_files: Mutex<crate::body::Memo<HashMap<String, String>>>,
}

#[derive(Deserialize)]
struct ApiRelease {
    id: u64,
    tag_name: String,
    name: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    published_at: Option<DateTime<Utc>>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
    html_url: Option<String>,
}

#[derive(Deserialize)]
struct ApiAsset {
    id: u64,
    name: String,
    size: u64,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct ApiSearch {
    #[serde(default)]
    data: Vec<ApiRepo>,
}

#[derive(Deserialize)]
struct ApiRepo {
    name: String,
    owner: ApiOwner,
    description: Option<String>,
    #[serde(default)]
    stars_count: u64,
    #[serde(default)]
    private: bool,
    #[serde(default)]
    internal: bool,
}

#[derive(Deserialize)]
struct ApiVisibility {
    private: Option<bool>,
    #[serde(default)]
    internal: bool,
    owner: Option<ApiOwner>,
}

#[derive(Deserialize)]
struct ApiOwner {
    login: String,
    /// `public`, `limited` or `private`: a public repository of a limited
    /// or private owner is not readable anonymously.
    visibility: Option<String>,
}

impl ApiOwner {
    fn public(&self) -> Option<bool> {
        self.visibility.as_deref().map(|v| v == "public")
    }
}

impl Forgejo {
    /// `base_url`: the web root (`https://codeberg.org`); the API is at
    /// `{base_url}/api/v1`.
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
            let mut value = HeaderValue::from_str(&format!("token {token}"))
                .map_err(|_| ForgeError::Decode("invalid token".into()))?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        let anonymous_guard = guard.without_forge();
        let base = Url::parse(&base_url).map_err(|e| ForgeError::Decode(e.to_string()))?;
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
        let hops = base.clone();
        Ok(Self {
            api: build(guard.client(), headers.clone(), true)?,
            downloads: build(
                guard.client_following(move |first, next| hop_allowed(&hops, first, next)),
                headers,
                false,
            )?,
            forge_anonymous: build(guard.client(), HeaderMap::new(), false)?,
            anonymous: build(anonymous_guard.client(), HeaderMap::new(), false)?,
            base_url,
            origin,
            base,
            guard: guard.clone(),
            anonymous_guard,
            checksum_files: Mutex::default(),
        })
    }

    fn client_for(&self, repo: &RepoRef, url: &str) -> (&Client, &Guard) {
        if owns(&self.base, repo, url) {
            (&self.downloads, &self.guard)
        } else if self.origin.contains(url) {
            (&self.forge_anonymous, &self.guard)
        } else {
            (&self.anonymous, &self.anonymous_guard)
        }
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, ForgeError> {
        let resp = self
            .api
            .get(url)
            .header(ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| ForgeError::Network(e.without_url().to_string()))?;
        check_status(resp.status())?;
        crate::body::json(resp).await
    }

    /// The checksum files of `release`, parsed (each read once).
    async fn checksum_files(
        &self,
        repo: &RepoRef,
        release: &ApiRelease,
    ) -> Vec<HashMap<String, String>> {
        let mut out = Vec::new();
        for asset in release
            .assets
            .iter()
            .filter(|a| checksums::is_checksum_file(&a.name))
        {
            let key = (repo.to_string(), asset.id.to_string());
            if let Some(parsed) = self.checksum_files.lock().expect("checksum lock").get(&key) {
                out.push(parsed.clone());
                continue;
            }
            if asset.size > checksums::MAX_SIZE {
                continue;
            }
            match self.read_small(repo, &asset.browser_download_url).await {
                Ok(text) => {
                    let parsed = checksums::parse(&asset.name, &text);
                    crate::body::remember(
                        &mut self.checksum_files.lock().expect("checksum lock"),
                        key,
                        parsed.clone(),
                    );
                    out.push(parsed);
                }
                Err(e) => log::warn!("checksum file {} unreadable: {e}", asset.name),
            }
        }
        out
    }

    async fn read_small(&self, repo: &RepoRef, url: &str) -> Result<String, ForgeError> {
        let (client, guard) = self.client_for(repo, url);
        checksums::read_capped(client, guard, url).await
    }
}

#[async_trait]
impl Forge for Forgejo {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Forgejo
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
        let mut api_releases: Vec<ApiRelease> = Vec::new();
        let mut stable = 0;
        let mut complete = false;
        for page in 1..=MAX_PAGES {
            let url = format!(
                "{}/api/v1/repos/{}/{}/releases?draft=false&limit={PAGE}&page={page}",
                self.base_url, repo.owner, repo.repo
            );
            let batch: Vec<ApiRelease> = self.get_json(&url).await?;
            let last = batch.len() < PAGE;
            for release in batch
                .into_iter()
                .filter(|r| !r.draft && r.published_at.is_some())
            {
                if !release.prerelease {
                    stable += 1;
                }
                api_releases.push(release);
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
        let listed: std::collections::HashSet<String> = api_releases
            .iter()
            .flat_map(|r| &r.assets)
            .filter(|a| checksums::is_checksum_file(&a.name))
            .map(|a| a.id.to_string())
            .collect();
        crate::body::keep_listed(
            &mut self.checksum_files.lock().expect("checksum lock"),
            &repo.to_string(),
            &listed,
        );
        let mut releases = Vec::with_capacity(api_releases.len());
        for release in api_releases {
            let files = self.checksum_files(repo, &release).await;
            let mut assets: Vec<ForgeAsset> = release
                .assets
                .into_iter()
                .map(|a| ForgeAsset {
                    id: a.id.to_string(),
                    name: a.name,
                    size: a.size,
                    sha256: None,
                    sha256_claimed: false,
                    download_url: a.browser_download_url,
                    content_type: None,
                })
                .collect();
            checksums::fill(&mut assets, &files);
            releases.push(ForgeRelease {
                id: release.id.to_string(),
                tag: release.tag_name,
                name: release.name.filter(|n| !n.is_empty()),
                prerelease: release.prerelease,
                published_at: release.published_at.expect("filtered"),
                assets,
                url: release.html_url.clone(),
            });
        }
        Ok(ReleaseList {
            releases: Changed::Modified {
                value: releases,
                etag: None,
            },
            rate_limit: None,
        })
    }

    fn range_reader(&self, origin: &SourceOrigin, download_url: &str) -> Box<dyn RangeReader> {
        if owns(&self.base, &origin.repo, download_url) {
            return Box::new(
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
            );
        }
        let (client, guard) = self.client_for(&origin.repo, download_url);
        Box::new(HttpRangeReader::new(
            client.clone(),
            guard.clone(),
            download_url,
        ))
    }

    async fn download(
        &self,
        origin: &SourceOrigin,
        download_url: &str,
    ) -> Result<Download, ForgeError> {
        let (client, guard) = self.client_for(&origin.repo, download_url);
        crate::anonymous::stream(client, guard, download_url).await
    }

    async fn is_private(&self, repo: &RepoRef) -> Result<Option<bool>, ForgeError> {
        let url = format!(
            "{}/api/v1/repos/{}/{}",
            self.base_url, repo.owner, repo.repo
        );
        let found: ApiVisibility = self.get_json(&url).await?;
        Ok(match found.private {
            None => None,
            Some(true) => Some(true),
            Some(false) if found.internal => Some(true),
            Some(false) => found.owner.and_then(|o| o.public()).map(|public| !public),
        })
    }

    async fn search_repositories(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<RepoSummary>, ForgeError> {
        let (owner, name) = match query.trim().split_once('/') {
            Some((o, n)) => (Some(o.trim()), n.trim()),
            None => (None, query.trim()),
        };
        if name.is_empty() && owner.is_none() {
            return Ok(Vec::new());
        }
        let mut url = Url::parse(&format!("{}/api/v1/repos/search", self.base_url))
            .map_err(|e| ForgeError::Decode(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair(
                "q",
                if name.is_empty() {
                    owner.unwrap_or_default()
                } else {
                    name
                },
            )
            .append_pair("limit", &limit.clamp(1, 50).to_string())
            .append_pair("sort", "stars")
            .append_pair("order", "desc");
        let found: ApiSearch = self.get_json(url.as_str()).await?;
        Ok(found
            .data
            .into_iter()
            .filter(|r| owner.is_none_or(|o| r.owner.login.eq_ignore_ascii_case(o)))
            .map(|r| RepoSummary {
                private: r.private || r.internal || r.owner.public() != Some(true),
                owner: r.owner.login,
                repo: r.name,
                description: r.description.filter(|d| !d.trim().is_empty()),
                stars: r.stars_count,
            })
            .collect())
    }
}

/// `owner/repo` (lower case) of a URL of the forge at `base` naming a
/// file of a repository: a release attachment, or a file of its tree (on
/// the web or through the API, which takes a `ref`). Any other route of a
/// repository, or another query, names no file: the token never goes there.
fn file_repository(base: &Url, url: &Url) -> Option<String> {
    if url.scheme() != base.scheme()
        || url.host_str() != base.host_str()
        || url.port_or_known_default() != base.port_or_known_default()
        || url.query().is_some_and(|q| q.contains(';'))
    {
        return None;
    }
    let path = url
        .path()
        .strip_prefix(base.path().trim_end_matches('/'))?
        .strip_prefix('/')?;
    let query: Vec<_> = url.query_pairs().map(|(name, _)| name).collect();
    let (path, routes, params): (_, &[&str], &[&str]) = match path.strip_prefix("api/v1/repos/") {
        Some(path) => (path, &["raw/", "media/"], &["ref"]),
        None => (path, &["releases/download/", "raw/", "media/"], &[]),
    };
    let mut segments = path.splitn(3, '/');
    let (owner, repo, rest) = (segments.next()?, segments.next()?, segments.next()?);
    let file = routes.iter().any(|route| rest.starts_with(route))
        && query.iter().all(|name| params.contains(&name.as_ref()));
    (file && !owner.is_empty() && !repo.is_empty())
        .then(|| format!("{owner}/{repo}").to_ascii_lowercase())
}

/// Whether `url` is a file of `repo` on the forge at `base`.
fn owns(base: &Url, repo: &RepoRef, url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| {
        file_repository(base, &url).is_some_and(|r| r == repo.to_string().to_ascii_lowercase())
    })
}

/// Whether a request with the token may follow a redirect from `first` to
/// `next`: to another host (reqwest drops the token), or to another file
/// of the repository it started in.
fn hop_allowed(base: &Url, first: &Url, next: &Url) -> bool {
    next.host_str() != base.host_str()
        || file_repository(base, first).is_some_and(|r| file_repository(base, next) == Some(r))
}

fn check_status(status: StatusCode) -> Result<(), ForgeError> {
    match status {
        s if s.is_success() => Ok(()),
        StatusCode::NOT_FOUND | StatusCode::FORBIDDEN => Err(ForgeError::NotFound),
        StatusCode::UNAUTHORIZED => Err(ForgeError::Unauthorized),
        StatusCode::TOO_MANY_REQUESTS => Err(ForgeError::RateLimited {
            reset_at: Utc::now() + chrono::Duration::minutes(1),
        }),
        other => Err(ForgeError::Status {
            status: other.as_u16(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_goes_to_the_source_s_own_repository_only() {
        let base = Url::parse("https://codeberg.example").unwrap();
        let repo = RepoRef::new("Acme", "Tool");
        for own in [
            "https://codeberg.example/acme/tool/releases/download/v1/x.deb",
            "https://codeberg.example/acme/tool/raw/branch/main/x.deb",
            "https://codeberg.example/acme/tool/media/tag/v1/x.deb",
            "https://codeberg.example/api/v1/repos/acme/tool/raw/dist/x.deb?ref=v1",
            "https://codeberg.example/api/v1/repos/acme/tool/media/dist/x.deb",
        ] {
            assert!(owns(&base, &repo, own), "{own}");
        }
        for foreign in [
            "https://codeberg.example/acme/private/releases/download/v1/x.deb",
            "https://codeberg.example/acme/tool/../private/releases/download/v1/x.deb",
            "https://codeberg.example/attachments/0b1e6d4e-0000-4000-8000-000000000000",
            "http://codeberg.example/acme/tool/releases/download/v1/x.deb",
            "https://other.example/acme/tool/releases/download/v1/x.deb",
            "https://codeberg.example/acme/tool/settings",
            "https://codeberg.example/acme/tool/releases/download/v1/x.deb?token=x",
            "https://codeberg.example/api/v1/repos/acme/tool/releases",
            "https://codeberg.example/api/v1/repos/acme/tool/raw/x.deb?ref=v1&token=x",
            "https://codeberg.example/api/v1/repos/acme/tool/raw/x.deb?ref=v1;token=x",
            "https://codeberg.example/acme/tool/raw/branch/main/x.deb?ref=v1",
            "https://codeberg.example/api/v1/repos/acme/tool/hooks",
        ] {
            assert!(!owns(&base, &repo, foreign), "{foreign}");
        }
        let url = |s: &str| Url::parse(s).unwrap();
        let first = url("https://codeberg.example/acme/tool/releases/download/v1/x.deb");
        assert!(hop_allowed(
            &base,
            &first,
            &url("https://s3.example/b/x.deb")
        ));
        assert!(hop_allowed(
            &base,
            &first,
            &url("https://codeberg.example/acme/tool/releases/download/v1/y.deb")
        ));
        assert!(!hop_allowed(
            &base,
            &first,
            &url("https://codeberg.example/acme/private/releases/download/v1/x.deb")
        ));
    }
}
