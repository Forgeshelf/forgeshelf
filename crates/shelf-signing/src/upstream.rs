//! Signatures upstream projects put next to their release files, checked
//! before Forgeshelf packages them: minisign and cosign (keyed blobs).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// Why an upstream signature is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct BadSignature(pub String);

fn bad(message: impl Into<String>) -> BadSignature {
    BadSignature(message.into())
}

/// Check a minisign signature file (`<file>.minisig`) of `data`, the
/// release asset `file_name`, against a public key (`RW…`): the key id,
/// the signature (of the data, or of its BLAKE2b-512 hash for the `ED`
/// prehashed kind), the global signature over the trusted comment, and
/// the file the trusted comment names (`file:<name>`, as minisign writes
/// it), if any: a signature moved to another file (another version or
/// architecture) does not count. With `tag`, the trusted comment must name
/// it, between characters a tag cannot hold.
pub fn verify_minisign(
    public_key: &str,
    signature: &str,
    data: &[u8],
    file_name: &str,
    tag: Option<&str>,
) -> Result<(), BadSignature> {
    use ed25519_dalek::{Signature, Verifier};
    let (key_id, key) = minisign_key(public_key)?;

    let mut lines = signature.lines();
    let _untrusted = lines
        .next()
        .filter(|l| l.starts_with("untrusted comment:"))
        .ok_or_else(|| bad("not a minisign signature file"))?;
    let sig = STANDARD
        .decode(lines.next().unwrap_or_default().trim())
        .map_err(|_| bad("the minisign signature is not base64"))?;
    let trusted = lines
        .next()
        .and_then(|l| l.strip_prefix("trusted comment: "))
        .ok_or_else(|| bad("the minisign signature has no trusted comment"))?;
    let global = STANDARD
        .decode(lines.next().unwrap_or_default().trim())
        .map_err(|_| bad("the minisign global signature is not base64"))?;
    if sig.len() != 2 + 8 + 64 || global.len() != 64 {
        return Err(bad("the minisign signature has the wrong size"));
    }
    let (kind, rest) = sig.split_at(2);
    let (sig_key_id, sig_bytes) = rest.split_at(8);
    if sig_key_id != key_id {
        return Err(bad("the file is signed with another minisign key"));
    }
    let sig_bytes: [u8; 64] = sig_bytes.try_into().expect("64 bytes");
    let message = match kind {
        b"Ed" => data.to_vec(),
        b"ED" => {
            use blake2::Digest;
            blake2::Blake2b512::digest(data).to_vec()
        }
        _ => return Err(bad("unknown minisign signature kind")),
    };
    key.verify_strict(&message, &Signature::from_bytes(&sig_bytes))
        .map_err(|_| bad("the minisign signature does not match the file"))?;
    let mut signed_comment = sig_bytes.to_vec();
    signed_comment.extend_from_slice(trusted.as_bytes());
    let global: [u8; 64] = global.try_into().expect("64 bytes");
    key.verify(&signed_comment, &Signature::from_bytes(&global))
        .map_err(|_| bad("the minisign trusted comment is not signed by the key"))?;
    // The name alone: some tools write the path the file was signed at.
    let named = trusted
        .split('\t')
        .find_map(|part| part.strip_prefix("file:"))
        .map(|named| named.rsplit(['/', '\\']).next().unwrap_or(named));
    if let Some(named) = named
        && named != file_name
    {
        return Err(BadSignature(format!(
            "the minisign signature is for {named}, not {file_name}"
        )));
    }
    match tag {
        Some(tag) if !names_tag(trusted, tag) => Err(BadSignature(format!(
            "the minisign trusted comment does not name the release's tag {tag}"
        ))),
        _ => Ok(()),
    }
}

/// Whether `comment` holds `tag` as a word between whitespace (or the
/// comment's ends): `v1.2` is not in `v1.2.3`, nor in `tag=v1.2`.
fn names_tag(comment: &str, tag: &str) -> bool {
    !tag.is_empty() && comment.split_whitespace().any(|word| word == tag)
}

/// A minisign public key: its 8-byte key id and its Ed25519 key.
fn minisign_key(public_key: &str) -> Result<([u8; 8], ed25519_dalek::VerifyingKey), BadSignature> {
    let key = STANDARD
        .decode(public_key.trim())
        .map_err(|_| bad("the minisign key is not base64"))?;
    let [b'E', b'd', rest @ ..] = key.as_slice() else {
        return Err(bad("not a minisign Ed25519 public key"));
    };
    let (Ok(key_id), Ok(key)) = (
        <[u8; 8]>::try_from(rest.get(..8).unwrap_or_default()),
        <[u8; 32]>::try_from(rest.get(8..).unwrap_or_default()),
    ) else {
        return Err(bad("the minisign key has the wrong size"));
    };
    let key = ed25519_dalek::VerifyingKey::from_bytes(&key)
        .map_err(|_| bad("the minisign key is not a valid Ed25519 key"))?;
    Ok((key_id, key))
}

fn cosign_key(public_key_pem: &str) -> Result<p256::ecdsa::VerifyingKey, BadSignature> {
    use p256::pkcs8::DecodePublicKey;
    p256::ecdsa::VerifyingKey::from_public_key_pem(public_key_pem.trim())
        .map_err(|_| bad("the cosign key is not a PEM ECDSA P-256 public key"))
}

/// Whether the keys of a recipe's upstream checks can verify anything:
/// checked when the recipe is saved, not at its first build.
pub fn check_keys(verify: &shelf_core::recipe::Verify) -> Result<(), BadSignature> {
    if let Some(key) = &verify.minisign_key {
        minisign_key(key)?;
    }
    if let Some(key) = &verify.cosign_key {
        cosign_key(key)?;
    }
    Ok(())
}

/// Check a cosign blob signature (`<file>.sig`: base64 of a DER ECDSA
/// signature, as `cosign sign-blob` writes it) of `data` against a PEM
/// public key (ECDSA P-256, SHA-256).
pub fn verify_cosign(
    public_key_pem: &str,
    signature: &str,
    data: &[u8],
) -> Result<(), BadSignature> {
    use p256::ecdsa::signature::Verifier;
    use p256::ecdsa::{DerSignature, VerifyingKey};
    let key: VerifyingKey = cosign_key(public_key_pem)?;
    let der = STANDARD
        .decode(signature.trim())
        .map_err(|_| bad("the cosign signature is not base64"))?;
    let sig = DerSignature::try_from(der.as_slice())
        .map_err(|_| bad("the cosign signature is not a DER ECDSA signature"))?;
    key.verify(data, &sig)
        .map_err(|_| bad("the cosign signature does not match the file"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATA: &[u8] = b"tool 1.0 checksums\n";

    fn minisign(prehashed: bool) -> (String, String) {
        use ed25519_dalek::{Signer, SigningKey};
        let key = SigningKey::from_bytes(&[7; 32]);
        let key_id = [1, 2, 3, 4, 5, 6, 7, 8];
        let mut public = b"Ed".to_vec();
        public.extend(key_id);
        public.extend(key.verifying_key().to_bytes());
        let message = if prehashed {
            use blake2::Digest;
            blake2::Blake2b512::digest(DATA).to_vec()
        } else {
            DATA.to_vec()
        };
        let sig = key.sign(&message).to_bytes();
        let mut line = if prehashed {
            b"ED".to_vec()
        } else {
            b"Ed".to_vec()
        };
        line.extend(key_id);
        line.extend(sig);
        let trusted = "timestamp:1700000000\tfile:SHA256SUMS";
        let mut comment = sig.to_vec();
        comment.extend(trusted.as_bytes());
        let global = key.sign(&comment).to_bytes();
        (
            STANDARD.encode(public),
            format!(
                "untrusted comment: signature from minisign secret key\n{}\ntrusted comment: {trusted}\n{}\n",
                STANDARD.encode(line),
                STANDARD.encode(global)
            ),
        )
    }

    #[test]
    fn a_minisign_tag_must_be_named_whole_in_the_trusted_comment() {
        let signed = |trusted: &str| {
            let (key, sig) = minisign(false);
            let k = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
            let mut lines: Vec<String> = sig.lines().map(str::to_owned).collect();
            let raw = STANDARD.decode(&lines[1]).unwrap();
            let mut comment = raw[10..].to_vec();
            comment.extend(trusted.as_bytes());
            use ed25519_dalek::Signer;
            lines[2] = format!("trusted comment: {trusted}");
            lines[3] = STANDARD.encode(k.sign(&comment).to_bytes());
            (key, lines.join("\n"))
        };
        let (key, sig) = signed("timestamp:1\tfile:SHA256SUMS\ttool v1.2.3");
        verify_minisign(&key, &sig, DATA, "SHA256SUMS", Some("v1.2.3")).unwrap();
        for other in ["v1.2", "1.2.3", "v1.2.3.1"] {
            let err = verify_minisign(&key, &sig, DATA, "SHA256SUMS", Some(other)).unwrap_err();
            assert!(
                err.0.contains("does not name the release's tag"),
                "{other}: {err}"
            );
        }
        let (key, sig) = minisign(false);
        assert!(verify_minisign(&key, &sig, DATA, "SHA256SUMS", Some("v1")).is_err());
        assert!(names_tag("tool\tv1.0", "v1.0"));
        assert!(names_tag("v1.0", "v1.0"));
        assert!(!names_tag("release=v1.0", "v1.0"));
        assert!(!names_tag("v1.0-rc1", "v1.0"));
        assert!(!names_tag("anything", ""));
    }

    #[test]
    fn minisign_signatures_are_checked() {
        for prehashed in [false, true] {
            let (key, sig) = minisign(prehashed);
            assert_eq!(key.len(), 56);
            verify_minisign(&key, &sig, DATA, "SHA256SUMS", None).unwrap();
            let err = verify_minisign(&key, &sig, b"other", "SHA256SUMS", None).unwrap_err();
            assert!(err.0.contains("does not match"), "{err}");
        }
        let (key, sig) = minisign(false);
        // Signed at a path, the file's name counts.
        let (_, at_path) = minisign(false);
        let at_path = {
            let k = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
            let mut lines: Vec<String> = at_path.lines().map(str::to_owned).collect();
            let sig = STANDARD.decode(&lines[1]).unwrap();
            let trusted = "timestamp:1\tfile:dist/SHA256SUMS\thashed";
            let mut comment = sig[10..].to_vec();
            comment.extend(trusted.as_bytes());
            use ed25519_dalek::Signer;
            lines[2] = format!("trusted comment: {trusted}");
            lines[3] = STANDARD.encode(k.sign(&comment).to_bytes());
            lines.join("\n")
        };
        verify_minisign(&key, &at_path, DATA, "SHA256SUMS", None).unwrap();
        // Without a file in the trusted comment, nothing to compare.
        let (_, bare) = minisign(false);
        let bare = {
            let k = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
            let mut lines: Vec<String> = bare.lines().map(str::to_owned).collect();
            let sig = STANDARD.decode(&lines[1]).unwrap();
            let trusted = "timestamp:1";
            let mut comment = sig[10..].to_vec();
            comment.extend(trusted.as_bytes());
            use ed25519_dalek::Signer;
            lines[2] = format!("trusted comment: {trusted}");
            lines[3] = STANDARD.encode(k.sign(&comment).to_bytes());
            lines.join("\n")
        };
        verify_minisign(&key, &bare, DATA, "anything", None).unwrap();
        // Moved to another file, the signature does not count.
        assert!(
            verify_minisign(&key, &sig, DATA, "SHA256SUMS-1.0", None)
                .unwrap_err()
                .0
                .contains("is for SHA256SUMS, not SHA256SUMS-1.0")
        );
        let tampered = sig.replace("file:SHA256SUMS", "file:EVIL");
        assert!(
            verify_minisign(&key, &tampered, DATA, "SHA256SUMS", None)
                .unwrap_err()
                .0
                .contains("trusted comment")
        );
        let other_key = |key_id: [u8; 8]| {
            let k = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
            let mut p = b"Ed".to_vec();
            p.extend(key_id);
            p.extend(k.verifying_key().to_bytes());
            STANDARD.encode(p)
        };
        assert!(
            verify_minisign(&other_key([9; 8]), &sig, DATA, "SHA256SUMS", None)
                .unwrap_err()
                .0
                .contains("another minisign key")
        );
        // Another key behind the same key id: the signature does not match.
        assert!(
            verify_minisign(
                &other_key([1, 2, 3, 4, 5, 6, 7, 8]),
                &sig,
                DATA,
                "SHA256SUMS",
                None
            )
            .unwrap_err()
            .0
            .contains("does not match")
        );
    }

    #[test]
    fn keys_are_checked_when_the_recipe_is_saved() {
        use shelf_core::recipe::Verify;
        let (minisign_key, _) = minisign(false);
        let ok = Verify {
            checksums: None,
            minisign_key: Some(minisign_key.clone()),
            cosign_key: None,
            ..Default::default()
        };
        check_keys(&ok).unwrap();
        let short = Verify {
            minisign_key: Some(STANDARD.encode(b"Ed12345678")),
            ..ok.clone()
        };
        assert!(check_keys(&short).unwrap_err().0.contains("wrong size"));
        // An Ed25519 PEM key is no cosign P-256 key.
        let ed25519_pem = "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAGb9ECWmEzf6FQbrBZ9w7lshQhqowtrbLDFw4rXAxZuE=\n-----END PUBLIC KEY-----";
        let cosign = Verify {
            cosign_key: Some(ed25519_pem.into()),
            ..ok
        };
        assert!(check_keys(&cosign).unwrap_err().0.contains("P-256"));
    }

    #[test]
    fn cosign_signatures_are_checked() {
        use p256::ecdsa::signature::Signer;
        use p256::ecdsa::{DerSignature, SigningKey};
        use p256::pkcs8::{EncodePublicKey, LineEnding};
        let key = SigningKey::from_slice(&[5; 32]).unwrap();
        let pem = key
            .verifying_key()
            .to_public_key_pem(LineEnding::LF)
            .unwrap();
        let sig: DerSignature = key.sign(DATA);
        let sig = STANDARD.encode(sig.as_bytes());
        verify_cosign(&pem, &sig, DATA).unwrap();
        assert!(
            verify_cosign(&pem, &sig, b"other")
                .unwrap_err()
                .0
                .contains("does not match")
        );
        assert!(
            verify_cosign("nope", &sig, DATA)
                .unwrap_err()
                .0
                .contains("PEM")
        );
    }
}
