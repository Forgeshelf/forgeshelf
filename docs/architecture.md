# Architecture

Forgeshelf is a release-driven package proxy: it watches releases on GitHub, GitLab and Forgejo, and publishes their assets as apt, rpm, Alpine, pacman, F-Droid and AppImage repositories. Metadata is built from package headers read with HTTP Range requests; a binary is only downloaded when a client first asks for it.

This page explains how the pieces fit and why they were designed this way. [reference.md](reference.md) describes each feature and the HTTP API.

## Design principles

| Principle | Why |
|---|---|
| Package headers are read with **HTTP Range** requests (64 KiB first, larger prefixes only when a header needs them) | Repository metadata is generated **without downloading the package**: this is what makes lazy caching possible. |
| **Parsed headers are stored** by asset SHA256 and source, with a parser version per format | Each asset is parsed once; bumping a parser version re-parses only that format. Headers are stored per source as well: a digest says nothing about what another source's URL serves. |
| Checksums come from the **SHA256 digest the forge publishes** for each asset | Metadata carries trustworthy checksums without the file having been fetched. |
| **Content-addressed metadata** (`by-hash`, `{sha}-primary.xml.gz`) | A client reading an older `InRelease` or `repomd.xml` never sees inconsistent files. |
| **Complete snapshot or nothing**: 503 with `Retry-After` while a header is missing | A partial index is never published. |
| Each snapshot carries a **fingerprint** of its content and signing keys | An unchanged shelf is not republished. |
| **Channels** `stable` and `prerelease` | Clients choose whether they get prereleases. |
| Only metadata is signed (`repo_gpgcheck=1`, `gpgcheck=0`) | Packages are not re-signed, so they never need to be downloaded to publish them. |
| **Immutable snapshots**, with **environments** (`preprod`, `prod`) pointing to one | Promotion and rollback are atomic. On rollback the `Date:` of the Release is refreshed, otherwise apt refuses an older Release. With an apt `Valid-Until`, only the signatures of the current snapshot and environment versions are renewed in place. |
| Atomic switch, `InRelease` replaced last | Clients never see a broken state. |
| A **task queue** with step-by-step logs streamed to the interface | Synchronisation is visible while it runs. |
| Access statistics counted by the application | No reverse-proxy log parsing. |
| Metadata generated and signed in native Rust, **no shell calls** (no apt-ftparchive, createrepo_c or gpg) | No command injection, no system dependency, and the generators are unit-tested. |

## Domain model

```
Forge (GitHub, GitLab, Forgejo)
  └─ Source       = a watched repository (owner/repo) + selection rules
       └─ Release → Asset (.deb, .rpm, .apk, .pkg.tar.zst, .AppImage + digest)
                      └─ PackageMeta (parsed header, keyed by sha256 and source)

Shelf            = a published repository of one format
  ├─ gathers N sources
  ├─ Channel: stable | prerelease
  ├─ Snapshot: frozen, signed metadata
  └─ Environment (optional): prod → snapshot X
```

- **Source**: a repository on a forge, the formats to publish, and filters: include or exclude regexes on asset names, architectures, the N latest releases, prereleases or not.
- **Shelf**: what clients see. Each format has a `default` shelf (`/apt`, `/rpm`, `/fdroid/repo`, …) gathering every public source of that format; more shelves can be created (`/s/{shelf}/{format}`), and each public source also gets its own (`/gh/{owner}/{repo}/{format}`). A private source (by default, one whose repository is private) is only in the shelves that list it.
- **Visibility**: a shelf is `public` (anonymous access) or `private`. Clients authenticate with HTTP Basic and a **read token** as the password. A source only appears in the shelves that contain it: indexes never depend on who asks.
- **Lazy cache**: a binary is downloaded at the **first client request**, streamed to the client while it is written to the cache, then checked against the digest. Until that check, a download's bytes are only its origin's (the forge and repository it comes from): a request for another origin's copy of the same digest downloads that copy itself, into a blob of its own, and the first copy verified enters the cache. A cached file is then served only through the origins that downloaded and verified it themselves (`cache_proofs`, matched on the exact forge and on the owner and repository whatever their case, as forges match them): a digest is a claim any source can make, so another origin's first request still downloads from its own upstream, and once its copy is verified it shares the stored blob. A response reaching the end of the file keeps its last byte until the check, so a file whose digest does not match never reaches a client whole, and its response ends on an error; a range before the end is sent as its bytes arrive, unverified, like any range a client checks only once it holds the whole file. Later requests are served from the cache, and an eviction policy (maximum size, least recently used first, or idle days) empties it.

## Components

```
┌─ web (Caddy) ───────────────────────────────────────────────┐
│  /            Vue 3 + Vuetify interface (static SPA)        │
│  /api/*       ─┐                                            │
│  repositories ─┴─► reverse_proxy http:8080                  │
└─────────────────────────────────────────────────────────────┘
┌─ http (Rust binary, shelf-http) ────────────────────────────┐
│ Actix-web                                                   │
│  ├─ /api/v1/*   REST API (JWT, casbin)                      │
│  ├─ /apt /rpm /alpine /arch /fdroid /appimage /s /gh        │
│  │              repositories (anonymous or HTTP Basic)      │
│  └─ /health, /metrics                                       │
│ tokio workers: poller · builder · indexer · publisher ·     │
│                janitor                                      │
│ Database: SQLite or PostgreSQL (sea-orm)                    │
│ Blobs and binary cache: OpenDAL (disk or S3)                │
└─────────────────────────────────────────────────────────────┘
```

The Cargo workspace is layered: `shelf-core` holds the models, the repository traits and the business services without I/O; the other crates implement them (persistence, forges, formats, signing, storage, synchronisation), and `shelf-http` wires everything into the binary. The repository layout is described in the [README](../README.md#repository-layout).

### Extension points

- **`Forge`** (`shelf-forge`): lists releases with conditional requests, reads assets by range, streams downloads and searches repositories. GitHub, GitLab and Forgejo implement it; private assets go through the forge's authenticated route, never with a token in a URL.
- **`RangeReader`** (`shelf-core`): ranged reads over an asset, shared by every package parser.
- **Package parsers and repository generators** (`shelf-formats`): one parser per package format and one generator per repository format, each with its own parser version.
- **Repository traits** (`shelf-core::repository`): the persistence boundary, implemented by sea-orm for SQLite and PostgreSQL with shared migrations.

### Permissions

casbin uses a `sub, obj, act` model with strict equality. Implied levels are **expanded when the policies load**, so `enforce()` is a lookup; policies are rebuilt from the `grants` table at start-up and after each change, under a reload lock.

| Element | Values |
|---|---|
| Subjects | `user:<uuid>` (interface or API session), `token:<uuid>` (read token), `anonymous` |
| Objects | `instance`, `shelf:<uuid>`, `source:<uuid>` |
| Actions | `read` < `maintain` < `admin`; `admin` implies `maintain` and `read` |

- **Public shelf**: the `anonymous, shelf:<id>, read` policy is **derived from the shelf's visibility** at each load and never stored in `grants`, so the two cannot drift apart.
- **Instance admins** bypass casbin. **Maintainers** manage sources and trigger synchronisations, but not users or keys.
- A denial is always **403**, whether the object exists or not. Anonymous repository requests get 401 with `WWW-Authenticate: Basic`, so apt and dnf send their credentials.

## Points of care

1. **Android packages**: the binary AndroidManifest is parsed (package, versionCode, minSdk) along with the signer certificate and the icon, and the F-Droid index is signed as a JAR (PKCS#7). An APK without a developer signature cannot be installed: it is excluded and reported in the interface.
2. **Forge rate limits**: conditional requests (`If-None-Match`; GitHub does not count 304 answers) and a polling interval per source.
3. **Version ordering**: Debian versions (epoch:upstream-revision), rpmvercmp, Alpine and pacman versions and the Android versionCode each follow their own rules, checked against reference tests.
4. **Cache integrity**: a binary enters the cache only once its SHA256 matches. If it does not, the file is dropped and the next request fails. A cached binary is served only through the origins (forge and repository) that downloaded and verified it themselves, and a shelf serves only the files its sources' rules select or that one of its snapshots or environment versions still lists.
5. **No package re-signing** by default (`gpgcheck=0`, `repo_gpgcheck=1`): re-signing would require downloading every package and defeat lazy caching.
6. **Built packages**: a recipe turns a bare binary into a `.deb` and an `.rpm` when the release is detected. Such a package cannot be downloaded again, so it is stored apart from the cache (`built/` keys) and its row in `assets` (`forge_asset_id` starting with `built:`) is left alone by synchronizations. It is deleted only once its source no longer publishes it and no kept snapshot's index lists it (apt `Packages`, rpm `primary.xml.gz`, the Arch Linux database, Alpine's `packages.json`, F-Droid's `index-v2.json`, the AppImage `index.json`). A release gone from the forge is marked (`removed_at`), never deleted by the synchronization: the janitor deletes its forge assets once no kept snapshot or environment version lists them, and the release with its last asset. Recipes are declarative: package scripts are generated from them (system user, directories, systemd service), never written by users, since they run as root on every client.

## Decisions

| Topic | Decision |
|---|---|
| `.apk` | Android packages go to an **F-Droid** repository; Alpine `.apk` files are told apart by their `<name>-<version>-r<N>.apk` name |
| Database | **SQLite and PostgreSQL** through sea-orm, with shared migrations, and CI testing both |
| Client access | **Anonymous and authenticated**: `public` or `private` shelves, HTTP Basic with read tokens |
| Stack | Actix-web, sea-orm, JWT + argon2, casbin; a bun monorepo with Vue 3 + Vuetify; devbox, Taskfile, prek; two images behind Caddy |
| Secrets at rest | Notification channel settings encrypted with AES-256-GCM under `FORGESHELF_SECRETS_KEY`, bound to their row, naming their key by an id derived from it so keys rotate; optional, like the signing key passphrase, and applied to stored rows at startup |
| Licence | MPL-2.0 |
