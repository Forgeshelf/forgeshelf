# Forgeshelf

[![CI](https://github.com/Forgeshelf/forgeshelf/actions/workflows/ci.yml/badge.svg)](https://github.com/Forgeshelf/forgeshelf/actions/workflows/ci.yml)

Release-driven, multi-forge package proxy cache. Forgeshelf watches GitHub, GitLab and Forgejo repositories, detects new releases and exposes their packages as signed **apt**, **rpm**, **Alpine**, **pacman** and **F-Droid** repositories, and an AppImage index. Binaries are fetched from the forge and cached only when a client requests them.

## Features

- **Repositories from releases**: `.deb`, `.rpm`, Android and Alpine `.apk`, Arch `.pkg.tar.zst` and `.AppImage` assets of GitHub, GitLab, Forgejo and Gitea releases (gitlab.com and Codeberg included) become apt, dnf, F-Droid, Alpine and pacman repositories, and an AppImage index, with stable and prerelease channels.
- **Signed metadata**: OpenPGP for apt and rpm, JAR signatures for F-Droid, made in Rust with keys kept by the instance. Packages are served as the projects published them, and only when their SHA-256 is known: published by GitHub or the GitLab package registry, or listed in a checksum file of the release.
- **Lazy cache**: package headers are read with a few HTTP ranges; a file is downloaded once, on its first request, checked, then served from disk or S3.
- **Built packages**: for projects that only publish a bare binary, a declarative recipe builds a `.deb`, an `.rpm`, an Arch and an Alpine package at each release, after checking the project's checksums, minisign or cosign signatures (keyless ones too) and GitHub artifact attestations, with a system user and a service if needed (a hardened systemd unit, an OpenRC script on Alpine), stored and published with the rest; a catalog of tested recipes (fzf, lazygit, zellij, yq, starship, uv…) adds one with its source in a click.
- **Private repositories**: public or private shelves, with read tokens for apt, dnf and F-Droid. Private GitHub repositories are read through the API, the token never leaves the server, and their sources stay out of the shared shelves unless made public.
- **Environments**: pin a state as `prod`, promote it or roll it back, with metadata dated and signed again.
- **Web interface**: sources with repository search, repositories with copy-ready install commands and QR codes, users and permissions, sign-in with an OpenID Connect provider, GitHub or LDAP, read tokens, API tokens for automation (CI, Ansible), live tasks, cache statistics, notifications.
- **Operations**: webhook, ntfy and email notifications; Prometheus metrics and readiness probe; Docker images; SQLite or PostgreSQL.

Forgeshelf is meant for personal or internal use. A client trusts the whole instance: its administrators (and whoever may add sources or recipes) can make clients run code as root. Do not add the repositories of an instance you do not run or trust ([trust model](docs/reference.md#trust-model)).

## Quick start

```bash
mkdir -p /srv/forgeshelf && cd /srv/forgeshelf
curl -fsSLO https://raw.githubusercontent.com/Forgeshelf/forgeshelf/main/deploy/compose.sqlite.yml
curl -fsSL https://raw.githubusercontent.com/Forgeshelf/forgeshelf/main/deploy/.env.example -o .env
$EDITOR .env    # JWT_SECRET, FORGESHELF_PUBLIC_URL, FORGESHELF_ADMIN_PASSWORD
docker compose up -d    # COMPOSE_FILE in .env picks the file; http://localhost:8081
```

Then sign in as `admin`, add a source such as `cli/cli`, and copy the install commands from the Repositories page.

Without containers, install the `.deb` or `.rpm` attached to each [release](https://github.com/Forgeshelf/forgeshelf/releases): it sets up a `forgeshelf` systemd service ([docs/install.md](docs/install.md#native-packages)).

## Documentation

| Document | Content |
|---|---|
| [docs/install.md](docs/install.md) | Installation with Docker Compose or native packages, TLS proxy, first steps, backups, upgrades, monitoring, release verification |
| [docs/clients.md](docs/clients.md) | apt, dnf and F-Droid configuration, anonymous or with a read token; channels and environments |
| [docs/configuration.md](docs/configuration.md) | Every setting, secrets and signing keys |
| [docs/reference.md](docs/reference.md) | How it works, and the HTTP API |
| [docs/external-auth.md](docs/external-auth.md) | Sign-in with OIDC, GitHub and LDAP: design, group rules, security |
| [docs/architecture.md](docs/architecture.md) | Design principles, domain model, components, permissions and decisions |

## Repository layout

| Path | Content |
|---|---|
| `crates/shelf-core` | Domain models, repository traits, business services (no I/O) |
| `crates/shelf-persistence` | sea-orm entities and migrations (SQLite and PostgreSQL) |
| `crates/shelf-forge` | Forge clients (GitHub first) |
| `crates/shelf-formats` | Package parsers (deb, rpm, apk) and repository generators (apt, rpm, F-Droid) |
| `crates/shelf-signing` | OpenPGP and F-Droid JAR signing |
| `crates/shelf-storage` | Blob storage and lazy binary cache |
| `crates/shelf-http` | Actix server, API, package repositories, background workers (`forgeshelf` binary) |
| `packages/forgeshelf-web` | Vue 3 + Vuetify administration frontend |
| `packages/forgeshelf-client` | TypeScript HTTP client for the API |
| `packages/forgeshelf-e2e` | Playwright end-to-end tests |

## Development

Tooling is pinned with [devbox](https://www.jetify.com/devbox) (Rust, Node, bun, taplo, prek, go-task, Playwright Chromium) and driven by [Task](https://taskfile.dev).

```bash
devbox shell          # or `direnv allow` (.envrc runs `use devbox`); installs the git hooks
task install          # git hooks + bun install + cargo build
task dev              # backend (cargo-watch) + frontend (Vite, http://localhost:5173)
task lint             # cargo fmt --check, clippy, type-check, taplo
task test             # cargo test (SQLite) + vitest
task test:rust:pg     # schema scenarios on a disposable PostgreSQL 19 (podman)
task test:e2e         # Playwright
task test:clients     # apt, dnf and fdroidcl against a real instance, anonymous then with a token (podman)
task test:recipes     # packages built from a recipe, installed by apt, dnf, pacman and apk (podman)
task test:catalog     # every catalog recipe built from the real releases, installed by apt and apk (podman)
task test:oidc        # OIDC sign-in end to end against Dex (podman)
task test:ldap        # LDAP sign-in end to end against lldap (podman)
task test:forgejo     # a private Forgejo repository served through apt, apk, pacman and the AppImage index (podman)
task test:storage:s3  # the binary cache on a disposable S3 store (SeaweedFS, podman)
task audit            # cargo audit + bun audit (task audit:new: only what origin/main lacks)
task                  # list every task
```

Git hooks are managed by [prek](https://github.com/j178/prek) (`prek.toml`).

GitHub Actions (`.github/workflows/ci.yml`) runs the same tasks through devbox on every push to `main` and every pull request: `task lint`, `task test`, `task test:rust:pg` and `task test:e2e` (Playwright, report kept as an artifact on failure). The dependency audit runs on `main` at every push and daily, and opens (then closes) an issue labelled `audit` while it fails; on pull requests it fails only on advisories `main` does not already have, so an advisory published for an existing dependency does not block every pull request until Renovate, which opens security updates at once, brings the fix.

`.github/workflows/integration.yml` runs the podman suites every night and by hand: `task test:clients`, `test:recipes`, `test:catalog`, `test:forgejo`, `test:oidc`, `test:ldap` and `test:storage:s3`, each in its own job. A pull request changing them (`scripts/*-e2e.ts`, `recipes/`, `Taskfile.yml`, `devbox.json`, `devbox.lock` or the workflow) runs them too. On `main`, a failing suite (setup and build included) opens an issue labelled `integration`, updated while it fails and closed once it passes again. CI pulls Docker Hub images through Google's mirror (`.github/containers/docker-hub-mirror.conf`): Docker Hub limits anonymous pulls per IP, and runners share theirs.

### Checking with real clients

`task test:clients` starts an instance on a throw-away database and watches `cli/cli` (deb and rpm) and LibChecker (APK). It waits for the packages to be indexed and published, then runs these checks in podman containers:

- it installs `gh` with **apt in Debian 13** and **dnf in Fedora 45**;
- it reads the F-Droid repository with **fdroidcl**: index, application details, and the APK, checked against its SHA-256;
- it checks the **JAR signatures** of `entry.jar` and `index-v1.jar` with the JVM, against the published F-Droid fingerprint.

Each check runs anonymously, then with a read token once the repositories are private. fdroidcl downloads from the address the index announces, without the repository credentials, so with a token the APK is fetched and checked by `curl`. The test needs podman and network access to GitHub, the distribution mirrors and the Go module proxy.

`task test:recipes` watches `junegunn/fzf` and `zellij-org/zellij`, which only publish archives of their binaries, gives them recipes (for fzf: system user, directory, service, as a systemd unit and, on Alpine, an OpenRC script; for zellij: its musl build for Alpine, its binary checked against the release's checksum file of that archive), waits until the Debian, RPM, Arch and Alpine packages are built and published, then installs them with **apt in Debian 13 and Ubuntu 26.04**, **dnf in Fedora 45**, **pacman in Arch Linux** and **apk in Alpine 3.25**: the binary runs, the user and directory exist, `systemd-analyze verify` accepts the unit (OpenRC reads the script on Alpine), and removing the package removes the binary.

### Container images

Two images, built from [`docker/`](docker):

- **`forgeshelf-http`**: the `forgeshelf` binary (Debian trixie slim, non-root, data in `/app/data`, SQLite by default).
- **`forgeshelf-web`**: the built front served by Caddy, which also proxies `/api/*`, `/health`, `/apt/*`, `/rpm/*`, `/fdroid/*`, `/alpine/*`, `/arch/*`, `/appimage/*`, `/gh/*` and `/s/*` to the backend.

They are published to `ghcr.io/forgeshelf/forgeshelf-http` and `ghcr.io/forgeshelf/forgeshelf-web` for amd64 and arm64, tagged with the version (`v0.1.0`), the minor version (`v0.1`) and `latest`. [`deploy/`](deploy) runs the published images; [`docker-compose.yml`](docker-compose.yml) builds them from this checkout, with PostgreSQL 19 (`task docker:up`, with `POSTGRES_PASSWORD`, `JWT_SECRET` and `FORGESHELF_ADMIN_PASSWORD` set).

The image tasks use Docker when available, Podman otherwise:

- `task docker:build` builds both images. `CARGO_BUILD_JOBS` limits the parallel jobs of the release build.
- `task docker:release` builds them, tags them with the version from `Cargo.toml` and `latest`, and pushes them (by hand; releases normally go through GitHub, below).
- `task docker:smoke` builds them, starts `deploy/compose.sqlite.yml` with `podman-compose`, and checks the front, sign-in and the apt, rpm and F-Droid repositories through Caddy.

### Native packages

`task package:build` builds, in containers, a static binary (musl) and the web interface, and packs them with [nfpm](https://nfpm.goreleaser.com/) ([`packaging/`](packaging)) as a tarball, a `.deb` and a `.rpm` for the machine's architecture, in `dist/packages`. `task test:packages` installs them in Debian 13, Ubuntu 26.04 and Fedora 45, runs the server, signs in and removes them.

### Releases

[release-please](https://github.com/googleapis/release-please) keeps a release pull request open on GitHub, with the changelog written from the Conventional Commits merged into `main` and the version bumped in `Cargo.toml`, `Cargo.lock` and the `package.json` files of the packages. Merging it tags `vX.Y.Z` and creates the GitHub release as a draft, builds both images for amd64 and arm64 on native runners before pushing them to ghcr.io, and attaches the tested native packages of both architectures to the release before publishing it: published releases are immutable (`.github/workflows/release.yml`). Packages, `SHA256SUMS` and images get a build provenance attestation, and `SHA256SUMS` and the images a cosign keyless signature ([verification](docs/install.md#verify-a-release)). Each image index is pushed under a `run-<run id>` tag, which stays, and gets its `vX.Y.Z`, `vX.Y` and `latest` tags only once it is attested, signed and verified. Only `feat`, `fix` and `perf` commits, or a breaking change, lead to a release; `chore`, `ci`, `docs`, `test`, `refactor`, `build` and `style` commits do not.

Dependencies are kept up to date by [Renovate](https://docs.renovatebot.com/), run every night by `.github/workflows/renovate.yml` with the shared `plopoyop/renovate-config` presets (`renovate.json`): Rust crates, web packages and devbox packages are grouped, and minor devbox and GitHub Actions updates merge on their own once CI passes. Workflows pin each action to a commit SHA, with its version in a comment, which Renovate keeps up to date (`helpers:pinGitHubActionDigests`): a tag can be moved to other code, a commit cannot. Updates of what ships (Rust crates in `[dependencies]`, web packages in `dependencies`, the runtime base images) are `fix(deps)` commits and lead to a patch release; every other update (devbox, GitHub Actions, dev dependencies, test and builder images) is a `chore` commit and leads to none. Some updates are held back on purpose: `rand` stays on 0.8 for pgp, TypeScript on 6 for vue-tsc, Ubuntu on LTS releases, and Fedora below the release whose tag still points to rawhide (raise that bound in `renovate.json` at each Fedora release).

Both workflows run as the `forgeshelf-bot` GitHub App, so CI runs on the pull requests they open. They read the app ID from the `BOT_APP_ID` organization variable and its private key from the `BOT_PRIVATE_KEY` organization secret.

## License

[MPL-2.0](LICENSE)
