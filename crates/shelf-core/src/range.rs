//! Random access to a remote file, for reading package headers without
//! downloading the whole package.
//!
//! A [`RangeReader`] reads arbitrary byte ranges (an HTTP `Range` request
//! for a forge asset, a slice in tests). Parsers do not use it directly:
//! they go through a [`LadderReader`], which keeps the prefix already read
//! in memory and grows it in a few large steps (64 KiB, 256 KiB, 1 MiB…).
//! A `.deb` control member or an `.rpm` header almost always fits in the
//! first step, so most packages cost one request; a large header costs one
//! or two more, never one per field.

use async_trait::async_trait;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RangeError {
    /// The header does not fit within the largest step of the ladder.
    #[error("header larger than {limit} bytes")]
    TooLarge { limit: u64 },
    /// The file ended before the requested range: truncated or not a
    /// package of the expected format.
    #[error("unexpected end of file at byte {size}")]
    UnexpectedEof { size: u64 },
    /// The file is gone or no longer accessible.
    #[error("file not found or not accessible")]
    NotFound,
    /// The server answered with something other than the requested bytes.
    #[error("invalid range response: {0}")]
    Protocol(String),
    #[error("network error: {0}")]
    Network(String),
}

impl RangeError {
    /// Whether retrying later may succeed.
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Network(_))
    }
}

/// Reads byte ranges of a file.
#[async_trait]
pub trait RangeReader: Send + Sync {
    /// Reads `len` bytes from `offset`. Returns fewer bytes only when the
    /// file ends before `offset + len` (none at or past the end).
    async fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>, RangeError>;
}

/// An in-memory file, for tests and fixtures.
#[async_trait]
impl RangeReader for [u8] {
    async fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>, RangeError> {
        let start = usize::try_from(offset).map_or(self.len(), |o| o.min(self.len()));
        let end =
            usize::try_from(offset.saturating_add(len)).map_or(self.len(), |e| e.min(self.len()));
        Ok(self[start..end].to_vec())
    }
}

#[async_trait]
impl RangeReader for Vec<u8> {
    async fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>, RangeError> {
        self.as_slice().read_at(offset, len).await
    }
}

/// Default prefix sizes: one request for nearly every package, a hard
/// limit well above the largest real headers.
pub const DEFAULT_LADDER: &[u64] = &[
    64 * 1024,
    256 * 1024,
    1024 * 1024,
    4 * 1024 * 1024,
    16 * 1024 * 1024,
];

/// A growing, cached prefix of a file, read in ladder steps.
///
/// `read(offset, len)` serves bytes from the prefix already in memory, and
/// only when the range goes past it, fetches the missing part up to the
/// next step that covers the range. Bytes are never fetched twice.
pub struct LadderReader<R: ?Sized> {
    steps: Vec<u64>,
    state: Prefix,
    inner: Box<R>,
}

#[derive(Default)]
struct Prefix {
    bytes: Vec<u8>,
    /// The file ended within the prefix: nothing more to fetch.
    complete: bool,
    requests: u32,
}

impl<R: RangeReader + ?Sized> LadderReader<R> {
    pub fn new(inner: Box<R>) -> Self {
        Self::with_steps(inner, DEFAULT_LADDER)
    }

    /// `steps`: increasing prefix sizes; the last one is the limit.
    pub fn with_steps(inner: Box<R>, steps: &[u64]) -> Self {
        assert!(
            !steps.is_empty() && steps.windows(2).all(|w| w[0] < w[1]),
            "ladder steps must be non-empty and increasing"
        );
        Self {
            steps: steps.to_vec(),
            state: Prefix::default(),
            inner,
        }
    }

    /// Exactly `len` bytes from `offset`.
    pub async fn read(&mut self, offset: u64, len: u64) -> Result<&[u8], RangeError> {
        let end = offset.checked_add(len).ok_or(RangeError::TooLarge {
            limit: self.limit(),
        })?;
        self.ensure(end).await?;
        let available = self.state.bytes.len() as u64;
        if end > available {
            return Err(RangeError::UnexpectedEof { size: available });
        }
        // Both bounds are within the in-memory prefix, hence fit in usize.
        Ok(&self.state.bytes[offset as usize..end as usize])
    }

    /// Number of requests made so far.
    pub fn requests(&self) -> u32 {
        self.state.requests
    }

    fn limit(&self) -> u64 {
        *self.steps.last().expect("non-empty ladder")
    }

    async fn ensure(&mut self, end: u64) -> Result<(), RangeError> {
        let state = &mut self.state;
        let have = state.bytes.len() as u64;
        if end <= have || state.complete {
            return Ok(());
        }
        let target =
            self.steps
                .iter()
                .copied()
                .find(|&step| step >= end)
                .ok_or(RangeError::TooLarge {
                    limit: *self.steps.last().expect("non-empty ladder"),
                })?;
        let want = target - have;
        let chunk = self.inner.read_at(have, want).await?;
        state.requests += 1;
        if (chunk.len() as u64) > want {
            return Err(RangeError::Protocol(format!(
                "asked for {want} bytes, got {}",
                chunk.len()
            )));
        }
        if (chunk.len() as u64) < want {
            state.complete = true;
        }
        state.bytes.extend_from_slice(&chunk);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(size: usize) -> Box<[u8]> {
        (0..size).map(|i| (i % 251) as u8).collect()
    }

    #[tokio::test]
    async fn slices_read_within_bounds() {
        let data = [1u8, 2, 3, 4, 5];
        assert_eq!(data[..].read_at(1, 3).await.unwrap(), [2, 3, 4]);
        assert_eq!(data[..].read_at(3, 10).await.unwrap(), [4, 5]);
        assert!(data[..].read_at(9, 2).await.unwrap().is_empty());
        assert!(data[..].read_at(u64::MAX, 2).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn small_reads_cost_one_request() {
        let mut reader = LadderReader::with_steps(file(10_000), &[100, 1000, 5000]);
        assert_eq!(
            reader.read(0, 8).await.unwrap(),
            (0..8).collect::<Vec<u8>>()
        );
        assert_eq!(reader.read(60, 40).await.unwrap().len(), 40);
        assert_eq!(reader.requests(), 1);
    }

    #[tokio::test]
    async fn reads_past_the_prefix_climb_the_ladder_without_refetching() {
        let mut reader = LadderReader::with_steps(file(10_000), &[100, 1000, 5000]);
        reader.read(0, 10).await.unwrap();
        // 100..1200 needs the 5000 step: one request for bytes 100..5000.
        let bytes = reader.read(100, 1100).await.unwrap();
        assert_eq!(bytes[0], 100);
        assert_eq!(reader.requests(), 2);
        reader.read(4000, 1000).await.unwrap();
        assert_eq!(reader.requests(), 2);
    }

    #[tokio::test]
    async fn headers_above_the_last_step_are_refused() {
        let mut reader = LadderReader::with_steps(file(10_000), &[100, 1000]);
        assert_eq!(
            reader.read(900, 200).await,
            Err(RangeError::TooLarge { limit: 1000 })
        );
        assert_eq!(
            reader.read(u64::MAX, 2).await,
            Err(RangeError::TooLarge { limit: 1000 })
        );
    }

    #[tokio::test]
    async fn short_files_end_the_ladder() {
        let mut reader = LadderReader::with_steps(file(150), &[100, 1000]);
        // Bytes 90..140 need the 1000 step, which returns the whole file.
        assert_eq!(reader.read(90, 50).await.unwrap().len(), 50);
        assert_eq!(
            reader.read(140, 20).await,
            Err(RangeError::UnexpectedEof { size: 150 })
        );
        // The end of the file is known: no further request.
        assert_eq!(reader.requests(), 1);
    }

    struct Liar;

    #[async_trait]
    impl RangeReader for Liar {
        async fn read_at(&self, _offset: u64, len: u64) -> Result<Vec<u8>, RangeError> {
            Ok(vec![0; len as usize + 1])
        }
    }

    #[tokio::test]
    async fn oversized_answers_are_rejected() {
        let mut reader = LadderReader::with_steps(Box::new(Liar), &[100]);
        assert!(matches!(
            reader.read(0, 1).await,
            Err(RangeError::Protocol(_))
        ));
    }
}
