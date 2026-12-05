//! Public signing key: what clients import to verify the repositories.

use actix_web::{HttpResponse, web};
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
}

/// `GET /api/v1/signing-key`: public, like the key itself.
pub async fn get(key: web::Data<InstanceKey>) -> web::Json<SigningKeyView> {
    web::Json(SigningKeyView {
        fingerprint: key.signer.fingerprint(),
        algorithm: key.signer.algorithm(),
        created_at: key.created_at,
        public_key: key.signer.public_key_armored(),
    })
}

/// `GET /apt/public.key`, `GET /rpm/public.key`: the armored public key.
pub async fn public_key(key: web::Data<InstanceKey>) -> HttpResponse {
    HttpResponse::Ok()
        .content_type("application/pgp-keys")
        .body(key.signer.public_key_armored())
}
