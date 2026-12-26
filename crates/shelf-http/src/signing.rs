//! The instance signing key: loaded at startup, served to clients.

use chrono::{DateTime, Utc};
use shelf_core::repository::SigningKeyRepository;
use shelf_core::signing::NewSigningKey;
use shelf_signing::Signer;
use shelf_signing::jar::JarSigner;

use crate::config::Config;

/// The key signing the repositories, with what the API shows about it.
pub struct InstanceKey {
    pub signer: Signer,
    pub created_at: DateTime<Utc>,
    /// Signs F-Droid indexes; clients pin its certificate fingerprint.
    pub jar: JarSigner,
    pub jar_created_at: DateTime<Utc>,
    /// Protects the keys stored in the database, shelves' own included.
    pub passphrase: Option<String>,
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
            Some(k) => {
                let unprotected = needs_protection(&k.secret_key, passphrase)?;
                (signer, k.created_at, unprotected)
            }
            None => (signer, Utc::now(), true),
        }
    } else if let Some(k) = stored {
        let signer = Signer::import(&k.secret_key, passphrase)
            .map_err(|e| format!("stored signing key {}: {e}", k.fingerprint))?;
        let unprotected = needs_protection(&k.secret_key, passphrase)?;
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
    let (jar, jar_created_at) = load_jar_key(repo, passphrase).await?;
    Ok(InstanceKey {
        signer,
        created_at,
        jar,
        jar_created_at,
        passphrase: passphrase.map(str::to_owned),
    })
}

/// Whether the stored copy predates the passphrase and must be stored
/// again, protected.
fn needs_protection(stored: &str, passphrase: Option<&str>) -> Result<bool, String> {
    let unprotected =
        passphrase.is_some() && !Signer::is_protected(stored).map_err(|e| e.to_string())?;
    if unprotected {
        log::info!("protecting the stored signing key with the configured passphrase");
    }
    Ok(unprotected)
}

const JAR_COMMON_NAME: &str = "Forgeshelf F-Droid repository";

/// The stored F-Droid signing key, else a new one (stored). Like the
/// OpenPGP key, protected by the passphrase when one is set.
async fn load_jar_key(
    repo: &dyn SigningKeyRepository,
    passphrase: Option<&str>,
) -> Result<(JarSigner, DateTime<Utc>), String> {
    let stored = repo
        .instance_jar_signing_key()
        .await
        .map_err(|e| format!("reading the F-Droid signing key failed: {e}"))?;
    let (jar, created_at, fresh) = match stored {
        Some(k) => {
            let jar = JarSigner::import(&k.secret_key, passphrase)
                .map_err(|e| format!("stored F-Droid signing key {}: {e}", k.fingerprint))?;
            let unprotected =
                passphrase.is_some() && !k.secret_key.contains("ENCRYPTED PRIVATE KEY");
            (jar, k.created_at, unprotected)
        }
        None => {
            let jar = JarSigner::generate(JAR_COMMON_NAME).map_err(|e| e.to_string())?;
            log::info!("generated the F-Droid signing key {}", jar.fingerprint());
            (jar, Utc::now(), true)
        }
    };
    if !fresh {
        return Ok((jar, created_at));
    }
    let saved = repo
        .save_instance_jar_signing_key(NewSigningKey {
            fingerprint: jar.fingerprint(),
            algorithm: jar.algorithm(),
            public_key: jar.certificate_pem(),
            secret_key: jar.export(passphrase).map_err(|e| e.to_string())?,
            created_at: Some(created_at),
        })
        .await
        .map_err(|e| format!("storing the F-Droid signing key failed: {e}"))?;
    Ok((jar, saved.created_at))
}
