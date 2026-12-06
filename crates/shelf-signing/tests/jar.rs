//! JAR signing of F-Droid indexes.

use std::io::Read;
use std::sync::OnceLock;

use base64::Engine;
use sha2::{Digest, Sha256};
use shelf_signing::jar::JarSigner;

/// One key per test binary: RSA generation takes a moment.
fn signer() -> &'static JarSigner {
    static SIGNER: OnceLock<JarSigner> = OnceLock::new();
    SIGNER.get_or_init(|| JarSigner::generate("Forgeshelf test").unwrap())
}

/// Entries of a ZIP, by name (deflated or stored).
fn unzip(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut at = 0;
    while bytes[at..at + 4] == [0x50, 0x4b, 0x03, 0x04] {
        let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]) as usize;
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        let method = u16_at(at + 8);
        let compressed = u32_at(at + 18);
        let name_len = u16_at(at + 26);
        let extra = u16_at(at + 28);
        let name = String::from_utf8(bytes[at + 30..at + 30 + name_len].to_vec()).unwrap();
        let data = &bytes[at + 30 + name_len + extra..at + 30 + name_len + extra + compressed];
        let content = if method == 8 {
            let mut v = Vec::new();
            flate2::read::DeflateDecoder::new(data)
                .read_to_end(&mut v)
                .unwrap();
            v
        } else {
            data.to_vec()
        };
        out.push((name, content));
        at += 30 + name_len + extra + compressed;
    }
    out
}

fn b64_sha256(d: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(Sha256::digest(d))
}

#[test]
fn jars_carry_a_manifest_a_signature_file_and_a_pkcs7_block() {
    let entry = br#"{"timestamp":1}"#;
    let jar = signer().sign_jar(&[("entry.json", entry)]).unwrap();
    let files = unzip(&jar);
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "META-INF/MANIFEST.MF",
            "META-INF/FORGESHELF.SF",
            "META-INF/FORGESHELF.RSA",
            "entry.json"
        ],
        "the manifest first, as JarInputStream expects"
    );
    let get = |n: &str| &files.iter().find(|(name, _)| name == n).unwrap().1;
    assert_eq!(get("entry.json"), entry);

    let manifest = String::from_utf8(get("META-INF/MANIFEST.MF").clone()).unwrap();
    assert!(manifest.contains(&format!(
        "Name: entry.json\r\nSHA-256-Digest: {}\r\n",
        b64_sha256(entry)
    )));
    let sf = String::from_utf8(get("META-INF/FORGESHELF.SF").clone()).unwrap();
    assert!(sf.contains(&format!(
        "SHA-256-Digest-Manifest: {}\r\n",
        b64_sha256(manifest.as_bytes())
    )));
    let section = manifest.split("\r\n\r\n").nth(1).unwrap().to_owned() + "\r\n\r\n";
    assert!(sf.contains(&format!(
        "SHA-256-Digest: {}",
        b64_sha256(section.as_bytes())
    )));

    // The PKCS#7 block holds the certificate and ends with the RSA
    // signature of the .SF file: verify it with the certificate's key.
    let pkcs7 = get("META-INF/FORGESHELF.RSA");
    let cert = signer().certificate_der();
    assert!(
        pkcs7.windows(cert.len()).any(|w| w == cert),
        "certificate embedded"
    );
    let signature = &pkcs7[pkcs7.len() - 384..]; // RSA 3072
    use rsa::pkcs1v15::{Signature, VerifyingKey};
    use rsa::signature::Verifier;
    use x509_cert::der::{Decode, Encode};
    let parsed = x509_cert::Certificate::from_der(cert).unwrap();
    let spki = parsed
        .tbs_certificate()
        .subject_public_key_info()
        .to_der()
        .unwrap();
    use rsa::pkcs8::DecodePublicKey;
    let key = VerifyingKey::<Sha256>::from_public_key_der(&spki).unwrap();
    key.verify(sf.as_bytes(), &Signature::try_from(signature).unwrap())
        .unwrap();
}

#[test]
fn the_same_files_give_the_same_jar() {
    let a = signer().sign_jar(&[("index-v1.json", b"{}")]).unwrap();
    let b = signer().sign_jar(&[("index-v1.json", b"{}")]).unwrap();
    assert_eq!(
        a, b,
        "PKCS#1 v1.5 signatures and fixed ZIP dates are deterministic"
    );
}

#[test]
fn keys_survive_export_and_import_with_or_without_passphrase() {
    let fingerprint = signer().fingerprint();
    assert_eq!(fingerprint.len(), 64);
    assert_eq!(
        fingerprint,
        Sha256::digest(signer().certificate_der())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );

    let plain = signer().export(None).unwrap();
    assert!(plain.contains("BEGIN PRIVATE KEY") && plain.contains("BEGIN CERTIFICATE"));
    assert_eq!(
        JarSigner::import(&plain, None).unwrap().fingerprint(),
        fingerprint
    );

    let protected = signer().export(Some("s3cret")).unwrap();
    assert!(protected.contains("BEGIN ENCRYPTED PRIVATE KEY"));
    assert!(!protected.contains("BEGIN PRIVATE KEY"));
    assert_eq!(
        JarSigner::import(&protected, Some("s3cret"))
            .unwrap()
            .fingerprint(),
        fingerprint
    );
    assert!(JarSigner::import(&protected, Some("wrong")).is_err());
    assert!(JarSigner::import(&protected, None).is_err());
    // Never the key in debug output.
    assert!(!format!("{:?}", signer()).contains("PRIVATE"));
}

/// Writes a signed JAR to `$FORGESHELF_JAR_OUT`, for a JVM to verify.
#[test]
#[ignore = "writes a file for an external check"]
fn write_a_jar_for_an_external_verifier() {
    let path = std::env::var("FORGESHELF_JAR_OUT").expect("FORGESHELF_JAR_OUT");
    let jar = signer()
        .sign_jar(&[("entry.json", br#"{"timestamp":1}"#)])
        .unwrap();
    std::fs::write(&path, jar).unwrap();
    println!("fingerprint {}", signer().fingerprint());
}
