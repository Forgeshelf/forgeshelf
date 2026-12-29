//! Bounded reads of forge answers, and bounded memos of what was looked up.

use std::collections::{HashMap, HashSet};

use crate::types::ForgeError;

/// The largest JSON answer read from a forge: a page of releases with many
/// assets stays far below.
pub(crate) const MAX_JSON_BYTES: usize = 16 << 20;

/// Entries a memo holds at most; past that it starts over.
pub(crate) const MAX_MEMO_ENTRIES: usize = 10_000;

/// A response body, at most `max` bytes, whatever the server announces.
pub(crate) async fn read_capped(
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

/// A JSON answer, at most `MAX_JSON_BYTES`.
pub(crate) async fn json<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
) -> Result<T, ForgeError> {
    let body = read_capped(resp, MAX_JSON_BYTES, "forge answer").await?;
    serde_json::from_slice(&body).map_err(|e| ForgeError::Decode(e.to_string()))
}

/// A listing cut at `pages`: failing it keeps the releases already
/// stored, which a truncated list would have dropped.
pub(crate) fn too_many_pages(repo: &crate::types::RepoRef, pages: usize) -> ForgeError {
    log::warn!("{repo}: release listing stopped after {pages} pages");
    ForgeError::Decode(format!(
        "more than {pages} pages of releases without reaching the end"
    ))
}

/// Memo of a repository's files, by repository and file key.
pub(crate) type Memo<V> = HashMap<(String, String), V>;

pub(crate) fn remember<V>(memo: &mut Memo<V>, key: (String, String), value: V) {
    if memo.len() >= MAX_MEMO_ENTRIES && !memo.contains_key(&key) {
        memo.clear();
    }
    memo.insert(key, value);
}

/// Forget `repo`'s entries but those of `listed`: the files of releases
/// no longer listed are not asked about again.
pub(crate) fn keep_listed<V>(memo: &mut Memo<V>, repo: &str, listed: &HashSet<String>) {
    memo.retain(|(r, key), _| r != repo || listed.contains(key));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memos_stay_bounded_and_forget_unlisted_files() {
        let mut memo = Memo::new();
        for i in 0..MAX_MEMO_ENTRIES {
            remember(&mut memo, ("o/r".into(), i.to_string()), i);
        }
        remember(&mut memo, ("o/r".into(), "0".into()), 0);
        assert_eq!(memo.len(), MAX_MEMO_ENTRIES, "a known key does not reset");
        remember(&mut memo, ("o/r".into(), "new".into()), 1);
        assert_eq!(memo.len(), 1);

        remember(&mut memo, ("o/r".into(), "old".into()), 2);
        remember(&mut memo, ("o/other".into(), "old".into()), 3);
        keep_listed(&mut memo, "o/r", &HashSet::from(["new".to_owned()]));
        let mut left: Vec<_> = memo.keys().cloned().collect();
        left.sort();
        assert_eq!(
            left,
            [
                ("o/other".to_owned(), "old".to_owned()),
                ("o/r".to_owned(), "new".to_owned())
            ]
        );
    }
}
