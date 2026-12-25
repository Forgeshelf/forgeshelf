//! Downloads from hosts no configured forge serves: never with credentials.

use async_trait::async_trait;
use reqwest::{Client, StatusCode};
use shelf_core::model::ForgeKind;
use shelf_core::range::RangeReader;

use crate::guard::Guard;
use crate::range::HttpRangeReader;
use crate::types::{Download, Forge, ForgeError, ReleaseList, RepoRef, SourceOrigin};

pub struct Anonymous {
    client: Client,
    guard: Guard,
}

impl Anonymous {
    pub fn new() -> Result<Self, ForgeError> {
        Self::with_guard(Guard::strict())
    }

    pub fn with_guard(guard: Guard) -> Result<Self, ForgeError> {
        Ok(Self {
            client: guard
                .client()
                .connect_timeout(std::time::Duration::from_secs(10))
                .read_timeout(std::time::Duration::from_secs(60))
                .build()
                .map_err(|e| ForgeError::Network(e.to_string()))?,
            guard,
        })
    }
}

#[async_trait]
impl Forge for Anonymous {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Github
    }

    async fn list_releases(
        &self,
        _: &RepoRef,
        _: Option<&str>,
        _: usize,
    ) -> Result<ReleaseList, ForgeError> {
        Err(ForgeError::NotFound)
    }

    fn range_reader(&self, _: &SourceOrigin, download_url: &str) -> Box<dyn RangeReader> {
        Box::new(HttpRangeReader::new(
            self.client.clone(),
            self.guard.clone(),
            download_url,
        ))
    }

    async fn download(&self, _: &SourceOrigin, download_url: &str) -> Result<Download, ForgeError> {
        stream(&self.client, &self.guard, download_url).await
    }
}

/// Streams `url` with `client`, as published (no content encoding).
pub(crate) async fn stream(
    client: &Client,
    guard: &Guard,
    url: &str,
) -> Result<Download, ForgeError> {
    use futures_util::TryStreamExt;
    guard.check(url)?;
    let resp = client
        .get(url)
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(|e| ForgeError::Network(e.without_url().to_string()))?;
    match resp.status() {
        s if s.is_success() => {}
        StatusCode::NOT_FOUND
        | StatusCode::GONE
        | StatusCode::FORBIDDEN
        | StatusCode::UNAUTHORIZED => {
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
