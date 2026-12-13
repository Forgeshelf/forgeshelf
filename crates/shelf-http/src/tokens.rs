//! Read and API tokens: generation, hashing, and the HTTP Basic credentials of
//! package clients.

use actix_web::HttpRequest;
use actix_web::http::header;
use base64::Engine;
use chrono::{Duration, Utc};
use rand::RngCore;
use sha2::{Digest, Sha256};
use shelf_core::access::Subject;
use shelf_core::api_token::API_TOKEN_PREFIX;
use shelf_core::repository::{ReadTokenRepository, Result, UserRepository};
use shelf_core::token::TOKEN_PREFIX;

/// `last_used_at` is written at most this often per token.
const TOUCH_EVERY_SECS: i64 = 60;

/// A new random read token: prefix + 32 random bytes in URL-safe base64.
pub fn generate() -> String {
    with_prefix(TOKEN_PREFIX)
}

/// A new random API token, made the same way with its own prefix.
pub fn generate_api() -> String {
    with_prefix(API_TOKEN_PREFIX)
}

fn with_prefix(prefix: &str) -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!(
        "{prefix}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

/// What is stored: tokens are random, a fast hash is enough.
pub fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The password of `Authorization: Basic …`; the user name is ignored
/// (clients need one: any value works).
fn basic_password(req: &HttpRequest) -> Option<String> {
    let value = req.headers().get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, encoded) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let credentials = String::from_utf8(decoded).ok()?;
    let (_, password) = credentials.split_once(':')?;
    Some(password.to_owned())
}

/// The subject of a request to a package repository: the token's when
/// valid Basic credentials carry one, anonymous otherwise. A token stops
/// working when its creator's account is disabled.
pub async fn repository_subject<R>(req: &HttpRequest, repo: &R) -> Result<Subject>
where
    R: ReadTokenRepository + UserRepository,
{
    let Some(password) = basic_password(req) else {
        return Ok(Subject::Anonymous);
    };
    let now = Utc::now();
    let Some(token) = repo.find_read_token_by_hash(&hash(&password)).await? else {
        return Ok(Subject::Anonymous);
    };
    if !token.is_active(now) {
        return Ok(Subject::Anonymous);
    }
    if repo
        .find_user(token.created_by)
        .await?
        .is_none_or(|creator| creator.is_disabled())
    {
        return Ok(Subject::Anonymous);
    }
    if token
        .last_used_at
        .is_none_or(|at| now - at >= Duration::seconds(TOUCH_EVERY_SECS))
    {
        // Best effort: a busy database must not fail the download.
        if let Err(e) = repo.touch_read_token(token.id, now).await {
            log::warn!("recording the use of read token {} failed: {e}", token.id);
        }
    }
    Ok(Subject::Token(token.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::test::TestRequest;

    #[test]
    fn tokens_are_random_prefixed_and_hashed() {
        let a = generate();
        assert!(a.starts_with("fsr_"));
        assert_eq!(a.len(), 4 + 43);
        assert_ne!(a, generate());
        assert_eq!(hash(&a).len(), 64);
        assert_eq!(hash(&a), hash(&a));
        let api = generate_api();
        assert!(api.starts_with("fsa_") && api.len() == 4 + 43);
    }

    #[test]
    fn basic_credentials_give_the_password() {
        let encoded = base64::engine::general_purpose::STANDARD.encode("apt:fsr_secret");
        let req = TestRequest::default()
            .insert_header(("Authorization", format!("Basic {encoded}")))
            .to_http_request();
        assert_eq!(basic_password(&req).as_deref(), Some("fsr_secret"));
        let bearer = TestRequest::default()
            .insert_header(("Authorization", "Bearer x"))
            .to_http_request();
        assert_eq!(basic_password(&bearer), None);
        assert_eq!(
            basic_password(&TestRequest::default().to_http_request()),
            None
        );
    }
}
