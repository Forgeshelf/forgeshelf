//! GitHub REST API v3 client.

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use reqwest::header::{ACCEPT, AUTHORIZATION, ETAG, HeaderMap, IF_NONE_MATCH, LINK, USER_AGENT};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use shelf_core::model::ForgeKind;
use shelf_core::range::RangeReader;

use crate::guard::Guard;
use crate::origin::Origin;
use crate::range::HttpRangeReader;
use crate::types::{
    Changed, Download, Forge, ForgeAsset, ForgeError, ForgeRelease, RateLimit, ReleaseList,
    RepoRef, RepoSummary, SourceOrigin,
};

const API_VERSION: &str = "2022-11-28";
const PER_PAGE: usize = 100;
/// Releases fetched at most, prereleases included (a project publishing only
/// prereleases never reaches its stable count).
const MAX_RELEASES: usize = 1000;
/// Largest attestations answer read, and largest bundle once
/// decompressed (a bundle is about 15 KiB).
const MAX_ATTESTATION_BYTES: usize = 4 << 20;
/// Attestations read per file, at most: of the first page (100, GitHub's
/// own left out, so that they never push a workflow's out of it), the
/// first ones only, so that a file never costs more than this many
/// bundle downloads and verifications.
const MAX_ATTESTATIONS: usize = 10;
/// Attestations GitHub makes itself (immutable releases), signed by its
/// own Sigstore instance, which Forgeshelf does not trust.
const GITHUB_INITIATOR: &str = "github";

pub struct GitHub {
    client: Client,
    /// Package downloads: no overall timeout (large files), a read one.
    downloads: Client,
    /// Keeps downloads off internal addresses but the forge's.
    guard: Guard,
    base_url: String,
    token: Option<String>,
    /// With a token: assets of private repositories.
    private: Option<std::sync::Arc<crate::private::PrivateAssets>>,
}

impl GitHub {
    /// `base_url`: `https://api.github.com`, or a GitHub Enterprise API root.
    /// `token`: optional; raises the quota from 60 to 5000 requests per hour
    /// and gives access to private repositories.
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
        let client = guard
            .client()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| ForgeError::Network(e.to_string()))?;
        let downloads = guard
            .client()
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(60))
            .build()
            .map_err(|e| ForgeError::Network(e.to_string()))?;
        let token = token.filter(|t| !t.is_empty());
        let private = token
            .as_deref()
            .map(|t| {
                crate::private::PrivateAssets::new(&guard, base_url, t).map(std::sync::Arc::new)
            })
            .transpose()?;
        Ok(Self {
            client,
            downloads,
            guard,
            base_url: base_url.trim_end_matches('/').to_owned(),
            token,
            private,
        })
    }

    async fn get(&self, url: &str, etag: Option<&str>) -> Result<reqwest::Response, ForgeError> {
        self.guard.check(url)?;
        let mut req = self
            .client
            .get(url)
            .header(ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", API_VERSION)
            .header(
                USER_AGENT,
                concat!("forgeshelf/", env!("CARGO_PKG_VERSION")),
            );
        if let Some(token) = &self.token {
            req = req.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(etag) = etag {
            req = req.header(IF_NONE_MATCH, etag);
        }
        req.send()
            .await
            .map_err(|e| ForgeError::Network(e.without_url().to_string()))
    }
}

#[async_trait]
impl Forge for GitHub {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Github
    }

    /// The API's origin, and `https://github.com` (downloads) for the
    /// public API.
    fn serves(&self, url: &str) -> bool {
        let Some(api) = Origin::parse(&self.base_url) else {
            return false;
        };
        api.contains(url)
            || (api == Origin::parse("https://api.github.com").expect("valid origin")
                && Origin::parse("https://github.com")
                    .expect("valid origin")
                    .contains(url))
    }

    async fn list_releases(
        &self,
        repo: &RepoRef,
        etag: Option<&str>,
        max_releases: usize,
    ) -> Result<ReleaseList, ForgeError> {
        let per_page = PER_PAGE.min(max_releases.max(1));
        let mut url = Some(format!(
            "{}/repos/{}/{}/releases?per_page={per_page}",
            self.base_url, repo.owner, repo.repo
        ));
        let mut releases = Vec::new();
        let mut first_etag = None;
        let mut rate_limit = None;
        let mut first = true;

        while let Some(page_url) = url.take() {
            // Only the first page is conditional: its ETag covers the newest
            // releases, which is where any change shows up.
            let resp = self.get(&page_url, if first { etag } else { None }).await?;
            rate_limit = parse_rate_limit(resp.headers()).or(rate_limit);
            let status = resp.status();

            if first && status == StatusCode::NOT_MODIFIED {
                return Ok(ReleaseList {
                    releases: Changed::NotModified,
                    rate_limit,
                });
            }
            check_status(status, resp.headers())?;
            if first {
                first_etag = resp
                    .headers()
                    .get(ETAG)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
            }
            // The token goes with each page: follow `next` only on the API host.
            let next = next_link(resp.headers()).filter(|next| {
                let same_host = next.starts_with(&format!("{}/", self.base_url));
                if !same_host {
                    log::warn!("ignoring a pagination link outside {}", self.base_url);
                }
                same_host
            });
            let page: Vec<ApiRelease> = resp
                .json()
                .await
                .map_err(|e| ForgeError::Decode(e.without_url().to_string()))?;

            releases.extend(page.into_iter().filter_map(ApiRelease::into_release));
            // Stop at the `max_releases`-th stable release: prereleases do not
            // count, so nightly builds never push stable releases out.
            if let Some(cut) = releases
                .iter()
                .enumerate()
                .filter(|(_, r)| !r.prerelease)
                .nth(max_releases.max(1) - 1)
                .map(|(i, _)| i + 1)
            {
                releases.truncate(cut);
                break;
            }
            if releases.len() >= MAX_RELEASES {
                releases.truncate(MAX_RELEASES);
                break;
            }
            url = next;
            first = false;
        }

        Ok(ReleaseList {
            releases: Changed::Modified {
                value: releases,
                etag: first_etag,
            },
            rate_limit,
        })
    }

    /// The token is never sent to the download URL. A private asset of
    /// `origin` (404 anonymously) goes through the API with the token, then
    /// its signed URL without it.
    async fn download(
        &self,
        origin: &SourceOrigin,
        download_url: &str,
    ) -> Result<Download, ForgeError> {
        match (
            self.stream(download_url).await,
            self.private_for(origin, download_url),
        ) {
            (Err(ForgeError::NotFound), Some(private)) => {
                let signed = private.signed_url(download_url).await?;
                self.stream(&signed).await
            }
            (other, _) => other,
        }
    }

    async fn is_private(&self, repo: &RepoRef) -> Result<Option<bool>, ForgeError> {
        let url = format!("{}/repos/{}/{}", self.base_url, repo.owner, repo.repo);
        let resp = self.get(&url, None).await?;
        check_status(resp.status(), resp.headers())?;
        let found: GhVisibility = resp
            .json()
            .await
            .map_err(|e| ForgeError::Decode(e.without_url().to_string()))?;
        Ok(Some(found.private))
    }

    async fn search_repositories(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<RepoSummary>, ForgeError> {
        let q = search_query(query);
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let mut url = reqwest::Url::parse(&format!("{}/search/repositories", self.base_url))
            .map_err(|e| ForgeError::Decode(e.to_string()))?;
        url.query_pairs_mut()
            .append_pair("q", &q)
            .append_pair("per_page", &limit.clamp(1, 100).to_string());
        let resp = self.get(url.as_str(), None).await?;
        check_status(resp.status(), resp.headers())?;
        let found: GhSearch = resp
            .json()
            .await
            .map_err(|e| ForgeError::Decode(e.without_url().to_string()))?;
        Ok(found
            .items
            .into_iter()
            .map(|r| RepoSummary {
                owner: r.owner.login,
                repo: r.name,
                description: r.description.filter(|d| !d.trim().is_empty()),
                stars: r.stargazers_count,
                private: r.private,
            })
            .collect())
    }

    /// `GET /repos/{owner}/{repo}/attestations/sha256:{hex}`, build
    /// provenance only, with the token when there is one (the endpoint
    /// works without, within the anonymous quota). GitHub offloads most
    /// bundles to `bundle_url`, snappy-compressed: fetched without the
    /// token. A 404 means no attestation.
    async fn attestations(&self, repo: &RepoRef, sha256: &str) -> Result<Vec<Vec<u8>>, ForgeError> {
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ForgeError::Decode(format!("not a SHA-256: {sha256}")));
        }
        let url = format!(
            "{}/repos/{}/{}/attestations/sha256:{}?predicate_type=provenance&per_page={PER_PAGE}",
            self.base_url,
            repo.owner,
            repo.repo,
            sha256.to_ascii_lowercase()
        );
        let resp = self.get(&url, None).await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        check_status(resp.status(), resp.headers())?;
        let body = read_capped(resp, MAX_ATTESTATION_BYTES, "attestations answer").await?;
        let found: ApiAttestations =
            serde_json::from_slice(&body).map_err(|e| ForgeError::Decode(e.to_string()))?;
        let mut bundles = Vec::new();
        for attestation in found
            .attestations
            .into_iter()
            .filter(|a| a.initiator.as_deref() != Some(GITHUB_INITIATOR))
            .take(MAX_ATTESTATIONS)
        {
            match (attestation.bundle, attestation.bundle_url) {
                (Some(bundle), _) if !bundle.is_null() => bundles.push(
                    serde_json::to_vec(&bundle).map_err(|e| ForgeError::Decode(e.to_string()))?,
                ),
                (_, Some(url)) => bundles.push(self.offloaded_bundle(&url).await?),
                _ => {}
            }
        }
        Ok(bundles)
    }

    fn range_reader(&self, origin: &SourceOrigin, download_url: &str) -> Box<dyn RangeReader> {
        let reader = HttpRangeReader::new(self.client.clone(), self.guard.clone(), download_url);
        Box::new(match self.private_for(origin, download_url) {
            Some(private) => reader.with_fallback(std::sync::Arc::new(PrivateRange {
                private: private.clone(),
                download_url: download_url.to_owned(),
            })),
            None => reader,
        })
    }
}

impl GitHub {
    /// The private route, for a release asset of `origin`'s own
    /// repository only: the token never fetches another repository's.
    fn private_for(
        &self,
        origin: &SourceOrigin,
        download_url: &str,
    ) -> Option<&std::sync::Arc<crate::private::PrivateAssets>> {
        let own = self.serves(download_url)
            && crate::private::repository_of(download_url).is_some_and(|(owner, repo)| {
                owner.eq_ignore_ascii_case(&origin.repo.owner)
                    && repo.eq_ignore_ascii_case(&origin.repo.repo)
            });
        self.private.as_ref().filter(|_| own)
    }

    /// An attestation bundle from its `bundle_url` (a signed storage URL:
    /// no token), a snappy raw block, at most `MAX_ATTESTATION_BYTES`
    /// either way.
    async fn offloaded_bundle(&self, url: &str) -> Result<Vec<u8>, ForgeError> {
        self.guard.check(url)?;
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| ForgeError::Network(e.without_url().to_string()))?;
        if !resp.status().is_success() {
            return Err(ForgeError::Status {
                status: resp.status().as_u16(),
            });
        }
        let compressed = read_capped(resp, MAX_ATTESTATION_BYTES, "attestation bundle").await?;
        let too_large = || ForgeError::Decode("attestation bundle too large".into());
        let size = snap::raw::decompress_len(&compressed)
            .map_err(|e| ForgeError::Decode(format!("attestation bundle: {e}")))?;
        if size > MAX_ATTESTATION_BYTES {
            return Err(too_large());
        }
        snap::raw::Decoder::new()
            .decompress_vec(&compressed)
            .map_err(|e| ForgeError::Decode(format!("attestation bundle: {e}")))
    }

    async fn stream(&self, url: &str) -> Result<Download, ForgeError> {
        use futures_util::TryStreamExt;
        self.guard.check(url)?;
        let resp = self
            .downloads
            .get(url)
            // The bytes as published: their SHA-256 is checked.
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(|e| ForgeError::Network(e.without_url().to_string()))?;
        match resp.status() {
            s if s.is_success() => {}
            StatusCode::NOT_FOUND | StatusCode::GONE | StatusCode::FORBIDDEN => {
                return Err(ForgeError::NotFound);
            }
            other => {
                return Err(ForgeError::Status {
                    status: other.as_u16(),
                });
            }
        }
        Ok(Download {
            content_length: resp.content_length(),
            body: Box::pin(
                resp.bytes_stream()
                    .map_err(|e| ForgeError::Network(e.without_url().to_string())),
            ),
        })
    }
}

/// Ranged reads of a private asset: through its signed URL.
struct PrivateRange {
    private: std::sync::Arc<crate::private::PrivateAssets>,
    download_url: String,
}

#[async_trait]
impl crate::range::Fallback for PrivateRange {
    async fn url(&self) -> Result<String, shelf_core::range::RangeError> {
        use shelf_core::range::RangeError;
        self.private
            .signed_url(&self.download_url)
            .await
            .map_err(|e| match e {
                ForgeError::NotFound | ForgeError::Unauthorized => RangeError::NotFound,
                e if e.is_transient() => RangeError::Network(e.to_string()),
                e => RangeError::Protocol(e.to_string()),
            })
    }
}

pub(crate) fn check_status(status: StatusCode, headers: &HeaderMap) -> Result<(), ForgeError> {
    if status.is_success() {
        return Ok(());
    }
    let rate = parse_rate_limit(headers);
    let quota_exhausted = rate.is_some_and(|r| r.remaining == 0);
    match status {
        StatusCode::NOT_FOUND => Err(ForgeError::NotFound),
        StatusCode::UNAUTHORIZED => Err(ForgeError::Unauthorized),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
            if quota_exhausted || headers.contains_key("retry-after") =>
        {
            let reset_at = retry_after(headers)
                .or(rate.map(|r| r.reset_at))
                .unwrap_or_else(|| Utc::now() + chrono::Duration::minutes(1));
            Err(ForgeError::RateLimited { reset_at })
        }
        // A 403 without quota headers: the token cannot see the repository.
        StatusCode::FORBIDDEN => Err(ForgeError::NotFound),
        other => Err(ForgeError::Status {
            status: other.as_u16(),
        }),
    }
}

fn header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

fn parse_rate_limit(headers: &HeaderMap) -> Option<RateLimit> {
    let remaining = header_u64(headers, "x-ratelimit-remaining")?;
    let reset = header_u64(headers, "x-ratelimit-reset")?;
    Some(RateLimit {
        remaining: u32::try_from(remaining).unwrap_or(u32::MAX),
        reset_at: Utc.timestamp_opt(i64::try_from(reset).ok()?, 0).single()?,
    })
}

fn retry_after(headers: &HeaderMap) -> Option<DateTime<Utc>> {
    let secs = header_u64(headers, "retry-after")?;
    Some(Utc::now() + chrono::Duration::seconds(i64::try_from(secs).ok()?))
}

/// `Link: <url>; rel="next", <url>; rel="last"`
fn next_link(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(LINK)?.to_str().ok()?;
    value.split(',').find_map(|part| {
        let (url, params) = part.split_once(';')?;
        params
            .split(';')
            .any(|p| p.trim() == r#"rel="next""#)
            .then(|| {
                url.trim()
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_owned()
            })
    })
}

/// A response body, at most `max` bytes, whatever the server announces.
async fn read_capped(
    resp: reqwest::Response,
    max: usize,
    what: &str,
) -> Result<Vec<u8>, ForgeError> {
    use futures_util::StreamExt;
    let too_large = || ForgeError::Decode(format!("{what} too large"));
    if resp.content_length().is_some_and(|l| l > max as u64) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| ForgeError::Network(e.without_url().to_string()))?;
        if body.len() + chunk.len() > max {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[derive(Deserialize)]
struct ApiAttestations {
    #[serde(default)]
    attestations: Vec<ApiAttestation>,
}

#[derive(Deserialize)]
struct ApiAttestation {
    /// Inline, or null when offloaded to `bundle_url`.
    #[serde(default)]
    bundle: Option<serde_json::Value>,
    #[serde(default)]
    bundle_url: Option<String>,
    /// `user` (a workflow's), or `github` (GitHub's own).
    #[serde(default)]
    initiator: Option<String>,
}

#[derive(Deserialize)]
struct ApiRelease {
    id: u64,
    tag_name: String,
    name: Option<String>,
    draft: bool,
    prerelease: bool,
    published_at: Option<DateTime<Utc>>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
    html_url: Option<String>,
}

impl ApiRelease {
    /// None for drafts (unpublished: no `published_at`).
    fn into_release(self) -> Option<ForgeRelease> {
        let published_at = self.published_at.filter(|_| !self.draft)?;
        Some(ForgeRelease {
            id: self.id.to_string(),
            tag: self.tag_name,
            name: self.name.filter(|n| !n.is_empty()),
            prerelease: self.prerelease,
            published_at,
            assets: self.assets.into_iter().map(ApiAsset::into_asset).collect(),
            url: self.html_url,
        })
    }
}

#[derive(Deserialize)]
struct ApiAsset {
    id: u64,
    name: String,
    size: u64,
    /// `sha256:<hex>`, published since June 2025.
    digest: Option<String>,
    browser_download_url: String,
    content_type: Option<String>,
}

impl ApiAsset {
    fn into_asset(self) -> ForgeAsset {
        ForgeAsset {
            id: self.id.to_string(),
            sha256: self.digest.as_deref().and_then(parse_sha256),
            sha256_claimed: false,
            name: self.name,
            size: self.size,
            download_url: self.browser_download_url,
            content_type: self.content_type,
        }
    }
}

#[derive(Deserialize)]
struct GhSearch {
    items: Vec<GhRepo>,
}

#[derive(Deserialize)]
struct GhRepo {
    name: String,
    owner: GhOwner,
    description: Option<String>,
    #[serde(default)]
    stargazers_count: u64,
    #[serde(default)]
    private: bool,
}

#[derive(Deserialize)]
struct GhVisibility {
    private: bool,
}

#[derive(Deserialize)]
struct GhOwner {
    login: String,
}

/// GitHub search syntax: `cli/gh` searches `gh` among `cli`'s repositories;
/// anything else is a name search. Qualifiers typed by the user are dropped.
fn search_query(input: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .collect()
    };
    let input = input.trim().trim_start_matches("https://github.com/");
    match input.split_once('/') {
        Some((owner, name)) if !clean(owner).is_empty() => {
            let (owner, name) = (clean(owner), clean(name));
            if name.is_empty() {
                format!("user:{owner}")
            } else {
                format!("{name} in:name user:{owner}")
            }
        }
        _ => {
            let name = clean(input);
            if name.is_empty() {
                name
            } else {
                format!("{name} in:name")
            }
        }
    }
}

fn parse_sha256(digest: &str) -> Option<String> {
    let hex = digest.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hex.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderValue;

    use super::*;

    #[test]
    fn search_queries_follow_github_syntax() {
        assert_eq!(search_query("ripgrep"), "ripgrep in:name");
        assert_eq!(search_query("cli/g"), "g in:name user:cli");
        assert_eq!(search_query("cli/"), "user:cli");
        assert_eq!(
            search_query("https://github.com/cli/cli"),
            "cli in:name user:cli"
        );
        assert_eq!(
            search_query("x user:evil stars:>1"),
            "xuserevilstars1 in:name"
        );
        assert_eq!(search_query("  "), "");
    }

    #[test]
    fn digests_keep_only_valid_sha256() {
        let hex = "AB".repeat(32);
        assert_eq!(
            parse_sha256(&format!("sha256:{hex}")),
            Some(hex.to_lowercase())
        );
        assert_eq!(parse_sha256("sha512:abcd"), None);
        assert_eq!(parse_sha256("sha256:xyz"), None);
    }

    #[test]
    fn next_link_is_extracted() {
        let mut headers = HeaderMap::new();
        headers.insert(
            LINK,
            HeaderValue::from_static(
                r#"<https://api.github.com/x?page=2>; rel="next", <https://api.github.com/x?page=5>; rel="last""#,
            ),
        );
        assert_eq!(
            next_link(&headers).as_deref(),
            Some("https://api.github.com/x?page=2")
        );
        headers.insert(
            LINK,
            HeaderValue::from_static(r#"<https://a/x?page=1>; rel="prev""#),
        );
        assert_eq!(next_link(&headers), None);
    }
}
