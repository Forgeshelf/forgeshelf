//! The instance signing key: loaded at startup, served to clients.

use chrono::{DateTime, Utc};
use shelf_core::repository::SigningKeyRepository;
use shelf_core::signing::NewSigningKey;
use shelf_signing::Signer;

use crate::config::Config;

/// The key signing the repositories, with what the API shows about it.
pub struct InstanceKey {
    pub signer: Signer,
    pub created_at: DateTime<Utc>,
}

const USER_ID: &str = "Forgeshelf repository signing key";

/// The configured key file if any, else the stored key, else a new key
/// (stored for the next start). The stored copy always matches the key in
/// use, protected by the passphrase when one is set.
pub async fn load_instance_key(
    repo: &dyn SigningKeyRepository,
    config: &Config,
) -> Result<InstanceKey, String> {
    let passphrase = config.signing_key_passphrase.as_ref().map(|p| p.0.as_str());
    let stored = repo
        .instance_signing_key()
        .await
        .map_err(|e| format!("reading the signing key failed: {e}"))?;

    let (signer, created_at, fresh) = if let Some(path) = &config.signing_key_file {
        let armored = std::fs::read_to_string(path)
            .map_err(|e| format!("FORGESHELF_SIGNING_KEY_FILE {path:?}: {e}"))?;
        let signer = Signer::import(&armored, passphrase)
            .map_err(|e| format!("FORGESHELF_SIGNING_KEY_FILE {path:?}: {e}"))?;
        match stored.filter(|k| k.fingerprint == signer.fingerprint()) {
            Some(k) => (signer, k.created_at, false),
            None => (signer, Utc::now(), true),
        }
    } else if let Some(k) = stored {
        let signer = Signer::import(&k.secret_key, passphrase)
            .map_err(|e| format!("stored signing key {}: {e}", k.fingerprint))?;
        // A passphrase set after the key was stored: protect the stored copy.
        let unprotected = passphrase.is_some()
            && !Signer::is_protected(&k.secret_key).map_err(|e| e.to_string())?;
        if unprotected {
            log::info!("protecting the stored signing key with the configured passphrase");
        }
        (signer, k.created_at, unprotected)
    } else {
        let signer = Signer::generate(USER_ID).map_err(|e| e.to_string())?;
        log::info!("generated the signing key {}", signer.fingerprint());
        (signer, Utc::now(), true)
    };

    let created_at = if fresh {
        let saved = repo
            .save_instance_signing_key(NewSigningKey {
                fingerprint: signer.fingerprint(),
                algorithm: signer.algorithm(),
                public_key: signer.public_key_armored(),
                secret_key: signer
                    .export_secret(passphrase)
                    .map_err(|e| e.to_string())?,
                created_at: Some(created_at),
            })
            .await
            .map_err(|e| format!("storing the signing key failed: {e}"))?;
        saved.created_at
    } else {
        created_at
    };
    if passphrase.is_none() {
        log::warn!(
            "FORGESHELF_SIGNING_KEY_PASSPHRASE not set: the signing key is stored unprotected"
        );
    }
    Ok(InstanceKey { signer, created_at })
}
