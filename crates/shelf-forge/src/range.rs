//! HTTP `Range` reads of release assets.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_RANGE, RANGE};
use reqwest::{Client, StatusCode};
use shelf_core::range::{RangeError, RangeReader};

use crate::guard::Guard;
use crate::origin::Origin;

/// Reads byte ranges of a downloadable asset over HTTP.
///
/// GitHub answers a download URL with a redirect to a short-lived signed
/// URL on its CDN. The reader follows it, keeps the URL it landed on and
/// sends the next ranges there directly; when that URL has expired, it goes
/// through the download URL again. Servers that ignore `Range` and send the
/// whole file are handled too: the body is read only up to the bytes asked
/// for. A forge's credentials go only to URLs on its origin: never to the
/// URL a redirect landed on elsewhere, on that read or the next ones.
pub struct HttpRangeReader {
    /// Never carries credentials.
    client: Client,
    /// Refuses URLs naming an internal address.
    guard: Guard,
    /// Carries the forge's credentials, for URLs on its origin only.
    credentials: Option<(Client, Guard, Origin)>,
    url: String,
    resolved: Mutex<Option<String>>,
    fallback: Option<Arc<dyn Fallback>>,
}

/// Where to read when the URL is not found: a private asset's signed URL.
#[async_trait]
pub trait Fallback: Send + Sync {
    async fn url(&self) -> Result<String, RangeError>;
}

impl HttpRangeReader {
    pub fn new(client: Client, guard: Guard, url: impl Into<String>) -> Self {
        Self {
            client,
            credentials: None,
            guard,
            url: url.into(),
            resolved: Mutex::new(None),
            fallback: None,
        }
    }

    /// Reads from `fallback`'s URL when the URL itself is not found.
    #[must_use]
    pub fn with_fallback(mut self, fallback: Arc<dyn Fallback>) -> Self {
        self.fallback = Some(fallback);
        self
    }

    /// Sends `client`'s credentials to URLs on `origin`, under `guard`.
    #[must_use]
    pub(crate) fn with_credentials(mut self, client: Client, guard: Guard, origin: Origin) -> Self {
        self.credentials = Some((client, guard, origin));
        self
    }

    fn client_for(&self, url: &str) -> (&Client, &Guard) {
        match &self.credentials {
            Some((client, guard, origin)) if origin.contains(url) => (client, guard),
            _ => (&self.client, &self.guard),
        }
    }

    fn resolved(&self) -> Option<String> {
        self.resolved.lock().expect("resolved URL lock").clone()
    }

    fn set_resolved(&self, url: Option<String>) {
        *self.resolved.lock().expect("resolved URL lock") = url;
    }

    async fn fetch(&self, url: &str, offset: u64, len: u64) -> Result<Fetched, RangeError> {
        let (client, guard) = self.client_for(url);
        guard
            .check(url)
            .map_err(|e| RangeError::Protocol(e.to_string()))?;
        let last = offset.saturating_add(len - 1);
        let mut resp = client
            .get(url)
            .header(RANGE, format!("bytes={offset}-{last}"))
            // A compressed body would make the byte offsets meaningless.
            .header(ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(network)?;
        let final_url = resp.url().as_str().to_owned();

        let skip = match resp.status() {
            StatusCode::PARTIAL_CONTENT => {
                let start = content_range_start(resp.headers().get(CONTENT_RANGE))?;
                if start != offset {
                    return Err(RangeError::Protocol(format!(
                        "asked for bytes from {offset}, got bytes from {start}"
                    )));
                }
                0
            }
            // `Range` ignored: the body is the whole file.
            StatusCode::OK => offset,
            StatusCode::RANGE_NOT_SATISFIABLE => {
                return Ok(Fetched {
                    bytes: Vec::new(),
                    final_url,
                });
            }
            StatusCode::NOT_FOUND
            | StatusCode::GONE
            | StatusCode::UNAUTHORIZED
            | StatusCode::FORBIDDEN => return Err(RangeError::NotFound),
            status if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() => {
                return Err(RangeError::Network(format!("HTTP status {status}")));
            }
            status => {
                return Err(RangeError::Protocol(format!(
                    "unexpected HTTP status {status}"
                )));
            }
        };

        let bytes = read_body(&mut resp, skip, len).await?;
        Ok(Fetched { bytes, final_url })
    }
}

struct Fetched {
    bytes: Vec<u8>,
    final_url: String,
}

#[async_trait]
impl RangeReader for HttpRangeReader {
    async fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>, RangeError> {
        if len == 0 {
            return Ok(Vec::new());
        }
        if let Some(url) = self.resolved() {
            match self.fetch(&url, offset, len).await {
                // The signed URL expired: resolve the download URL again.
                Err(RangeError::NotFound) => self.set_resolved(None),
                other => return other.map(|f| f.bytes),
            }
        }
        let fetched = match (self.fetch(&self.url, offset, len).await, &self.fallback) {
            (Err(RangeError::NotFound), Some(fallback)) => {
                let url = fallback.url().await?;
                let fetched = self.fetch(&url, offset, len).await?;
                self.set_resolved(Some(fetched.final_url.clone()));
                return Ok(fetched.bytes);
            }
            (fetched, _) => fetched?,
        };
        self.set_resolved((fetched.final_url != self.url).then_some(fetched.final_url));
        Ok(fetched.bytes)
    }
}

/// Reads the body, drops its first `skip` bytes and keeps at most `len`.
async fn read_body(
    resp: &mut reqwest::Response,
    mut skip: u64,
    len: u64,
) -> Result<Vec<u8>, RangeError> {
    let capacity = usize::try_from(len).unwrap_or(usize::MAX).min(1 << 20);
    let mut out = Vec::with_capacity(capacity);
    while (out.len() as u64) < len {
        let Some(chunk) = resp.chunk().await.map_err(network)? else {
            break;
        };
        let mut chunk = &chunk[..];
        if skip > 0 {
            let dropped = usize::try_from(skip).unwrap_or(usize::MAX).min(chunk.len());
            chunk = &chunk[dropped..];
            skip -= dropped as u64;
        }
        let room = usize::try_from(len - out.len() as u64).unwrap_or(usize::MAX);
        out.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }
    Ok(out)
}

/// First byte of `Content-Range: bytes 0-65535/1234567`.
fn content_range_start(value: Option<&reqwest::header::HeaderValue>) -> Result<u64, RangeError> {
    let invalid = || RangeError::Protocol("missing or invalid Content-Range".into());
    let value = value.and_then(|v| v.to_str().ok()).ok_or_else(invalid)?;
    let range = value.trim().strip_prefix("bytes ").ok_or_else(invalid)?;
    let (start, _) = range.split_once('-').ok_or_else(invalid)?;
    start.trim().parse().map_err(|_| invalid())
}

fn network(e: reqwest::Error) -> RangeError {
    RangeError::Network(e.without_url().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[tokio::test]
    async fn the_forge_s_host_and_port_on_another_scheme_get_no_credentials() {
        use reqwest::header::{AUTHORIZATION, HeaderMap};
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(path("/x"))
            .respond_with(
                ResponseTemplate::new(206)
                    .insert_header("content-range", "bytes 0-3/4")
                    .set_body_bytes(b"data".to_vec()),
            )
            .mount(&server)
            .await;
        let guard = Guard::strict().exempting("127.0.0.1");
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer glpat"));
        let with_token = guard.client().default_headers(headers).build().unwrap();
        let port = server.address().port();
        let forge = Origin::parse(&format!("https://127.0.0.1:{port}")).unwrap();
        // An https forge whose download landed on http, same host and port.
        let reader = HttpRangeReader::new(
            guard.client().build().unwrap(),
            guard.clone(),
            format!("https://127.0.0.1:{port}/download"),
        )
        .with_credentials(with_token, guard, forge);
        reader.set_resolved(Some(format!("http://127.0.0.1:{port}/x")));
        for _ in 0..2 {
            assert_eq!(reader.read_at(0, 4).await.unwrap(), b"data");
        }
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(
            requests
                .iter()
                .all(|r| !r.headers.contains_key("authorization"))
        );
    }

    #[test]
    fn content_range_start_is_parsed() {
        let header = HeaderValue::from_static("bytes 100-199/5000");
        assert_eq!(content_range_start(Some(&header)), Ok(100));
        let star = HeaderValue::from_static("bytes 0-9/*");
        assert_eq!(content_range_start(Some(&star)), Ok(0));
        assert!(content_range_start(None).is_err());
        let unit = HeaderValue::from_static("items 0-9/10");
        assert!(content_range_start(Some(&unit)).is_err());
    }
}
