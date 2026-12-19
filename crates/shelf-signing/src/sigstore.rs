//! Keyless upstream checks (Sigstore): GitHub artifact attestations and
//! keyless cosign bundles, verified against Sigstore's public-good trust
//! root (Fulcio certificate chain, certificate transparency, Rekor
//! inclusion), then against the identity the recipe expects.
//!
//! The trust root is the one embedded in `sigstore-trust-root`, refreshed
//! with TUF from Sigstore's repository: [`TrustRoot`]. Bundles signed by
//! another Sigstore instance (GitHub's own, for its immutable-release
//! attestations) do not chain to it and are refused.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use serde_json::Value;
use sigstore_trust_root::{SigstoreInstance, TrustedRoot, TufBootstrap, TufConfig};
use sigstore_verify::types::{Bundle, Sha256Hash, SignatureContent};
use sigstore_verify::{IdentityMatcher, VerificationPolicy, VerificationResult, Verifier};

use crate::upstream::BadSignature;
pub use shelf_core::recipe::GITHUB_ACTIONS_ISSUER;

/// The predicate type of a GitHub build provenance attestation.
pub const SLSA_PROVENANCE_V1: &str = "https://slsa.dev/provenance/v1";

const IN_TOTO_PAYLOAD: &str = "application/vnd.in-toto+json";

fn bad(message: impl Into<String>) -> BadSignature {
    BadSignature(message.into())
}

/// What an attestation must say about who built the file.
#[derive(Debug, Clone, Copy)]
pub struct AttestationPolicy<'a> {
    /// `owner/repo`: the repository whose workflow signed (case ignored,
    /// as GitHub does).
    pub repository: &'a str,
    /// `.github/workflows/release.yml`: the workflow that must have signed.
    pub workflow: &'a str,
    /// The exact ref the workflow ran on, or any.
    pub git_ref: Option<&'a str>,
}

/// A parsed bundle. Its kind (message signature or DSSE envelope) is the
/// one the library parsed and verifies, never guessed from the JSON keys:
/// a bundle carrying both is what the library makes of it.
fn parse(bundle_json: &[u8]) -> Result<Bundle, BadSignature> {
    serde_json::from_slice(bundle_json).map_err(|e| bad(format!("not a Sigstore bundle: {e}")))
}

fn digest(sha256: &str) -> Result<Sha256Hash, BadSignature> {
    Sha256Hash::from_hex(sha256).map_err(|_| bad("not a SHA-256"))
}

/// The library's verdict: the whole chain was checked.
fn complete(result: &VerificationResult) -> Result<(), BadSignature> {
    if result.certificate_verified() && result.sct_verified() && result.tlog_verified() {
        Ok(())
    } else {
        Err(bad(
            "incomplete verification (certificate, timestamp or transparency log)",
        ))
    }
}

/// Check a keyless cosign bundle (`cosign sign-blob --bundle`) of the file
/// whose SHA-256 is `sha256`: a message signature by a Fulcio certificate
/// for exactly `identity` (a URI or an email address) from `issuer`,
/// logged in Rekor.
pub fn verify_bundle(
    verifier: &Verifier,
    bundle_json: &[u8],
    sha256: &str,
    identity: &str,
    issuer: &str,
) -> Result<(), BadSignature> {
    let bundle = parse(bundle_json)?;
    if !matches!(bundle.content, SignatureContent::MessageSignature(_)) {
        return Err(bad(
            "the bundle holds an attestation, not a signature of the file (cosign sign-blob --bundle)",
        ));
    }
    let matcher = if identity.contains("://") {
        IdentityMatcher::Uri(identity.to_owned())
    } else {
        IdentityMatcher::Email(identity.to_owned())
    };
    let policy = VerificationPolicy::new(matcher, issuer);
    let result = verifier
        .verify(digest(sha256)?, &bundle, &policy)
        .map_err(|e| bad(format!("the Sigstore bundle does not verify: {e}")))?;
    complete(&result)
}

/// Check a GitHub artifact attestation of the file whose SHA-256 is
/// `sha256`: a DSSE in-toto statement with SLSA v1 provenance, naming the
/// file among its subjects, signed by a Fulcio certificate issued to a
/// GitHub Actions workflow of `want.repository` (and of its workflow and
/// ref, when set), logged in Rekor. Returns the signer, for the log.
pub fn verify_attestation(
    verifier: &Verifier,
    bundle_json: &[u8],
    sha256: &str,
    want: &AttestationPolicy<'_>,
) -> Result<String, BadSignature> {
    let bundle = parse(bundle_json)?;
    let SignatureContent::DsseEnvelope(envelope) = &bundle.content else {
        return Err(bad("the bundle holds no attestation (DSSE envelope)"));
    };
    if envelope.payload_type != IN_TOTO_PAYLOAD {
        return Err(bad("the attestation is not an in-toto statement"));
    }
    let result = verify_signed_attestation(verifier, &bundle, sha256)?;

    // The certificate's subject: https://github.com/{repo}/{workflow}@{ref}.
    let san = result
        .identity()
        .ok_or_else(|| bad("the certificate names no signer"))?
        .as_str()
        .to_owned();
    let unexpected = |what: String| bad(format!("signed by {san}: {what}"));
    let (repository, workflow, git_ref) = workflow_identity(&san)
        .ok_or_else(|| unexpected("not a GitHub Actions workflow".into()))?;
    if !repository.eq_ignore_ascii_case(want.repository) {
        return Err(unexpected(format!("not a workflow of {}", want.repository)));
    }
    if workflow != want.workflow {
        return Err(unexpected(format!("not workflow {}", want.workflow)));
    }
    if let Some(expected) = want.git_ref
        && git_ref != expected
    {
        return Err(unexpected(format!("not on {expected}")));
    }
    // The Fulcio claim of the repository the workflow ran for agrees.
    let repository_url = format!("https://github.com/{}", want.repository);
    let claimed = result
        .certificate()
        .and_then(|c| c.ci_claims.source_repository_uri.as_deref());
    if !claimed.is_some_and(|c| c.eq_ignore_ascii_case(&repository_url)) {
        return Err(unexpected(format!(
            "the certificate claims source repository {}",
            claimed.unwrap_or("none")
        )));
    }

    // The statement the library checked the signature of: build
    // provenance of this file, by this repository.
    let statement: Value = serde_json::from_slice(envelope.payload.as_bytes())
        .map_err(|_| bad("the attestation's statement is not JSON"))?;
    if statement["predicateType"] != SLSA_PROVENANCE_V1 {
        return Err(bad(format!(
            "the attestation is not SLSA build provenance ({})",
            statement["predicateType"]
        )));
    }
    let names_file = statement["subject"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["digest"]["sha256"].as_str())
        .any(|d| d.eq_ignore_ascii_case(sha256));
    if !names_file {
        return Err(bad("the attestation is about other files"));
    }
    let built_from =
        statement["predicate"]["buildDefinition"]["externalParameters"]["workflow"]["repository"]
            .as_str();
    if !built_from.is_some_and(|r| r.eq_ignore_ascii_case(&repository_url)) {
        return Err(bad(format!(
            "the provenance names repository {}",
            built_from.unwrap_or("none")
        )));
    }
    Ok(san)
}

/// The library's checks of an attestation's bundle: certificate chain,
/// transparency log, signature of the file, and an identity issued by
/// GitHub Actions. The identity itself is matched by the caller: its ref
/// is optional, which an exact match cannot say.
fn verify_signed_attestation(
    verifier: &Verifier,
    bundle: &Bundle,
    sha256: &str,
) -> Result<VerificationResult, BadSignature> {
    let policy = VerificationPolicy::any_identity().require_issuer(GITHUB_ACTIONS_ISSUER);
    let result = verifier
        .verify(digest(sha256)?, bundle, &policy)
        .map_err(|e| bad(format!("the attestation does not verify: {e}")))?;
    complete(&result)?;
    Ok(result)
}

/// `(owner/repo, .github/workflows/file.yml, ref)` of a GitHub Actions
/// certificate subject. The repository ends where `/.github/workflows/`
/// starts: `cli/c` is no prefix of `cli/cli`.
fn workflow_identity(san: &str) -> Option<(&str, String, &str)> {
    const MARK: &str = "/.github/workflows/";
    let rest = san.strip_prefix("https://github.com/")?;
    let at = rest.find(MARK)?;
    let repository = &rest[..at];
    let (file, git_ref) = rest[at + MARK.len()..].split_once('@')?;
    (repository.split('/').count() == 2 && !file.is_empty() && !git_ref.is_empty())
        .then(|| (repository, format!(".github/workflows/{file}"), git_ref))
}

/// Where the trust root comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TufSettings {
    /// Refresh the root with TUF; off: the embedded root only (air-gapped
    /// instances).
    pub enabled: bool,
    /// The TUF cache: verified metadata, served offline when Sigstore's
    /// repository cannot be reached. None: no cache.
    pub cache_dir: Option<PathBuf>,
    /// Another TUF repository than Sigstore's, bootstrapped from the same
    /// embedded root (tests).
    pub repository: Option<String>,
}

/// What the current trust root was loaded from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootSource {
    /// The root embedded in this build.
    Embedded,
    /// Fetched with TUF.
    Tuf,
    /// The TUF cache, verified again offline.
    TufCache,
}

/// The Sigstore trust root the checks use, refreshed with TUF.
pub struct TrustRoot {
    current: RwLock<(Arc<Verifier>, RootSource)>,
    settings: TufSettings,
}

impl TrustRoot {
    /// The embedded root, never refreshed.
    pub fn embedded() -> Self {
        Self::new(TufSettings::default())
    }

    /// The embedded root, until [`TrustRoot::refresh`] finds a newer one.
    pub fn new(settings: TufSettings) -> Self {
        let root = TrustedRoot::from_embedded(SigstoreInstance::PublicGood)
            .expect("the embedded trust root parses");
        let verifier = Verifier::new(&root).expect("the embedded trust root is valid");
        Self {
            current: RwLock::new((Arc::new(verifier), RootSource::Embedded)),
            settings,
        }
    }

    /// The verifier of the current root.
    pub fn verifier(&self) -> Arc<Verifier> {
        self.current.read().expect("not poisoned").0.clone()
    }

    pub fn source(&self) -> RootSource {
        self.current.read().expect("not poisoned").1
    }

    /// Fetch the root with TUF, or else read it from the verified cache;
    /// keep the current one (the embedded root at first) when neither
    /// works. Returns where the current root comes from.
    pub async fn refresh(&self) -> RootSource {
        if !self.settings.enabled {
            return self.source();
        }
        let online = match self.load(false).await {
            Ok(verifier) => return self.set(verifier, RootSource::Tuf),
            Err(e) => e,
        };
        if self.settings.cache_dir.is_some() {
            match self.load(true).await {
                Ok(verifier) => {
                    log::warn!(
                        "Sigstore trust root: TUF refresh failed ({online}); using the TUF cache"
                    );
                    return self.set(verifier, RootSource::TufCache);
                }
                Err(e) => log::warn!(
                    "Sigstore trust root: TUF refresh failed ({online}), and the cache too ({e})"
                ),
            }
        } else {
            log::warn!("Sigstore trust root: TUF refresh failed ({online})");
        }
        let kept = self.source();
        if kept == RootSource::Embedded {
            log::warn!("Sigstore trust root: using the root embedded in this build");
        }
        kept
    }

    fn set(&self, verifier: Verifier, source: RootSource) -> RootSource {
        *self.current.write().expect("not poisoned") = (Arc::new(verifier), source);
        source
    }

    async fn load(&self, offline: bool) -> Result<Verifier, String> {
        let mut config = match &self.settings.repository {
            Some(url) => TufConfig::custom(
                url.clone(),
                TufBootstrap::trusted(SigstoreInstance::PublicGood.tuf_root()),
            ),
            None => TufConfig::production(),
        };
        config = match &self.settings.cache_dir {
            Some(dir) => config.with_cache_dir(dir.clone()),
            None => config.without_cache(),
        };
        if offline {
            config = config.offline();
        } else {
            // Timeouts: a stalled mirror never holds the refresh forever.
            let client = reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(60))
                .user_agent(concat!("forgeshelf/", env!("CARGO_PKG_VERSION")))
                .build()
                .map_err(|e| e.to_string())?;
            config = config.with_http_client(client);
        }
        let root = TrustedRoot::from_tuf(config)
            .await
            .map_err(|e| e.to_string())?;
        Verifier::new(&root).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    fn fixture(name: &str) -> Vec<u8> {
        let path = format!(
            "{}/tests/fixtures/sigstore/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    fn text(name: &str) -> String {
        String::from_utf8(fixture(name)).unwrap().trim().to_owned()
    }

    fn verifier() -> Arc<Verifier> {
        TrustRoot::embedded().verifier()
    }

    const CLI: AttestationPolicy<'static> = AttestationPolicy {
        repository: "cli/cli",
        workflow: ".github/workflows/deployment.yml",
        git_ref: None,
    };

    fn attest(bundle: &[u8], sha256: &str, want: AttestationPolicy<'_>) -> Result<String, String> {
        verify_attestation(&verifier(), bundle, sha256, &want).map_err(|e| e.0)
    }

    /// Change one character in the middle of a string field.
    fn tamper(json: &[u8], pointer: &str) -> Vec<u8> {
        let mut v: Value = serde_json::from_slice(json).unwrap();
        let field = v.pointer_mut(pointer).unwrap();
        let mut s = field.as_str().unwrap().to_owned();
        let i = s.len() / 2;
        let c = if &s[i..=i] == "A" { "B" } else { "A" };
        s.replace_range(i..=i, c);
        *field = Value::String(s);
        serde_json::to_vec(&v).unwrap()
    }

    #[test]
    fn github_attestations_verify_against_the_embedded_root() {
        let cli = fixture("cli-bundle.json");
        let digest = text("cli-digest.txt");
        let san = attest(&cli, &digest, CLI).unwrap();
        assert_eq!(
            san,
            "https://github.com/cli/cli/.github/workflows/deployment.yml@refs/heads/trunk"
        );
        // Released from a branch: workflow and ref as the certificate says.
        attest(
            &cli,
            &digest.to_ascii_uppercase(),
            AttestationPolicy {
                repository: "CLI/cli",
                workflow: ".github/workflows/deployment.yml",
                git_ref: Some("refs/heads/trunk"),
            },
        )
        .unwrap();
        attest(
            &fixture("uv-bundle.json"),
            &text("uv-digest.txt"),
            AttestationPolicy {
                repository: "astral-sh/uv",
                workflow: ".github/workflows/release.yml",
                git_ref: Some("refs/heads/main"),
            },
        )
        .unwrap();
    }

    #[test]
    fn attestations_of_other_files_or_signers_are_refused() {
        let cli = fixture("cli-bundle.json");
        let digest = text("cli-digest.txt");
        let refused = |bundle: &[u8], sha: &str, want: AttestationPolicy<'_>, why: &str| {
            let err = attest(bundle, sha, want).unwrap_err();
            assert!(err.contains(why), "expected {why:?}: {err}");
        };
        refused(&cli, &"0".repeat(64), CLI, "does not verify");
        refused(&cli, &text("uv-digest.txt"), CLI, "does not verify");
        refused(&cli, "nope", CLI, "not a SHA-256");
        let repo = |repository| AttestationPolicy { repository, ..CLI };
        refused(&cli, &digest, repo("cli/clj"), "not a workflow of cli/clj");
        // A prefix of the repository is another repository.
        refused(&cli, &digest, repo("cli/c"), "not a workflow of cli/c");
        refused(&cli, &digest, repo("cl"), "not a workflow of cl");
        refused(
            &cli,
            &digest,
            AttestationPolicy {
                workflow: ".github/workflows/release.yml",
                ..CLI
            },
            "not workflow .github/workflows/release.yml",
        );
        // Signed on a branch: a tag is no default.
        refused(
            &cli,
            &digest,
            AttestationPolicy {
                git_ref: Some("refs/tags/v2.108.0"),
                ..CLI
            },
            "not on refs/tags/v2.108.0",
        );
    }

    #[test]
    fn tampered_attestations_are_refused() {
        let cli = fixture("cli-bundle.json");
        let digest = text("cli-digest.txt");
        for pointer in [
            "/dsseEnvelope/payload",
            "/dsseEnvelope/signatures/0/sig",
            "/verificationMaterial/tlogEntries/0/inclusionProof/hashes/0",
            "/verificationMaterial/certificate/rawBytes",
        ] {
            assert!(
                attest(&tamper(&cli, pointer), &digest, CLI).is_err(),
                "{pointer}"
            );
        }
        // A well-formed statement naming another repository, re-encoded.
        let mut v: Value = serde_json::from_slice(&cli).unwrap();
        let payload = STANDARD
            .decode(v["dsseEnvelope"]["payload"].as_str().unwrap())
            .unwrap();
        let mut statement: Value = serde_json::from_slice(&payload).unwrap();
        statement["predicate"]["buildDefinition"]["externalParameters"]["workflow"]["repository"] =
            "https://github.com/evil/cli".into();
        v["dsseEnvelope"]["payload"] = STANDARD.encode(statement.to_string()).into();
        assert!(attest(&serde_json::to_vec(&v).unwrap(), &digest, CLI).is_err());
        // The log entry's time moved.
        let mut v: Value = serde_json::from_slice(&cli).unwrap();
        let time = v
            .pointer_mut("/verificationMaterial/tlogEntries/0/integratedTime")
            .unwrap();
        let moved = time.as_str().unwrap().parse::<i64>().unwrap() + 60;
        *time = Value::String(moved.to_string());
        assert!(attest(&serde_json::to_vec(&v).unwrap(), &digest, CLI).is_err());
        assert!(
            attest(b"{}", &digest, CLI)
                .unwrap_err()
                .contains("not a Sigstore bundle")
        );
    }

    #[test]
    fn bundles_of_other_kinds_or_instances_are_refused() {
        let digest = text("cli-digest.txt");
        // A cosign signature is no attestation.
        assert!(
            attest(
                &fixture("cosign.sigstore.json"),
                &text("cosign-digest.txt"),
                CLI
            )
            .unwrap_err()
            .contains("no attestation")
        );
        // GitHub's own Sigstore instance (immutable releases) does not
        // chain to the public-good root.
        assert!(
            attest(&fixture("cli-github-bundle.json"), &digest, CLI)
                .unwrap_err()
                .contains("does not verify")
        );
        // An attestation is no cosign signature of the file.
        assert!(
            verify_bundle(
                &verifier(),
                &fixture("cli-bundle.json"),
                &digest,
                "https://github.com/cli/cli/.github/workflows/deployment.yml@refs/heads/trunk",
                GITHUB_ACTIONS_ISSUER,
            )
            .unwrap_err()
            .0
            .contains("not a signature of the file")
        );
    }

    #[test]
    fn a_bundle_holding_both_kinds_is_what_the_library_parses() {
        // The attestation, with the cosign bundle's message signature
        // added: the library parses (and would verify) the DSSE envelope,
        // so it is no signature of the file, whatever its keys say.
        let mut both: Value = serde_json::from_slice(&fixture("cli-bundle.json")).unwrap();
        let cosign: Value = serde_json::from_slice(&fixture("cosign.sigstore.json")).unwrap();
        both["messageSignature"] = cosign["messageSignature"].clone();
        let both = serde_json::to_vec(&both).unwrap();
        assert!(matches!(
            parse(&both).unwrap().content,
            SignatureContent::DsseEnvelope(_)
        ));
        let err = verify_bundle(
            &verifier(),
            &both,
            &text("cli-digest.txt"),
            "https://github.com/cli/cli/.github/workflows/deployment.yml@refs/heads/trunk",
            GITHUB_ACTIONS_ISSUER,
        )
        .unwrap_err()
        .0;
        assert!(err.contains("not a signature of the file"), "{err}");
        // Nor with the cosign bundle's own digest and signer.
        assert!(
            verify_bundle(
                &verifier(),
                &both,
                &text("cosign-digest.txt"),
                "keyless@projectsigstore.iam.gserviceaccount.com",
                "https://accounts.google.com",
            )
            .is_err()
        );
    }

    #[test]
    fn attestations_from_another_issuer_are_refused() {
        // The cosign bundle verifies (chain, log, signature of the file),
        // but its identity was issued by Google, not GitHub Actions: the
        // checks an attestation's bundle goes through refuse it.
        let cosign = parse(&fixture("cosign.sigstore.json")).unwrap();
        let digest = text("cosign-digest.txt");
        let err = verify_signed_attestation(&verifier(), &cosign, &digest)
            .unwrap_err()
            .0;
        assert!(err.contains("does not verify"), "{err}");
        assert!(err.to_ascii_lowercase().contains("issuer"), "{err}");
        // The same checks with Google's issuer pass: only the issuer failed.
        let google =
            VerificationPolicy::any_identity().require_issuer("https://accounts.google.com");
        let result = verifier()
            .verify(Sha256Hash::from_hex(&digest).unwrap(), &cosign, &google)
            .unwrap();
        complete(&result).unwrap();
        // And whole, as an attestation: refused.
        assert!(attest(&fixture("cosign.sigstore.json"), &digest, CLI).is_err());
    }

    #[test]
    fn keyless_cosign_bundles_need_the_exact_identity_and_issuer() {
        let bundle = fixture("cosign.sigstore.json");
        let digest = text("cosign-digest.txt");
        let id = "keyless@projectsigstore.iam.gserviceaccount.com";
        let google = "https://accounts.google.com";
        let check = |bundle: &[u8], sha: &str, id: &str, issuer: &str| {
            verify_bundle(&verifier(), bundle, sha, id, issuer).map_err(|e| e.0)
        };
        check(&bundle, &digest, id, google).unwrap();
        assert!(check(&bundle, &"0".repeat(64), id, google).is_err());
        assert!(check(&bundle, &digest, "evil@example.com", google).is_err());
        // Same text, as a URI: the kind of identity counts.
        assert!(check(&bundle, &digest, &format!("mailto://{id}"), google).is_err());
        assert!(check(&bundle, &digest, id, GITHUB_ACTIONS_ISSUER).is_err());
        assert!(
            check(
                &tamper(&bundle, "/messageSignature/signature"),
                &digest,
                id,
                google
            )
            .is_err()
        );
    }

    #[test]
    fn workflow_identities_are_split_at_the_workflow_directory() {
        assert_eq!(
            workflow_identity("https://github.com/o/r/.github/workflows/a.yml@refs/tags/v1"),
            Some(("o/r", ".github/workflows/a.yml".into(), "refs/tags/v1"))
        );
        assert_eq!(
            workflow_identity("https://github.com/o/r/x/.github/workflows/a.yml@main"),
            None
        );
        assert_eq!(
            workflow_identity("https://github.com/o/r/.github/workflows/a.yml"),
            None
        );
        assert_eq!(
            workflow_identity("https://gitlab.com/o/r//.github/workflows/a.yml@x"),
            None
        );
    }

    #[tokio::test]
    async fn an_unreachable_tuf_repository_keeps_the_embedded_root() {
        let dir = std::env::temp_dir().join(format!("forgeshelf-tuf-{}", std::process::id()));
        let root = TrustRoot::new(TufSettings {
            enabled: true,
            cache_dir: Some(dir.clone()),
            // Nothing listens on port 9 of the loopback.
            repository: Some("http://127.0.0.1:9/".into()),
        });
        assert_eq!(root.refresh().await, RootSource::Embedded);
        // The embedded root still verifies.
        verify_attestation(
            &root.verifier(),
            &fixture("cli-bundle.json"),
            &text("cli-digest.txt"),
            &CLI,
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(dir);
        // Off: nothing is fetched.
        assert_eq!(TrustRoot::embedded().refresh().await, RootSource::Embedded);
    }

    #[tokio::test]
    #[ignore = "network: reads Sigstore's TUF repository"]
    async fn the_trust_root_is_refreshed_with_tuf_then_read_offline() {
        let dir = std::env::temp_dir().join(format!("forgeshelf-tuf-live-{}", std::process::id()));
        let settings = TufSettings {
            enabled: true,
            cache_dir: Some(dir.clone()),
            repository: None,
        };
        assert_eq!(
            TrustRoot::new(settings.clone()).refresh().await,
            RootSource::Tuf
        );
        // Offline now: the verified cache.
        let root = TrustRoot::new(settings);
        assert!(root.load(true).await.is_ok());
        verify_attestation(
            &root.verifier(),
            &fixture("cli-bundle.json"),
            &text("cli-digest.txt"),
            &CLI,
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
