//! JAR signing of F-Droid indexes (`entry.jar`, `index-v1.jar`).
//!
//! F-Droid clients pin a repository by the SHA-256 of its signing
//! certificate. The key is RSA (the scheme every client verifies), the
//! certificate self-signed, and the signature a v1 JAR signature:
//! `META-INF/MANIFEST.MF` lists each file's digest, `FORGESHELF.SF` the
//! manifest's, and `FORGESHELF.RSA` is a PKCS#7 signature of the `.SF`.

use std::io::Write;
use std::str::FromStr;
use std::time::Duration;

use base64::Engine;
use der::{Decode, Encode};
use pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, LineEnding};
use rsa::pkcs1v15::SigningKey;
use rsa::signature::{SignatureEncoding, Signer as _};
use rsa::{PrivateKey as RsaPrivateKey, PublicKey as RsaPublicKey};
use sha2::{Digest, Sha256};
use x509_cert::Certificate;
use x509_cert::builder::{Builder, CertificateBuilder, profile};
use x509_cert::name::Name;
use x509_cert::serial_number::SerialNumber;
use x509_cert::spki::SubjectPublicKeyInfoOwned;
use x509_cert::time::Validity;

use crate::SigningError;

const KEY_BITS: usize = 3072;
/// Certificates outlive any repository: clients pin them.
const VALIDITY: Duration = Duration::from_secs(100 * 365 * 24 * 3600);
const SIGNER_NAME: &str = "FORGESHELF";

/// The instance key signing F-Droid indexes.
#[derive(Clone)]
pub struct JarSigner {
    key: RsaPrivateKey,
    certificate: Vec<u8>,
}

impl std::fmt::Debug for JarSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JarSigner")
            .field("fingerprint", &self.fingerprint())
            .finish_non_exhaustive()
    }
}

fn err(e: impl std::fmt::Display) -> SigningError {
    SigningError::JarKey(e.to_string())
}

impl JarSigner {
    /// A new RSA key with a self-signed certificate for `common_name`.
    pub fn generate(common_name: &str) -> Result<Self, SigningError> {
        let mut rng = rand10::rng();
        let key = RsaPrivateKey::new(&mut rng, KEY_BITS).map_err(err)?;
        let public = RsaPublicKey::from(&key);
        let spki = SubjectPublicKeyInfoOwned::from_key(&public).map_err(err)?;
        // The CA/Browser profile wants a country: XX is a user-assigned code.
        let subject =
            Name::from_str(&format!("CN={common_name},O=Forgeshelf,C=XX")).map_err(err)?;
        let serial = SerialNumber::generate(&mut rng);
        let builder = CertificateBuilder::new(
            // `true` adds digitalSignature to the key usage: JAR verifiers
            // refuse keys restricted to signing certificates.
            profile::cabf::Root::new(true, subject).map_err(err)?,
            serial,
            Validity::from_now(VALIDITY).map_err(err)?,
            spki,
        )
        .map_err(err)?;
        let signer = SigningKey::<Sha256>::new(key.clone());
        let certificate = builder
            .build::<_, rsa::pkcs1v15::Signature>(&signer)
            .map_err(err)?;
        Ok(Self {
            key,
            certificate: certificate.to_der().map_err(err)?,
        })
    }

    /// From `export`'s PEM: the private key (encrypted with `passphrase`
    /// when given) followed by the certificate.
    pub fn import(pem: &str, passphrase: Option<&str>) -> Result<Self, SigningError> {
        let key = if pem.contains("ENCRYPTED PRIVATE KEY") {
            let passphrase = passphrase.ok_or(SigningError::Passphrase)?;
            RsaPrivateKey::from_pkcs8_encrypted_pem(
                key_block(pem, "ENCRYPTED PRIVATE KEY")?,
                passphrase,
            )
            .map_err(|_| SigningError::Passphrase)?
        } else {
            RsaPrivateKey::from_pkcs8_pem(key_block(pem, "PRIVATE KEY")?).map_err(err)?
        };
        let certificate = pem_block(pem, "CERTIFICATE")?;
        let parsed = Certificate::from_der(&certificate).map_err(err)?;
        let spki = parsed
            .tbs_certificate()
            .subject_public_key_info()
            .to_der()
            .map_err(err)?;
        let cert_key = RsaPublicKey::from_public_key_der(&spki).map_err(err)?;
        if cert_key != RsaPublicKey::from(&key) {
            return Err(SigningError::JarKey(
                "the certificate is not the key's".into(),
            ));
        }
        Ok(Self { key, certificate })
    }

    /// The private key as PKCS#8 PEM (encrypted with `passphrase` when
    /// given), then the certificate.
    pub fn export(&self, passphrase: Option<&str>) -> Result<String, SigningError> {
        let key = match passphrase {
            Some(p) => self
                .key
                .to_pkcs8_encrypted_pem(p, LineEnding::LF)
                .map_err(err)?,
            None => self.key.to_pkcs8_pem(LineEnding::LF).map_err(err)?,
        };
        Ok(format!("{}{}", key.as_str(), self.certificate_pem()))
    }

    /// An RSA PKCS#1 v1.5 signature with SHA-256 of `data` (Alpine's
    /// `.SIGN.RSA256.` signatures use the same key).
    pub fn sign_sha256(&self, data: &[u8]) -> Vec<u8> {
        SigningKey::<Sha256>::new(self.key.clone())
            .sign(data)
            .to_vec()
    }

    /// The public key, PEM-encoded (SubjectPublicKeyInfo), as Alpine's
    /// `/etc/apk/keys/*.rsa.pub` files hold it.
    pub fn public_key_pem(&self) -> String {
        use pkcs8::EncodePublicKey;
        RsaPublicKey::from(&self.key)
            .to_public_key_pem(LineEnding::LF)
            .expect("an RSA public key encodes")
    }

    pub fn certificate_pem(&self) -> String {
        let b64 = base64::engine::general_purpose::STANDARD.encode(&self.certificate);
        let lines: Vec<&str> = b64
            .as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).expect("base64 is ASCII"))
            .collect();
        format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            lines.join("\n")
        )
    }

    pub fn certificate_der(&self) -> &[u8] {
        &self.certificate
    }

    /// SHA-256 of the certificate, lowercase hex: what F-Droid clients pin.
    pub fn fingerprint(&self) -> String {
        Sha256::digest(&self.certificate)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    pub fn algorithm(&self) -> String {
        format!("rsa{KEY_BITS}")
    }

    /// A signed JAR holding `files` (name, content).
    pub fn sign_jar(&self, files: &[(&str, &[u8])]) -> Result<Vec<u8>, SigningError> {
        let b64 = |d: &[u8]| base64::engine::general_purpose::STANDARD.encode(Sha256::digest(d));
        let mut manifest = String::from("Manifest-Version: 1.0\r\nCreated-By: Forgeshelf\r\n\r\n");
        let mut sections = Vec::new();
        for (name, content) in files {
            let section = format!("Name: {name}\r\nSHA-256-Digest: {}\r\n\r\n", b64(content));
            manifest.push_str(&section);
            sections.push((*name, section));
        }
        let mut sf = format!(
            "Signature-Version: 1.0\r\nCreated-By: Forgeshelf\r\nSHA-256-Digest-Manifest: {}\r\n\r\n",
            b64(manifest.as_bytes())
        );
        for (name, section) in &sections {
            sf.push_str(&format!(
                "Name: {name}\r\nSHA-256-Digest: {}\r\n\r\n",
                b64(section.as_bytes())
            ));
        }
        let signature = SigningKey::<Sha256>::new(self.key.clone())
            .try_sign(sf.as_bytes())
            .map_err(err)?
            .to_vec();
        let pkcs7 = pkcs7_signed_data(&self.certificate, &signature)?;

        let sf_name = format!("META-INF/{SIGNER_NAME}.SF");
        let rsa_name = format!("META-INF/{SIGNER_NAME}.RSA");
        let mut entries: Vec<(&str, &[u8])> = vec![
            ("META-INF/MANIFEST.MF", manifest.as_bytes()),
            (&sf_name, sf.as_bytes()),
            (&rsa_name, &pkcs7),
        ];
        entries.extend(files.iter().copied());
        Ok(zip(&entries))
    }
}

fn pem_block(pem: &str, label: &str) -> Result<Vec<u8>, SigningError> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let start = pem
        .find(&begin)
        .ok_or_else(|| SigningError::JarKey(format!("no {label} in the key file")))?
        + begin.len();
    let stop = pem[start..]
        .find(&end)
        .ok_or_else(|| SigningError::JarKey(format!("unterminated {label}")))?;
    let body: String = pem[start..start + stop].split_whitespace().collect();
    base64::engine::general_purpose::STANDARD
        .decode(body)
        .map_err(err)
}

/// The PEM text of one block, for the PKCS#8 decoders.
fn key_block<'a>(pem: &'a str, label: &str) -> Result<&'a str, SigningError> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let start = pem
        .find(&begin)
        .ok_or_else(|| SigningError::JarKey(format!("no {label} in the key file")))?;
    let stop = pem[start..]
        .find(&end)
        .ok_or_else(|| SigningError::JarKey(format!("unterminated {label}")))?;
    Ok(&pem[start..start + stop + end.len()])
}

// --- DER, just what a PKCS#7 SignedData needs ------------------------

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes: Vec<u8> = len
            .to_be_bytes()
            .into_iter()
            .skip_while(|b| *b == 0)
            .collect();
        out.push(0x80 | bytes.len() as u8);
        out.extend(bytes);
    }
    out.extend(content);
    out
}

fn seq(parts: &[&[u8]]) -> Vec<u8> {
    tlv(0x30, &parts.concat())
}

fn set(parts: &[&[u8]]) -> Vec<u8> {
    tlv(0x31, &parts.concat())
}

/// DER of an OID given as its encoded body bytes.
fn oid(body: &[u8]) -> Vec<u8> {
    tlv(0x06, body)
}

const OID_SIGNED_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02];
const OID_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01];
const OID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];
const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const NULL: &[u8] = &[0x05, 0x00];

/// A detached PKCS#7 SignedData: one signer, no signed attributes (the
/// signature covers the `.SF` file itself, as jarsigner does).
fn pkcs7_signed_data(certificate: &[u8], signature: &[u8]) -> Result<Vec<u8>, SigningError> {
    let cert = Certificate::from_der(certificate).map_err(err)?;
    let issuer = cert.tbs_certificate().issuer().to_der().map_err(err)?;
    let serial = cert
        .tbs_certificate()
        .serial_number()
        .to_der()
        .map_err(err)?;
    let version = tlv(0x02, &[1]);
    let sha256 = seq(&[&oid(OID_SHA256), NULL]);
    let signer_info = seq(&[
        &version,
        &seq(&[&issuer, &serial]),
        &sha256,
        &seq(&[&oid(OID_RSA), NULL]),
        &tlv(0x04, signature),
    ]);
    let signed_data = seq(&[
        &version,
        &set(&[&sha256]),
        &seq(&[&oid(OID_DATA)]),
        &tlv(0xa0, certificate), // [0] IMPLICIT SET OF Certificate
        &set(&[&signer_info]),
    ]);
    Ok(seq(&[&oid(OID_SIGNED_DATA), &tlv(0xa0, &signed_data)]))
}

// --- reproducible ZIP --------------------------------------------------

/// A ZIP of deflated entries, with a fixed date: the same files always
/// give the same bytes.
fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    const DOS_TIME: u16 = 0;
    const DOS_DATE: u16 = (1 << 5) | 1; // 1980-01-01
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        enc.write_all(data).expect("writing to memory");
        let compressed = enc.finish().expect("writing to memory");
        let offset = out.len() as u32;
        let common = |h: &mut Vec<u8>| {
            h.extend(20u16.to_le_bytes()); // version needed
            h.extend(0x0800u16.to_le_bytes()); // UTF-8 names
            h.extend(8u16.to_le_bytes()); // deflate
            h.extend(DOS_TIME.to_le_bytes());
            h.extend(DOS_DATE.to_le_bytes());
            h.extend(crc.sum().to_le_bytes());
            h.extend((compressed.len() as u32).to_le_bytes());
            h.extend((data.len() as u32).to_le_bytes());
            h.extend((name.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes()); // extra
        };
        out.extend(0x0403_4b50u32.to_le_bytes());
        common(&mut out);
        out.extend(name.as_bytes());
        out.extend(&compressed);

        central.extend(0x0201_4b50u32.to_le_bytes());
        central.extend(20u16.to_le_bytes()); // version made by
        common(&mut central);
        central.extend(0u16.to_le_bytes()); // comment
        central.extend(0u16.to_le_bytes()); // disk
        central.extend(0u16.to_le_bytes()); // internal attributes
        central.extend(0u32.to_le_bytes()); // external attributes
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    out.extend(&central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend(0u32.to_le_bytes()); // disks
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(cd_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}
