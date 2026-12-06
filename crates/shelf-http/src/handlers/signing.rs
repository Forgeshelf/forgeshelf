//! Public signing key: what clients import to verify the repositories.

use actix_web::web;
use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::signing::InstanceKey;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningKeyView {
    fingerprint: String,
    algorithm: String,
    created_at: DateTime<Utc>,
    public_key: String,
    /// The F-Droid repository fingerprint: SHA-256 of the certificate
    /// signing the indexes, as clients pin it.
    fdroid: FdroidKeyView,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FdroidKeyView {
    fingerprint: String,
    algorithm: String,
    created_at: DateTime<Utc>,
    certificate: String,
}

/// `GET /api/v1/signing-key`: public, like the key itself.
pub async fn get(key: web::Data<InstanceKey>) -> web::Json<SigningKeyView> {
    web::Json(SigningKeyView {
        fingerprint: key.signer.fingerprint(),
        algorithm: key.signer.algorithm(),
        created_at: key.created_at,
        public_key: key.signer.public_key_armored(),
        fdroid: FdroidKeyView {
            fingerprint: key.jar.fingerprint(),
            algorithm: key.jar.algorithm(),
            created_at: key.jar_created_at,
            certificate: key.jar.certificate_pem(),
        },
    })
}
