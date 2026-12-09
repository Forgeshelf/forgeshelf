//! Forgejo and Gitea API v1 client (Codeberg and self-hosted instances).
//!
//! Neither publishes a digest of release attachments: SHA-256 come from
//! the checksum files of the release (`checksums`). The token, when set,
//! goes only to the forge's own host; reqwest drops it on a redirect to
//! another host (object storage).

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue};
use reqwest::{Client, StatusCode, Url};
use serde::Deserialize;
use shelf_core::model::ForgeKind;
use shelf_core::range::RangeReader;

use crate::checksums;
use crate::range::HttpRangeReader;
use crate::types::{
    Changed, Download, Forge, ForgeAsset, ForgeError, ForgeRelease, ReleaseList, RepoRef,
    RepoSummary,
};

const PAGE: usize = 50;
const MAX_RELEASES: usize = 1000;

pub struct Forgejo {
    /// API calls: with the token, when set.
    api: Client,
    /// Downloads from the forge's host: with the token, no overall timeout.
    downloads: Client,
    /// Downloads from any other host: never with the token.
    anonymous: Client,
    /// Web root, e.g. `https://codeberg.org`.
    base_url: String,
    host: String,
    /// Parsed checksum files, by attachment id: read once.
    checksum_files: Mutex<HashMap<String, HashMap<String, String>>>,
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
}

#[derive(Deserialize)]
struct ApiOwner {
    login: String,
}

impl Forgejo {
    /// `base_url`: the web root (`https://codeberg.org`); the API is at
    /// `{base_url}/api/v1`.
    pub fn new(base_url: &str, token: Option<String>) -> Result<Self, ForgeError> {
        let base_url = base_url.trim_end_matches('/').to_owned();
        let host = Url::parse(&base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .ok_or_else(|| ForgeError::Decode(format!("invalid forge address {base_url}")))?;
        let mut headers = HeaderMap::new();
        if let Some(token) = token.filter(|t| !t.is_empty()) {
            let mut value = HeaderValue::from_str(&format!("token {token}"))
                .map_err(|_| ForgeError::Decode("invalid token".into()))?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        let build = |headers: HeaderMap, overall: bool| {
            let builder = Client::builder()
                .user_agent(concat!("forgeshelf/", env!("CARGO_PKG_VERSION")))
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
            api: build(headers.clone(), true)?,
            downloads: build(headers, false)?,
            anonymous: build(HeaderMap::new(), false)?,
            base_url,
            host,
            checksum_files: Mutex::default(),
        })
    }

    fn client_for(&self, url: &str) -> &Client {
        if self.serves(url) {
            &self.downloads
        } else {
            &self.anonymous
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
        resp.json()
            .await
            .map_err(|e| ForgeError::Decode(e.without_url().to_string()))
    }

    /// The checksum files of `release`, parsed (each read once).
    async fn checksum_files(&self, release: &ApiRelease) -> Vec<HashMap<String, String>> {
        let mut out = Vec::new();
        for asset in release
            .assets
            .iter()
            .filter(|a| checksums::is_checksum_file(&a.name))
        {
            let key = asset.id.to_string();
            if let Some(parsed) = self.checksum_files.lock().expect("checksum lock").get(&key) {
                out.push(parsed.clone());
                continue;
            }
            if asset.size > checksums::MAX_SIZE {
                continue;
            }
            match self.read_small(&asset.browser_download_url).await {
                Ok(text) => {
                    let parsed = checksums::parse(&asset.name, &text);
                    self.checksum_files
                        .lock()
                        .expect("checksum lock")
                        .insert(key, parsed.clone());
                    out.push(parsed);
                }
                Err(e) => log::warn!("checksum file {} unreadable: {e}", asset.name),
            }
        }
        out
    }

    async fn read_small(&self, url: &str) -> Result<String, ForgeError> {
        let resp = self
            .client_for(url)
            .get(url)
            .send()
            .await
            .map_err(|e| ForgeError::Network(e.without_url().to_string()))?;
        check_status(resp.status())?;
        if resp
            .content_length()
            .is_some_and(|l| l > checksums::MAX_SIZE)
        {
            return Err(ForgeError::Decode("checksum file too large".into()));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| ForgeError::Network(e.without_url().to_string()))?;
        if bytes.len() as u64 > checksums::MAX_SIZE {
            return Err(ForgeError::Decode("checksum file too large".into()));
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

#[async_trait]
impl Forge for Forgejo {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Forgejo
    }

    fn serves(&self, url: &str) -> bool {
        Url::parse(url).is_ok_and(|u| u.host_str() == Some(self.host.as_str()))
    }

    async fn list_releases(
        &self,
        repo: &RepoRef,
        _etag: Option<&str>,
        max_releases: usize,
    ) -> Result<ReleaseList, ForgeError> {
        let mut api_releases: Vec<ApiRelease> = Vec::new();
        let mut stable = 0;
        for page in 1.. {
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
                break;
            }
        }
        api_releases.truncate(MAX_RELEASES);
        let mut releases = Vec::with_capacity(api_releases.len());
        for release in api_releases {
            let files = self.checksum_files(&release).await;
            let mut assets: Vec<ForgeAsset> = release
                .assets
                .into_iter()
                .map(|a| ForgeAsset {
                    id: a.id.to_string(),
                    name: a.name,
                    size: a.size,
                    sha256: None,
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

    fn range_reader(&self, download_url: &str) -> Box<dyn RangeReader> {
        Box::new(HttpRangeReader::new(
            self.client_for(download_url).clone(),
            download_url,
        ))
    }

    async fn download(&self, download_url: &str) -> Result<Download, ForgeError> {
        crate::anonymous::stream(self.client_for(download_url), download_url).await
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
                owner: r.owner.login,
                repo: r.name,
                description: r.description.filter(|d| !d.trim().is_empty()),
                stars: r.stars_count,
                private: r.private,
            })
            .collect())
    }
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
