# Forgeshelf

Release-driven, multi-forge package proxy cache. Forgeshelf watches GitHub repositories (more forges later), detects new releases and exposes their packages as signed **apt**, **rpm** and **F-Droid** repositories. Binaries are fetched from the forge and cached only when a client requests them.

> Status: design phase. See the design plan and task list in [`docs/PLAN.md`](docs/PLAN.md) (French).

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
task audit            # cargo audit + bun audit
task                  # list every task
```

Git hooks are managed by [prek](https://github.com/j178/prek) (`prek.toml`).

## Configuration

The `forgeshelf` binary reads its configuration from environment variables (see [`.env.example`](.env.example)).

| Variable | Default | Description |
|---|---|---|
| `BIND_ADDR` | `127.0.0.1:8080` | Address the HTTP server listens on |
| `DATABASE_URL` | *(required)* | `sqlite://forgeshelf.db?mode=rwc` or `postgres://…`; migrations run at startup. In dev mode, defaults to an in-memory SQLite database |
| `JWT_SECRET` | *(required)* | Session signing key, at least 32 characters; dev mode falls back to a public key |
| `JWT_TTL_HOURS` | `168` | Session lifetime |
| `FORGESHELF_ADMIN_USERNAME` | `admin` | First administrator, created when the database has no user |
| `FORGESHELF_ADMIN_PASSWORD` | *(unset)* | Password of that first administrator; nothing is created without it |
| `FORGESHELF_GITHUB_TOKEN` | *(unset)* | GitHub token: 5000 API requests per hour instead of 60, and private repositories |
| `FORGESHELF_POLLING` | on | Background polling of the sources (every minute, each source at its own interval); `0` disables it |
| `FORGESHELF_DEV_MODE` | off | Permissive CORS for local development; refused on a non-loopback `BIND_ADDR` |
| `FORGESHELF_ALLOWED_ORIGINS` | *(empty)* | Comma-separated CORS origins outside dev mode; empty means same origin only |
| `FORGESHELF_SIGNING_KEY_FILE` | *(unset)* | ASCII-armored OpenPGP secret key signing the repositories; without it, the stored key is used, or an Ed25519 key is generated on first start |
| `FORGESHELF_SIGNING_KEY_PASSPHRASE` | *(unset)* | Unlocks that key file, and protects the key stored in the database (stored unprotected without it) |
| `FORGESHELF_TRUSTED_PROXY` | off | Take the client address from `X-Forwarded-For`/`Forwarded` (login throttling); only when a reverse proxy is the sole way in (set in `docker-compose.yml`) |
| `FORGESHELF_STORAGE` | `fs` | Where package files are cached: `fs` (a directory) or `s3` (an S3-compatible bucket) |
| `FORGESHELF_STORAGE_PATH` | `data/cache` | Cache directory with `fs` (`/app/data/cache` in the image) |
| `FORGESHELF_S3_BUCKET`, `_REGION`, `_ENDPOINT`, `_PREFIX` | *(prefix `forgeshelf`)* | Bucket with `s3`; the endpoint is for MinIO, Garage, SeaweedFS… |
| `FORGESHELF_S3_ACCESS_KEY_ID`, `_SECRET_ACCESS_KEY` | *(unset)* | Credentials with `s3`; without them, the usual AWS environment and files apply |
| `FORGESHELF_CACHE_MAX_SIZE` | *(unlimited)* | Cache size limit (`50G`, `512M`…, powers of 1024): the least recently used files go first |
| `FORGESHELF_CACHE_MAX_IDLE_DAYS` | *(unlimited)* | Files not requested for this many days go |
| `FORGESHELF_PUBLIC_URL` | *(unset)* | Address clients reach the server at (`https://packages.example.org`); F-Droid indexes announce their repository address from it, and stay relative without it |
| `FORGESHELF_SMTP_URL`, `FORGESHELF_SMTP_FROM` | *(unset)* | Email notifications: `smtp://user:pass@host:587` (STARTTLS), `smtps://…:465` or `smtp://relay:25`, and the sender (`Forgeshelf <bot@example.org>`); both or neither |
| `RUST_LOG` | `info` | Log filter (`env_logger` syntax) |

Authentication: `POST /api/v1/auth/login` with `{"username","password"}` opens a session: a JWT in the `forgeshelf_session` cookie (httpOnly, `SameSite=Strict`, scoped to `/api`, `Secure` over HTTPS), never readable by scripts; the body gives its expiry and the user. Requests that change data with that cookie must carry the `X-Forgeshelf-Csrf` header (any value), which a cross-site page cannot add. `POST /api/v1/auth/logout` clears the cookie; `GET /api/v1/auth/me` returns the signed-in user with their effective `permissions` (highest level on the instance, and per shelf and source), so clients show only the actions they may take. API clients may send the JWT as `Authorization: Bearer <jwt>` instead. After 5 failed attempts on an account (or 20 from one client address) within 15 minutes, sign-in answers `429` with `Retry-After`, before checking any password. Permissions are checked with [casbin](https://casbin.org) (`crates/shelf-http/casbin/model.conf`).

Cache: `GET /api/v1/cache` reports what the binary cache holds: number of files, total size, the configured limits, downloads in progress, and, since the server started, hits, downloads from the forge, requests that joined a download, and the hit rate. It also lists the 100 most requested packages, with their name, source, size, hits and last request. It needs `read` on the instance and backs the Cache page.

Tasks: polls, header indexing, publications and the janitor run as **tasks**. `GET /api/v1/tasks` lists the running ones and the recent history, and `GET /api/v1/tasks/{id}` returns one with its log lines. `GET /api/v1/tasks/events` streams every change as server-sent events: a `task` event when a task starts or ends, and a `log` event for each log line. Behind a reverse proxy, the stream must not be buffered; the response says so with `X-Accel-Buffering: no`. Only rounds that did something, or failed, are kept, for 7 days. All of this needs `read` on the instance, and the Tasks page follows it live.

Notifications: every new release is announced to the channels that want it:

- a **webhook**: a JSON `POST`, with `X-Forgeshelf-Event: release.published`, signed as `X-Forgeshelf-Signature: sha256=<HMAC-SHA256 of the body>` when a secret is set;
- an **ntfy** topic, with an optional access token;
- **email** through the configured SMTP server.

A channel can be limited to some sources and to stable releases. Maintainers manage channels with `GET`/`POST /api/v1/notifications` and `PUT`/`DELETE /api/v1/notifications/{id}`, or from the Notifications page. `POST /api/v1/notifications/{id}/test` sends an example release. Secrets are never read back: leave them out of an update to keep them, send `""` to remove them. Each delivery is recorded on its channel (last delivery, last error), and each announcement appears on the Tasks page.

Users: administrators manage accounts from the Users page or the API. `GET`/`POST /api/v1/users` list and create accounts (password of at least 8 characters, role `admin` or `user`). `PUT /api/v1/users/{id}` changes the display name, role, password and disabled state; a disabled user can no longer sign in, and their read tokens stop working. Administrators cannot demote or disable themselves, and the last active administrator stays. `PUT /api/v1/users/{id}/grants` replaces the user's grants: `read`, `maintain` or `admin` on the whole instance, a shelf or a source. A level includes the ones below it, and changes apply at once.

Sources: `GET`/`POST /api/v1/sources` and `GET`/`PUT`/`DELETE /api/v1/sources/{id}` manage the watched repositories and their selection rules (formats, architectures, include/exclude regexes, number of releases kept, prereleases, polling interval). Reading needs `read` on the instance or the source, writing needs `maintain`; administrators pass every check. A new source is polled right away; `POST /api/v1/sources/{id}/poll` queues a poll on demand. To help add a source, `GET /api/v1/forge/repositories?q=` searches GitHub repositories (`name`, or `owner/name` within one owner; suggested as you type) and `GET /api/v1/forge/preview?owner=&repo=` lists the assets of the latest release with their detected format, flagging packages without a published SHA-256, which are never served. Both need `maintain` on the instance. Polls send the last ETag (an unchanged repository costs no GitHub quota) and stop before the quota runs out, until it resets.

Each poll stores the published releases (drafts excluded) and their **package assets**: `.deb`, `.rpm` (not `.src.rpm`) and `.apk` files with a SHA-256 published by the forge (GitHub publishes it for assets uploaded since June 2025). A release deleted upstream, or past the number of kept releases, is removed. `GET /api/v1/sources/{id}/releases` lists them.

After each poll, the **headers of new packages are indexed**: read by HTTP `Range` requests through the GitHub download redirect (usually a single request of 64 KiB, never the whole package), parsed in Rust (`.deb` control file, `.rpm` header) and stored once per `{format}/v{parser version}/{sha256}`. A file that is not a valid package is not retried; a network error is retried with a growing delay (up to 6 hours). Each package of `GET /api/v1/sources/{id}/releases` carries its `index` state: `pending`, `indexed` (name, version, architecture), `failed` (error, next retry) or `unsupported` (a package format without a parser). Android packages (`.apk`) are read from their end: the ZIP central directory, the APK Signing Block (the SHA-256 of the signer certificate, as F-Droid shows it) and the binary `AndroidManifest.xml` (application id, version code and name, SDK levels, permissions), plus the ABIs of the native libraries. That takes a few requests of a few kilobytes, whatever the size of the APK. The F-Droid shelf publishes an **F-Droid index** for each channel: `index-v2.json` with its `entry.json` for current clients, and `index-v1.json` for older ones. Every version of an application is listed under its application id, with its file in `pool/`, its signer, SDK levels, permissions and native code. The name is the manifest label, or else the repository name. The application page links to the source repository, and the icon is that of its newest APK. `entry.jar` and `index-v1.jar` carry these JSON files with a v1 JAR signature, made by a separate instance key: RSA 3072 with a self-signed certificate. It is generated at the first start, and stored like the OpenPGP key, protected by `FORGESHELF_SIGNING_KEY_PASSPHRASE` when set. F-Droid clients pin the SHA-256 of that certificate: the Repositories page shows it, and so does `GET /api/v1/signing-key` under `fdroid`. The **launcher icon** is extracted on its first request: the highest density PNG or WebP that `resources.arsc` lists for the manifest's icon, since adaptive XML icons cannot be shown as they are. It is then kept in the binary cache storage, and so is the fact that an APK has no bitmap icon. `GET /api/v1/assets/{sha256}/icon` serves it, with `read` on the instance; the source page shows it next to each indexed APK.

Repository metadata is **signed with OpenPGP** in Rust (no `gpg` binary): one key per instance, imported from `FORGESHELF_SIGNING_KEY_FILE` or generated (Ed25519) and kept in the database. Clients import the public key from `/apt/public.key` or `/rpm/public.key`; `GET /api/v1/signing-key` gives its fingerprint, algorithm and creation date.

**Shelves** are the repositories clients see: one `default` shelf per format (APT, RPM, F-Droid) gathers every enabled source that ticked the format, with two channels: `stable` (releases) and `prerelease` (adding the prereleases of the sources that accept them). Each source's rules apply there: kept releases, include/exclude patterns, architectures (matched across Debian and RPM names). After each indexing round, every channel whose content changed is **published as an immutable snapshot**: metadata generated in Rust (`Packages`, `Release`, `InRelease`; `repomd.xml` and its hash-named `primary`, `filelists`, `other`), stored as content-addressed blobs, and switched to in a single transaction. A channel still waiting for package headers keeps serving its previous snapshot: an index is never partial. `GET /api/v1/shelves` lists the shelves with their sources and, per channel, the packages selected, pending or invalid, and the snapshot currently served.

Clients use the **repositories** of the `default` shelves, or of any shelf under `/s/{shelf}/`:

| Format | Address | Client configuration |
|---|---|---|
| APT | `/apt` (suites `stable`, `prerelease`; component `main`) | `deb [signed-by=/etc/apt/keyrings/forgeshelf.asc] https://<host>/apt stable main` |
| RPM | `/rpm/stable`, `/rpm/prerelease` | `baseurl=https://<host>/rpm/stable`, `repo_gpgcheck=1`, `gpgcheck=0`, `gpgkey=https://<host>/rpm/public.key` |
| F-Droid | `/fdroid/repo`, `/fdroid/prerelease/repo` | Add `https://<host>/fdroid/repo?fingerprint=<F-Droid fingerprint>` in the F-Droid client; APKs are served from `pool/`, icons from `icons/` |

Metadata is served from the current snapshot (`InRelease`, `repomd.xml`: one-minute client cache); content-addressed files (`by-hash`, `repodata/<sha256>-…`) are immutable and stay reachable after a republication. A channel not published yet answers `503` with `Retry-After`. Package files (`pool/…`) come from the **lazy binary cache**: the first request downloads the file from the forge once, even when many clients ask at the same time, and streams it while it is stored; the file is served from the cache only after its size and SHA-256 matched, so a partial or corrupt download is never kept (the client gets an error, the next request downloads again). `X-Cache: HIT|MISS` tells which. Package files answer `HEAD` without downloading, single byte ranges (`Range`, `If-Range`, `206`/`416`), and `If-None-Match` against their `ETag` (the SHA-256); `Last-Modified` is the date the file entered the cache. A file gone from the forge answers `502`. **Private repositories** need `FORGESHELF_GITHUB_TOKEN` (read access to their contents): their assets are fetched through the GitHub API with the token, then from the short-lived signed URL GitHub redirects to, without the token; clients are never redirected, neither to the forge nor to a signed URL, since the cache proxies the bytes. An hourly **janitor** keeps the cache within `FORGESHELF_CACHE_MAX_SIZE` and `FORGESHELF_CACHE_MAX_IDLE_DAYS` (an evicted file is downloaded again on its next request) and keeps the last 20 snapshots of each shelf channel, deleting older ones with the metadata files no remaining snapshot lists. **Environments** pin a published state under a name, such as `prod` or `staging`, promoted from a channel:

- **Addresses**: apt clients use the environment's name as suite (`deb … /apt prod main`), dnf uses `/rpm/prod`, and F-Droid uses `/fdroid/prod/repo`.
- **Promotion** pins the current snapshot of the channel. **Rolling back** goes back to the previous version. Both copy the metadata under the environment's name with a fresh date and new signatures, because clients refuse metadata older than what they have already seen. Package files stay as they are.
- **API**: shelf administrators use `GET`/`POST /api/v1/shelves/{id}/environments`, `POST /api/v1/environments/{id}/promote`, `POST /api/v1/environments/{id}/rollback` and `DELETE /api/v1/environments/{id}`, or the Repositories page. The last 20 versions of each environment are kept.

**Visibility**: a shelf is `public` (anonymous clients) or `private`; administrators switch it with `PUT /api/v1/shelves/{id}/visibility` or from the Repositories page. The Repositories page also gives **installation commands** for each APT and RPM repository and channel, anonymous or with a read token: a deb822 `.sources` file with the key in `/etc/apt/keyrings`, or a dnf `.repo` file. For F-Droid, it gives the address to add, carrying the fingerprint, as text and as a QR code. With a token, the address carries the credentials and no QR code is shown. Private shelves are read with a **read token** as HTTP Basic password (any user name): apt `/etc/apt/auth.conf.d/forgeshelf.conf` (`machine <host> login token password <token>`; apt sends these credentials over plain HTTP only if the line reads `machine http://<host>`), dnf `username=token` and `password=<token>` in the `.repo` file. Tokens are created (`POST /api/v1/read-tokens`, optional expiry; the token is shown once and only its SHA-256 is stored), listed with their last use, and revoked (`DELETE /api/v1/read-tokens/{id}`) from the API or the Read tokens page; a token reads every shelf for now, and stops working when the account that created it is disabled. Without valid credentials, a private shelf answers `401` with a Basic challenge; its `public.key` stays public, since dnf fetches `gpgkey` without credentials.

A new release of an already synchronized source becomes a `release_published` event (the first import of a source emits none): stored for the activity feed, `GET /api/v1/events?limit=50` (counts over a period: `GET /api/v1/events/summary?days=7`), and broadcast in-process for the upcoming notifications. The source rules (formats, patterns, prereleases) apply when repositories are published, so editing them takes effect without a new download.

`GET /health` answers `{"status":"ok","version":"…","database":"up"}`, or 503 with `"status":"degraded"` when the database does not respond.

## Checking with real clients

`task test:clients` starts an instance on a throw-away database and watches `cli/cli` (deb and rpm) and LibChecker (APK). It waits for the packages to be indexed and published, then runs these checks in podman containers:

- it installs `gh` with **apt in Debian 13** and **dnf in Fedora 43**;
- it reads the F-Droid repository with **fdroidcl**: index, application details, and the APK, checked against its SHA-256;
- it checks the **JAR signatures** of `entry.jar` and `index-v1.jar` with the JVM, against the published F-Droid fingerprint.

Each check runs anonymously, then with a read token once the repositories are private. fdroidcl downloads from the address the index announces, without the repository credentials, so with a token the APK is fetched and checked by `curl`. The test needs podman and network access to GitHub, the distribution mirrors and the Go module proxy.

## Deployment

Two images, built from [`docker/`](docker):

- **`forgeshelf-http`**: the `forgeshelf` binary (Debian trixie slim, non-root, data in `/app/data`, SQLite by default).
- **`forgeshelf-web`**: the built front served by Caddy, which also proxies `/api/*`, `/health`, `/apt/*`, `/rpm/*`, `/fdroid/*` and `/s/*` to the backend.

The images are published to `git.plopoyop.me/clement/forgeshelf/forgeshelf-http` and `…/forgeshelf-web`, tagged with the version (`v0.1.0`) and `latest`. [`deploy/`](deploy) runs them:

- [`compose.sqlite.yml`](deploy/compose.sqlite.yml): the backend with SQLite, and the front.
- [`compose.postgres.yml`](deploy/compose.postgres.yml): the same with PostgreSQL 19.

```bash
cp deploy/compose.sqlite.yml deploy/.env.example /srv/forgeshelf/ && cd /srv/forgeshelf
mv .env.example .env   # JWT_SECRET, FORGESHELF_PUBLIC_URL, FORGESHELF_ADMIN_PASSWORD…
docker compose -f compose.sqlite.yml up -d   # http://localhost:8081
```

Monitoring: the backend serves `GET /metrics` in the Prometheus text format. It covers:

- HTTP requests by route pattern, method and status, with the time spent;
- the binary cache: hits, downloads from the forges, downloads joined or in flight, files and bytes;
- watched and failing sources;
- running and finished tasks by kind and status;
- the packages and the publication time of each shelf channel;
- the version.

`GET /ready` answers `200` once the database and the cache storage respond, `503` otherwise; `GET /health` stays the liveness probe. The web front does not proxy `/metrics` or `/ready`: scrape the `http` service on its internal network (port 8080).

Put a TLS reverse proxy in front: Caddy answers on `WEB_HTTP_PORT`, plain HTTP. Behind it, `FORGESHELF_PUBLIC_URL` is the public HTTPS address.

To build from this checkout, [`docker-compose.yml`](docker-compose.yml) runs the stack with PostgreSQL 19 (`task docker:up`, with `POSTGRES_PASSWORD`, `JWT_SECRET` and `FORGESHELF_ADMIN_PASSWORD` set).

The image tasks use Docker when available, Podman otherwise:

- `task docker:build` builds both images. `CARGO_BUILD_JOBS` limits the parallel jobs of the release build.
- `task docker:release` builds them, tags them with the version from `Cargo.toml` and `latest`, and pushes them.
- `task docker:smoke` builds them, starts `deploy/compose.sqlite.yml` with `podman-compose`, and checks the front, sign-in and the apt, rpm and F-Droid repositories through Caddy.

## License

[MPL-2.0](LICENSE)
