//! Repository signing: OpenPGP (InRelease, Release.gpg, repomd.xml.asc)
//! and, later, JAR signing for the F-Droid index.
//!
//! Signatures are made in Rust (rPGP): no `gpg` binary, no keyring on disk.
//! Packages are never re-signed; only the repository metadata is.

pub mod jar;
pub mod sigstore;
pub mod upstream;

use pgp::composed::{
    ArmorOptions, CleartextSignedMessage, Deserializable, DetachedSignature, EncryptionCaps,
    KeyType, SecretKeyParamsBuilder, SignedPublicKey, SignedSecretKey,
};
use pgp::crypto::hash::HashAlgorithm;
use pgp::types::{KeyDetails, Password};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SigningError {
    #[error("invalid OpenPGP key: {0}")]
    InvalidKey(String),
    /// The secret key is protected and the passphrase is missing or wrong.
    #[error("wrong or missing passphrase for the signing key")]
    Passphrase,
    #[error("signing failed: {0}")]
    Sign(String),
    #[error("invalid F-Droid signing key: {0}")]
    JarKey(String),
}

/// An OpenPGP key that signs repository metadata.
///
/// The secret key is kept unlocked in memory; [`Signer::export_secret`]
/// protects it with a passphrase for storage.
#[derive(Debug, Clone)]
pub struct Signer {
    secret: SignedSecretKey,
    public: SignedPublicKey,
}

impl Signer {
    /// A new Ed25519 key (v4, the format `gpgv` and `dnf` verify) that
    /// certifies and signs with its primary key.
    pub fn generate(user_id: &str) -> Result<Self, SigningError> {
        let params = SecretKeyParamsBuilder::default()
            .key_type(KeyType::Ed25519Legacy)
            .can_certify(true)
            .can_sign(true)
            .can_encrypt(EncryptionCaps::None)
            .primary_user_id(user_id.into())
            .build()
            .map_err(|e| SigningError::InvalidKey(e.to_string()))?;
        let secret = params
            .generate(rand::thread_rng())
            .map_err(|e| SigningError::InvalidKey(e.to_string()))?;
        Ok(Self::from_secret(secret))
    }

    /// An ASCII-armored secret key, unlocked with `passphrase` when it is
    /// protected. Its primary key must be able to sign.
    pub fn import(armored: &str, passphrase: Option<&str>) -> Result<Self, SigningError> {
        let (mut secret, _) = SignedSecretKey::from_string(armored)
            .map_err(|e| SigningError::InvalidKey(e.to_string()))?;
        secret
            .verify_bindings()
            .map_err(|e| SigningError::InvalidKey(e.to_string()))?;
        if secret.primary_key.secret_params().is_encrypted() {
            let pw = Password::from(passphrase.ok_or(SigningError::Passphrase)?);
            secret
                .primary_key
                .remove_password(&pw)
                .map_err(|_| SigningError::Passphrase)?;
        }
        Ok(Self::from_secret(secret))
    }

    /// Whether an ASCII-armored secret key is protected by a passphrase.
    pub fn is_protected(armored: &str) -> Result<bool, SigningError> {
        let (secret, _) = SignedSecretKey::from_string(armored)
            .map_err(|e| SigningError::InvalidKey(e.to_string()))?;
        Ok(secret.primary_key.secret_params().is_encrypted())
    }

    fn from_secret(secret: SignedSecretKey) -> Self {
        let public = secret.to_public_key();
        Self { secret, public }
    }

    /// Upper-case hex fingerprint, as `gpg --fingerprint` shows it without
    /// spaces.
    pub fn fingerprint(&self) -> String {
        hex_upper(self.public.fingerprint().as_bytes())
    }

    /// `ed25519`, `rsa`…
    pub fn algorithm(&self) -> String {
        use pgp::crypto::public_key::PublicKeyAlgorithm as A;
        match self.public.algorithm() {
            A::EdDSALegacy | A::Ed25519 => "ed25519".to_owned(),
            A::RSA | A::RSASign => "rsa".to_owned(),
            other => format!("{other:?}").to_lowercase(),
        }
    }

    /// The public key, ASCII-armored: what clients import.
    pub fn public_key_armored(&self) -> String {
        self.public
            .to_armored_string(ArmorOptions::default())
            .expect("a parsed key serializes")
    }

    /// The secret key, ASCII-armored, protected with `passphrase` if given.
    pub fn export_secret(&self, passphrase: Option<&str>) -> Result<String, SigningError> {
        let mut secret = self.secret.clone();
        if let Some(pw) = passphrase.filter(|p| !p.is_empty()) {
            secret
                .primary_key
                .set_password(rand::thread_rng(), &Password::from(pw))
                .map_err(|e| SigningError::Sign(e.to_string()))?;
        }
        secret
            .to_armored_string(ArmorOptions::default())
            .map_err(|e| SigningError::Sign(e.to_string()))
    }

    /// A cleartext-signed copy of `text`: apt's `InRelease`.
    pub fn clearsign(&self, text: &str) -> Result<String, SigningError> {
        CleartextSignedMessage::sign(
            rand::thread_rng(),
            text,
            &self.secret.primary_key,
            &Password::empty(),
        )
        .and_then(|msg| msg.to_armored_string(ArmorOptions::default()))
        .map_err(|e| SigningError::Sign(e.to_string()))
    }

    /// An ASCII-armored detached signature of `data`: apt's `Release.gpg`,
    /// rpm's `repomd.xml.asc`.
    pub fn sign_detached(&self, data: &[u8]) -> Result<String, SigningError> {
        DetachedSignature::sign_binary_data(
            rand::thread_rng(),
            &self.secret.primary_key,
            &Password::empty(),
            HashAlgorithm::Sha512,
            data,
        )
        .and_then(|sig| sig.to_armored_string(ArmorOptions::default()))
        .map_err(|e| SigningError::Sign(e.to_string()))
    }

    /// A binary detached signature of `data`: pacman's `<repo>.db.sig`.
    pub fn sign_detached_binary(&self, data: &[u8]) -> Result<Vec<u8>, SigningError> {
        use pgp::ser::Serialize;
        DetachedSignature::sign_binary_data(
            rand::thread_rng(),
            &self.secret.primary_key,
            &Password::empty(),
            HashAlgorithm::Sha512,
            data,
        )
        .map_err(|e| SigningError::Sign(e.to_string()))?
        .to_bytes()
        .map_err(|e| SigningError::Sign(e.to_string()))
    }
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signer() -> Signer {
        Signer::generate("Forgeshelf test <forgeshelf@example.test>").unwrap()
    }

    fn public(signer: &Signer) -> SignedPublicKey {
        SignedPublicKey::from_string(&signer.public_key_armored())
            .unwrap()
            .0
    }

    #[test]
    fn generated_keys_are_ed25519_with_a_v4_fingerprint() {
        let s = signer();
        assert_eq!(s.algorithm(), "ed25519");
        assert_eq!(s.fingerprint().len(), 40);
        assert!(
            s.public_key_armored()
                .starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----")
        );
    }

    #[test]
    fn clearsigned_text_verifies_with_the_public_key() {
        let s = signer();
        let release = "Origin: Forgeshelf\nSuite: stable\n- dash line\n";
        let signed = s.clearsign(release).unwrap();
        assert!(signed.starts_with("-----BEGIN PGP SIGNED MESSAGE-----"));
        let (msg, _) = CleartextSignedMessage::from_string(&signed).unwrap();
        msg.verify(&public(&s)).unwrap();
        assert_eq!(msg.signed_text().replace("\r\n", "\n"), release);
        // Another key does not verify it.
        assert!(msg.verify(&public(&signer())).is_err());
    }

    #[test]
    fn detached_signatures_verify_and_detect_tampering() {
        let s = signer();
        let repomd = b"<repomd>...</repomd>\n";
        let armored = s.sign_detached(repomd).unwrap();
        assert!(armored.starts_with("-----BEGIN PGP SIGNATURE-----"));
        let (sig, _) = DetachedSignature::from_string(&armored).unwrap();
        sig.verify(&public(&s), repomd).unwrap();
        assert!(
            sig.verify(&public(&s), b"<repomd>changed</repomd>\n")
                .is_err()
        );
    }

    #[test]
    fn exported_keys_import_with_their_passphrase() {
        let s = signer();
        let protected = s.export_secret(Some("hunter2")).unwrap();
        assert!(Signer::is_protected(&protected).unwrap());
        assert!(!Signer::is_protected(&s.export_secret(None).unwrap()).unwrap());
        assert_eq!(
            Signer::import(&protected, None).unwrap_err(),
            SigningError::Passphrase
        );
        assert_eq!(
            Signer::import(&protected, Some("wrong")).unwrap_err(),
            SigningError::Passphrase
        );
        let back = Signer::import(&protected, Some("hunter2")).unwrap();
        assert_eq!(back.fingerprint(), s.fingerprint());
        // The unlocked copy signs.
        let (sig, _) = DetachedSignature::from_string(&back.sign_detached(b"x").unwrap()).unwrap();
        sig.verify(&public(&s), b"x").unwrap();

        let plain = s.export_secret(None).unwrap();
        assert_eq!(
            Signer::import(&plain, None).unwrap().fingerprint(),
            s.fingerprint()
        );
        assert!(matches!(
            Signer::import("not a key", None),
            Err(SigningError::InvalidKey(_))
        ));
    }
}
