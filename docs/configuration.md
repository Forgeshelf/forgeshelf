# Configuration

The `forgeshelf` binary reads its configuration from environment variables. [`.env.example`](../.env.example) lists them for development, and [`deploy/.env.example`](../deploy/.env.example) for a deployment with the published images.

| Variable | Default | Description |
|---|---|---|
| `BIND_ADDR` | `127.0.0.1:8080` | Address the HTTP server listens on |
| `DATABASE_URL` | *(required)* | `sqlite://forgeshelf.db?mode=rwc` or `postgres://…`; migrations run at startup. In dev mode, defaults to an in-memory SQLite database |
| `JWT_SECRET` | *(required)* | Session signing key, at least 32 characters; dev mode falls back to a public key |
| `JWT_TTL_HOURS` | `168` | Session lifetime |
| `FORGESHELF_ADMIN_USERNAME` | `admin` | First administrator, created when the database has no user |
| `FORGESHELF_ADMIN_PASSWORD` | *(unset)* | Password of that first administrator; nothing is created without it |
| `FORGESHELF_GITHUB_TOKEN` | *(unset)* | GitHub token: 5000 API requests per hour instead of 60, and private repositories |
| `FORGESHELF_FORGES` | `codeberg,gitlab` | Forges besides GitHub, comma-separated names; empty for none. `codeberg` and `gitlab` (gitlab.com) need nothing more |
| `FORGESHELF_FORGE_<NAME>_KIND`, `_URL`, `_TOKEN` | *(per name)* | For each other forge: `forgejo`, `gitea` or `gitlab`, its web address (`https://git.example.org`) and an optional token (private repositories; read access only, never a maintainer's: see below). `<NAME>` is the name in capitals, dashes as underscores |
| `FORGESHELF_POLLING` | on | Background polling of the sources (every minute, each source at its own interval); `0` disables it |
| `FORGESHELF_DEV_MODE` | off | Permissive CORS for local development; refused on a non-loopback `BIND_ADDR` |
| `FORGESHELF_ALLOWED_ORIGINS` | *(empty)* | Comma-separated CORS origins outside dev mode; empty means same origin only |
| `FORGESHELF_SIGNING_KEY_FILE` | *(unset)* | ASCII-armored OpenPGP secret key signing the repositories; without it, the stored key is used, or an Ed25519 key is generated on first start |
| `FORGESHELF_SIGNING_KEY_PASSPHRASE` | *(unset)* | Unlocks that key file, and protects the key stored in the database (stored unprotected without it) |
| `FORGESHELF_TRUSTED_PROXY` | off | Take the client address from the right-most `X-Forwarded-For` entry, the one set by the proxy in front, which should replace any value the client sent (login throttling, per-client download limit); `Forwarded` and `X-Real-IP` are ignored. Only when a reverse proxy is the sole way in (set in `docker-compose.yml`) |
| `FORGESHELF_STORAGE` | `fs` | Where package files are cached: `fs` (a directory) or `s3` (an S3-compatible bucket) |
| `FORGESHELF_STORAGE_PATH` | `data/cache` | Cache directory with `fs` (`/app/data/cache` in the image) |
| `FORGESHELF_S3_BUCKET`, `_REGION`, `_ENDPOINT`, `_PREFIX` | *(prefix `forgeshelf`)* | Bucket with `s3`; the endpoint is for MinIO, Garage, SeaweedFS…. Add a lifecycle rule aborting incomplete multipart uploads (`AbortIncompleteMultipartUpload`, after a day): an upload cut short whose abort the store did not answer is otherwise kept, and billed, for ever |
| `FORGESHELF_S3_ACCESS_KEY_ID`, `_SECRET_ACCESS_KEY` | *(unset)* | Credentials with `s3`; without them, the usual AWS environment and files apply |
| `FORGESHELF_CACHE_MAX_SIZE` | *(unlimited)* | Cache size limit (`50G`, `512M`…, powers of 1024): the least recently used files go first |
| `FORGESHELF_CACHE_MAX_IDLE_DAYS` | *(unlimited)* | Files not requested for this many days go |
| `FORGESHELF_SPOOL_DIR` | `spool` in the parent of `FORGESHELF_STORAGE_PATH` | Where downloads are written while they fill the cache: `data/spool` for the default `data/cache`, `/app/data/spool` in the image, `/var/lib/forgeshelf/spool` for `/var/lib/forgeshelf/cache`; the system temporary directory with `s3`, often a tmpfs held in memory: set it to a directory on disk then. A download starts only when this file system has room for the file (twice when the cache directory is on it). Directories left by a crashed process, and those earlier versions left in the temporary directory, are removed at startup; the server does not start when it cannot create and lock its own there |
| `FORGESHELF_MIN_FREE_SPACE` | `1G` | Free space a download never eats into on the spool's file system, which often holds the database and the cache too (`5G`, `512M`…, powers of 1024; `0` turns it off) |
| `FORGESHELF_MAX_DOWNLOADS` | `16` | Downloads filling the cache at once (1 to 1024); past them, a request for a file not cached yet waits up to 5 seconds for one to end, then answers `503` with `Retry-After` |
| `FORGESHELF_MAX_DOWNLOADS_PER_CLIENT` | `8` | Downloads one client address may have started and still running (1 to 1024); past them, its next one waits like the others, then answers `503`; the addresses of one IPv6 /64 count as one client; the address is the one `FORGESHELF_TRUSTED_PROXY` gives |
| `FORGESHELF_MAX_DOWNLOADS_PER_ORIGIN` | `4` | Downloads one origin (a forge and repository) may have running at once (1 to 1024); past them, a request for another of its files waits like the others, then answers `503`, while joining a download in flight is always possible. Higher, a release with many large files fetched cold at once (apt or pacman fetching them in parallel) waits less; lower, a repository with many hostile files holds fewer download slots |
| `FORGESHELF_PUBLIC_URL` | *(unset)* | Address clients reach the server at (`https://packages.example.org`); F-Droid indexes announce their repository address from it, and stay relative without it. With `https://`, session cookies are `Secure` even though the proxies in front speak plain HTTP; signing in over plain `http://` (directly on the web container's port) then fails |
| `FORGESHELF_SMTP_URL`, `FORGESHELF_SMTP_FROM` | *(unset)* | Email notifications: `smtp://user:pass@host:587` (STARTTLS), `smtps://…:465` or `smtp://relay:25`, and the sender (`Forgeshelf <bot@example.org>`); both or neither |
| `FORGESHELF_METRICS_TOKEN` | *(unset)* | `/metrics` then asks for it as a Bearer token (`Authorization: Bearer <token>`) and reports every shelf; without it, `/metrics` is open and reports the public shelves only. Also read from `FORGESHELF_METRICS_TOKEN_FILE`; a value of spaces only or an empty file stops the server at startup |
| `FORGESHELF_NOTIFY_ALLOWED_HOSTS` | *(empty)* | Comma-separated hosts that webhook and ntfy channels may reach although they are, or resolve to, internal addresses (loopback, private, link-local…), e.g. `hooks.lan,10.0.0.5`. Each entry is a host name or an IP address and matches that host exactly, on every port: no port, range or wildcard (the server refuses to start otherwise), subdomains are not included; case and a trailing dot do not matter, internationalised names are taken in their punycode form, and IP addresses match however they are written (`[fd00::1]`, `FD00:0::1`). Other internal destinations are refused when a channel is saved and at each delivery |
| `FORGESHELF_NOTIFY_PROXY` | *(unset)* | Proxy for webhook and ntfy deliveries (`http://user:pass@proxy:3128`). Deliveries ignore `HTTP_PROXY`/`HTTPS_PROXY`; through this proxy, destinations are checked before each delivery but resolved by the proxy, so it should refuse internal addresses itself. The proxy's host may be internal; it is not a destination channels may use |
| `FORGESHELF_FORGE_PROXY` | *(unset)* | SOCKS5 proxy for forge requests and release downloads, when forges are only reachable through one (`socks5://user:pass@proxy:1080`). Only `socks5://` is accepted: Forgeshelf resolves every destination itself, redirects included, refuses internal addresses as without a proxy, and hands the proxy the address it checked. `socks5h://` and HTTP proxies resolve names on their side, out of reach of that check, and stop the server at startup. The proxy's host may be internal; it is never accepted as a destination |
| `FORGESHELF_SIGSTORE_TUF` | on | Refresh the Sigstore trust root of the keyless upstream checks (attestations, keyless cosign) with TUF, at startup and daily, from `tuf-repo-cdn.sigstore.dev`; `0` keeps the root embedded in the build, for air-gapped instances (see [Upstream checks](reference.md#built-packages)) |
| `FORGESHELF_SIGSTORE_TUF_CACHE` | `sigstore-tuf` in the parent of `FORGESHELF_STORAGE_PATH` | TUF cache directory: verified again and used when the TUF repository cannot be reached. The default is the storage path's parent directory joined with `sigstore-tuf`: `data/sigstore-tuf` (relative to the working directory) for the default `data/cache`, `/app/data/sigstore-tuf` in the image, `/var/lib/forgeshelf/sigstore-tuf` for `/var/lib/forgeshelf/cache`. A storage path of one relative component (`cache`) or `/` gives `sigstore-tuf` in the working directory, and one at the root (`/cache`) gives `/sigstore-tuf`: set this variable then, and with `s3`, which has no cache unless it is set |
| `FORGESHELF_SOURCE_SHELVES` | on | One repository per public source at `/gh/{owner}/{repo}/{apt,rpm,fdroid}`; `0` turns them off and deletes them |
| `FORGESHELF_OIDC_ISSUER`, `_CLIENT_ID`, `_CLIENT_SECRET` | *(unset)* | Sign-in with an OpenID Connect provider (Keycloak, Authentik, Dex…); all three or none, and `FORGESHELF_PUBLIC_URL` is required. Register `${FORGESHELF_PUBLIC_URL}/api/v1/auth/oidc/callback` as redirect URI |
| `FORGESHELF_OIDC_NAME` | `SSO` | Label of the sign-in button |
| `FORGESHELF_OIDC_SCOPES` | `profile email` | Scopes besides `openid` (add `groups` where the provider needs it) |
| `FORGESHELF_OIDC_GROUPS_CLAIM` | `groups` | Claim holding the user's groups (ID token, else userinfo) |
| `FORGESHELF_OIDC_AUTO_CREATE` | off | Create an account (role `user`, no grant) at first sign-in; off: only accounts linked by an administrator may sign in |
| `FORGESHELF_OIDC_REQUIRED_GROUP` | *(unset)* | Only members of this group may sign in |
| `FORGESHELF_GITHUB_LOGIN_CLIENT_ID`, `_CLIENT_SECRET` | *(unset)* | Sign-in with GitHub through an OAuth app; both or neither, and `FORGESHELF_PUBLIC_URL` is required. Set the app's callback to `${FORGESHELF_PUBLIC_URL}/api/v1/auth/github/callback`. Separate from `FORGESHELF_GITHUB_TOKEN`, which reads releases |
| `FORGESHELF_GITHUB_LOGIN_AUTO_CREATE` | off | Create an account at first GitHub sign-in |
| `FORGESHELF_GITHUB_LOGIN_REQUIRED_GROUP` | *(unset)* | Only members of this organization (`acme`) or team (`acme/ops`) may sign in |
| `FORGESHELF_GITHUB_LOGIN_URL`, `_API_URL` | `https://github.com`, `https://api.github.com` | For GitHub Enterprise Server |
| `FORGESHELF_LDAP_URL`, `_BIND_DN`, `_BIND_PASSWORD`, `_USER_BASE` | *(unset)* | Sign-in against an LDAP directory, all four or none: `ldaps://host:636`, or `ldap://host:389` with StartTLS; a service account that searches users under the base. Directory accounts use the password form; a local account with the same name goes first |
| `FORGESHELF_LDAP_USER_FILTER` | `(&(objectClass=person)(uid={username}))` | How users are found; `{username}` is escaped. Match only attributes users cannot change themselves (`uid`, `sAMAccountName`, not a self-service `mail` or `cn`): a name matching another entry would count its failures there |
| `FORGESHELF_LDAP_SUBJECT_ATTRIBUTE`, `_USERNAME_ATTRIBUTE`, `_NAME_ATTRIBUTE`, `_EMAIL_ATTRIBUTE`, `_GROUP_ATTRIBUTE` | `entryUUID`, `uid`, `cn`, `mail`, `memberOf` | Attributes read; the subject must never change (`objectGUID` with Active Directory; binary values are kept in hexadecimal) |
| `FORGESHELF_LDAP_NAME` | `LDAP` | Name of the directory on the sign-in page |
| `FORGESHELF_LDAP_AUTO_CREATE`, `_REQUIRED_GROUP` | off, *(unset)* | Create an account at first sign-in; only members of this group (its `cn` or full DN). A daily check disables accounts gone from the directory or out of the group |
| `FORGESHELF_LDAP_INSECURE` | off | Plain `ldap://` without TLS: tests only, passwords would cross the network in clear |
| `FORGESHELF_RECIPES` | `admins` | Who writes the [recipes](reference.md#built-packages) building packages from bare binaries: `admins` (instance administrators) or `maintainers` (the maintainers of each source). Packages run as root on clients: open it only to people you trust as administrators |
| `FORGESHELF_LOCAL_LOGIN` | `all` | `admins`: only administrators sign in with a password, everyone else through the identity provider |
| `FORGESHELF_EXTERNAL_SESSION_HOURS` | `8` | Session lifetime of accounts linked to an identity provider (never longer than `JWT_TTL_HOURS`): removing someone at the provider does not reach Forgeshelf, so their session ends sooner |
| `FORGESHELF_EXTERNAL_TOKEN_MAX_DAYS` | `90` | Read and API tokens created by such accounts must expire within this many days |
| `FORGESHELF_WEB_DIR` | *(unset)* | Directory of the built web interface, served by the server itself with the same security headers as the image's Caddy (native packages: `/usr/share/forgeshelf/web`); the images leave it unset, Caddy serves the interface |
| `RUST_LOG` | `info` | Log filter (`env_logger` syntax) |

Requests to forges and release downloads ignore `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY`: a proxy resolves host names itself, out of reach of the check that keeps downloads off internal addresses. Set `FORGESHELF_FORGE_PROXY` to a `socks5://` proxy instead.

## Web container

The compose files read these for the web container (Caddy), see [install.md](install.md#4-put-tls-in-front):

| Variable | Default | Description |
|---|---|---|
| `WEB_HTTP_PORT` | `8081` | Port of the web interface, in plain HTTP |
| `WEB_BIND` | `127.0.0.1` | Host address the port is published on; the loopback for a TLS proxy on the same host. A proxy in another container cannot reach it: attach that container to the compose network and proxy to `web:$WEB_HTTP_PORT`, or set this to an address it reaches. On a host shared with untrusted users, publish no port at all (`ports: !reset []` in a `compose.override.yml` added to `COMPOSE_FILE` in `.env`, never with `-f`) and run the proxy on the compose network, see [install.md](install.md#4-put-tls-in-front) |
| `WEB_TRUSTED_PROXIES` | `private_ranges` | CIDR ranges, space-separated, whose `X-Forwarded-For` is believed: your TLS proxy. The client address is the right-most entry outside them |

## Secrets

`JWT_SECRET`, `FORGESHELF_SIGNING_KEY_PASSPHRASE`, `FORGESHELF_GITHUB_TOKEN`, the S3 credentials and `FORGESHELF_FORGE_*_TOKEN`, `FORGESHELF_OIDC_CLIENT_SECRET`, `FORGESHELF_GITHUB_LOGIN_CLIENT_SECRET` and the passwords in `DATABASE_URL` and `FORGESHELF_SMTP_URL` never appear in the logs: the configuration prints them as `***`.

Every variable can also be read from a file: `JWT_SECRET_FILE=/run/secrets/jwt` stands for `JWT_SECRET` set to the content of that file, without its trailing newline. This keeps secrets out of the environment, with Docker or Kubernetes secrets and systemd credentials (`LoadCredential=`, read from `$CREDENTIALS_DIRECTORY`). Setting both `NAME` and `NAME_FILE` is an error; an empty `NAME` next to `NAME_FILE` counts as unset.

## Signing keys

Two keys are created at the first start and stored in the database:

- an **OpenPGP** key (Ed25519) that signs the apt and rpm metadata, unless `FORGESHELF_SIGNING_KEY_FILE` provides one;
- an **RSA 3072** key with a self-signed certificate that signs the F-Droid indexes.

A shelf can sign with keys of its own instead (see [reference.md](reference.md#signing)). All are protected by `FORGESHELF_SIGNING_KEY_PASSPHRASE` when it is set. Setting the passphrase later protects the stored copies at the next start. Clients pin these keys: keep the database (or at least the `signing_keys` table) and the passphrase in your backups.

## Forges

A source lives on one forge: GitHub, or one listed in `FORGESHELF_FORGES`. Forgejo and Gitea publish no digest of release files: Forgeshelf reads their SHA-256 from the checksum files of the same release (`SHA256SUMS`, `checksums.txt`, `<file>.sha256`…), and serves only the packages listed there. Such a file is as trustworthy as the person publishing the release. A digest, read there or computed by the forge when the release was synchronized, says nothing about what another source's link serves: each source's packages are parsed from its own files, never from another source's with the same digest, so another source's release cannot change the name, version or icon a source publishes. A pool request is fetched from the shelf's own sources: first one that already verified the cached file, if any, then a file whose digest the forge computed before one a checksum file claims. Icons keep that usual order and ignore which source verified a file. Upgrading to this version parses every header again once, source by source. Give each forge a token with the least privilege it needs: read access to the repositories (on GitLab a Reporter's `read_api`, or `read_repository` for raw files), never a Maintainer's. A token reads what its holder may, and a release link of a watched project is written by any of its developers: a Maintainer's token would hand them, for instance, job artifacts restricted to maintainers (`artifacts:access: maintainer`). A forge's token is sent to its own address only (same scheme, host and port), never to another one (object storage, links, another port of the forge's host), and only for the files of the source's own repository (on GitLab, on the web or through the API: its generic packages, release permalinks and release downloads, uploads, raw repository files, job artifacts and package file downloads; on Forgejo and Gitea its release attachments and raw or media files, on the web or through the API; never another route of the project, nor a query parameter these routes do not take: only `job` for the latest artifacts of a ref, `inline` for a raw file, `ref` and `lfs` for the files API. A file elsewhere is fetched anonymously, so a private project's file at another route is not served): an asset is always fetched through the forge of its source, and a release link naming another repository or project (even on the same forge, or through a redirect) is fetched anonymously. A redirect leaving the repository never takes the token along: on GitLab the request goes on without it from there, on Forgejo and Gitea it fails. On GitLab, a link naming its project by numeric id is recognized once the project's id was read from the API (again at each synchronization), and only the source's own generic package registry is asked for sizes and digests. On Forgejo and Gitea, an attachment addressed as `/attachments/<uuid>` (the `browser_download_url` of older versions) is fetched anonymously: a private repository's asset reachable only that way does not download; its release download route (`/{owner}/{repo}/releases/download/…`) does.

Changing a forge's address or kind (`FORGESHELF_FORGE_<NAME>_URL` or `_KIND`) makes the binary cache forget which of its repositories verified each cached file: those files are downloaded again from the new address on their next request. Stop every instance sharing the database before such a change, then start them all with the new settings: an instance still using the previous address would record the files it downloads from there as verified for the new one.

GitLab release files are links: their size and SHA-256 come from the generic package registry when a link points at it, else the size from a `HEAD` request and the SHA-256 from a checksum file. GitLab has no prerelease flag: a tag with a pre-release part (`v2.0.0-rc.1`, `1.0-beta`) marks a prerelease, and upcoming releases are left out until their date. Projects in subgroups have an owner such as `group/subgroup`.

The per-repository shelves (`/gh/{owner}/{repo}`) exist for GitHub sources only; sources of other forges are served by the shelves that include them.
