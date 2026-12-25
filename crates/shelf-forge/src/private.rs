//! Assets of private GitHub repositories.
//!
//! Their public download URL answers 404. With a token, the API asset
//! endpoint answers a redirect to a short-lived signed URL: that URL is
//! followed by hand, without the token, and never leaves the server (the
//! binary cache proxies the bytes; clients are never redirected to it).

use reqwest::header::{ACCEPT, AUTHORIZATION, LOCATION, USER_AGENT};
use reqwest::{Client, Url};
use serde::Deserialize;

use crate::guard::Guard;
use crate::types::ForgeError;

pub(crate) struct PrivateAssets {
    /// Never follows redirects: the token must not travel with one.
    client: Client,
    base_url: String,
    token: String,
}

#[derive(Deserialize)]
struct Release {
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    url: String,
}

impl PrivateAssets {
    /// `guard`: the forge's, so the API host resolves as it does for the
    /// other clients, through the same proxy.
    pub(crate) fn new(guard: &Guard, base_url: &str, token: &str) -> Result<Self, ForgeError> {
        let client = guard
            .client()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| ForgeError::Network(e.to_string()))?;
        Ok(Self {
            client,
            base_url: base_url.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
        })
    }

    /// The signed URL serving the asset behind `download_url`
    /// (`…/{owner}/{repo}/releases/download/{tag}/{name}`). It carries no
    /// token; only the server may use it.
    pub(crate) async fn signed_url(&self, download_url: &str) -> Result<String, ForgeError> {
        let (owner, repo, tag, name) =
            split_download_url(download_url).ok_or(ForgeError::NotFound)?;
        let release_url = format!("{}/repos/{owner}/{repo}/releases/tags/{tag}", self.base_url);
        let resp = self
            .client
            .get(&release_url)
            .header(ACCEPT, "application/vnd.github+json")
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(
                USER_AGENT,
                concat!("forgeshelf/", env!("CARGO_PKG_VERSION")),
            )
            .send()
            .await
            .map_err(network)?;
        crate::github::check_status(resp.status(), resp.headers())?;
        let release: Release = resp
            .json()
            .await
            .map_err(|e| ForgeError::Decode(e.without_url().to_string()))?;
        let asset = release
            .assets
            .into_iter()
            .find(|a| a.name == name)
            .ok_or(ForgeError::NotFound)?;
        // The token goes to the API host only.
        if !asset.url.starts_with(&format!("{}/", self.base_url)) {
            log::warn!("ignoring an asset URL outside {}", self.base_url);
            return Err(ForgeError::NotFound);
        }

        let resp = self
            .client
            .get(&asset.url)
            .header(ACCEPT, "application/octet-stream")
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(
                USER_AGENT,
                concat!("forgeshelf/", env!("CARGO_PKG_VERSION")),
            )
            .send()
            .await
            .map_err(network)?;
        if !resp.status().is_redirection() {
            crate::github::check_status(resp.status(), resp.headers())?;
            // A 200 would need the token on every read: not supported.
            return Err(ForgeError::Status {
                status: resp.status().as_u16(),
            });
        }
        let location = resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| ForgeError::Decode("asset redirect without Location".into()))?;
        let base = Url::parse(&asset.url).map_err(|e| ForgeError::Decode(e.to_string()))?;
        Ok(base
            .join(location)
            .map_err(|e| ForgeError::Decode(e.to_string()))?
            .into())
    }
}

/// `(owner, repo)` of a release download URL.
pub(crate) fn repository_of(download_url: &str) -> Option<(String, String)> {
    split_download_url(download_url).map(|(owner, repo, _, _)| (owner, repo))
}

/// `(owner, repo, tag, name)` of `…/{owner}/{repo}/releases/download/{tag}/{name}`:
/// owner, repo and tag as they appear (URL-encoded, ready for an API path),
/// the name decoded (to compare with the API's asset names).
fn split_download_url(url: &str) -> Option<(String, String, String, String)> {
    let path = Url::parse(url).ok()?.path().to_owned();
    let (before, after) = path.split_once("/releases/download/")?;
    let mut owner_repo = before.rsplitn(3, '/');
    let repo = owner_repo.next().filter(|s| !s.is_empty())?;
    let owner = owner_repo.next().filter(|s| !s.is_empty())?;
    // Tags may contain slashes, names never do.
    let (tag, name) = after.rsplit_once('/')?;
    if tag.is_empty() || name.is_empty() {
        return None;
    }
    Some((owner.into(), repo.into(), tag.into(), percent_decode(name)?))
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn network(e: reqwest::Error) -> ForgeError {
    ForgeError::Network(e.without_url().to_string())
}

#[cfg(test)]
mod tests {
    use super::split_download_url;

    #[test]
    fn download_urls_are_split() {
        let parts = |u| split_download_url(u).unwrap();
        assert_eq!(
            parts("https://github.com/o/r/releases/download/v1.2/tool_1.2_amd64.deb"),
            (
                "o".into(),
                "r".into(),
                "v1.2".into(),
                "tool_1.2_amd64.deb".into()
            )
        );
        // GitHub Enterprise, a tag with a slash, an encoded name.
        assert_eq!(
            parts("https://ghe.example/o/r/releases/download/app/v2/a%2Bb.rpm"),
            ("o".into(), "r".into(), "app/v2".into(), "a+b.rpm".into())
        );
        for bad in [
            "https://github.com/o/r/archive/v1.tar.gz",
            "https://github.com/r/releases/download/v1/x",
            "https://github.com/o/r/releases/download/x",
            "not a url",
        ] {
            assert!(split_download_url(bad).is_none(), "{bad}");
        }
    }
}
