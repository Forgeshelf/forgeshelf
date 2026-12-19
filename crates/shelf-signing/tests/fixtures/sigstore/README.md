# Sigstore fixtures

Real Sigstore material recorded from public releases, checked offline
against the public-good trust root embedded in `sigstore-trust-root`:

- `cli-bundle.json`, `cli-digest.txt`: a GitHub artifact attestation of
  cli/cli 2.108.0 (`gh_2.108.0_linux_amd64.tar.gz`), signed by
  `.github/workflows/deployment.yml@refs/heads/trunk`.
- `cli-bundle.json.sn`: the same bundle as the attestations API serves it
  from `bundle_url` (snappy raw block).
- `cli-github-bundle.json`, `.json.sn`: cli/cli's immutable-release
  attestation, signed by GitHub's own Sigstore instance: never trusted.
- `cli-attestations.json`: the API answer for that digest (bundles offloaded
  to `bundle_url`, whose signed query strings are removed).
- `uv-bundle.json`, `uv-digest.txt`, `uv-attestations.json`: astral-sh/uv
  0.14.0, `.github/workflows/release.yml@refs/heads/main` (bundles inline);
  `uv-bundle.json.sn`, the same bundle from `bundle_url`.
- `uv-installer.sh`: uv 0.14.0's installer script, one of the subjects of
  that attestation (small enough to build a package from in tests).
- `cosign.sigstore.json`, `cosign-digest.txt`: the keyless `cosign sign-blob`
  bundle of `cosign-linux-amd64` 3.1.7
  (`keyless@projectsigstore.iam.gserviceaccount.com`, Google accounts).
