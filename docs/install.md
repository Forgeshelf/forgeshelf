# Installation

Forgeshelf runs as two containers: `forgeshelf-http` (the server) and `forgeshelf-web` (the web interface, behind Caddy, which also forwards the API and the package repositories to the server). This guide sets them up with Docker Compose, behind a TLS reverse proxy.

Without containers, Forgeshelf also installs as a native package on Debian, Ubuntu, Fedora and other systemd distributions: see [Native packages](#native-packages).

## Requirements

- Docker with Compose, or Podman with `podman-compose`.
- A host name for the service, such as `packages.example.org`, and a reverse proxy that terminates TLS.
- Optional: a GitHub token. Without one, GitHub allows 60 API requests per hour, which is enough for a handful of sources. With one, it allows 5000, and private repositories become readable.

## 1. Choose a database

| File | Database | When |
|---|---|---|
| [`deploy/compose.sqlite.yml`](../deploy/compose.sqlite.yml) | SQLite, in the data volume | One server, a few hundred sources |
| [`deploy/compose.postgres.yml`](../deploy/compose.postgres.yml) | PostgreSQL 19, in its own container | Larger setups, or an existing backup routine for PostgreSQL |

Copy the file you chose, and the environment template, to the server:

```bash
mkdir -p /srv/forgeshelf && cd /srv/forgeshelf
curl -fsSLO https://raw.githubusercontent.com/Forgeshelf/forgeshelf/main/deploy/compose.sqlite.yml
curl -fsSL https://raw.githubusercontent.com/Forgeshelf/forgeshelf/main/deploy/.env.example -o .env
```

## 2. Fill in `.env`

```bash
COMPOSE_FILE="compose.sqlite.yml"                      # or compose.postgres.yml
FORGESHELF_VERSION="v0.1.0"                            # or latest
FORGESHELF_PUBLIC_URL="https://packages.example.org"   # the address clients use
JWT_SECRET="$(openssl rand -base64 48)"                # write the value, not the command
FORGESHELF_ADMIN_PASSWORD="…"                          # first start only
FORGESHELF_SIGNING_KEY_PASSPHRASE="…"                  # protects the signing keys in the database
FORGESHELF_SECRETS_KEY="$(openssl rand -base64 32)"    # encrypts notification channel settings
FORGESHELF_GITHUB_TOKEN="github_pat_…"                 # optional
POSTGRES_PASSWORD="…"                                  # compose.postgres.yml only
```

`COMPOSE_FILE` names the compose files every `docker compose` command loads, so the commands below need no `-f`: an explicit `-f` would ignore it, and any override added later. `FORGESHELF_PUBLIC_URL` matters for F-Droid: its clients download from the address the index announces. With `https://`, it also marks the session cookie `Secure`, which the server cannot tell from the plain HTTP the web container speaks. Every setting is described in [configuration.md](configuration.md).

## 3. Start

To check the images first, see [Verify a release](#verify-a-release).

```bash
docker compose up -d
docker compose logs -f http   # "Forgeshelf … listening"
```

The web interface answers in plain HTTP on `WEB_HTTP_PORT` (8081 by default), on the host's loopback only (`WEB_BIND`, `127.0.0.1` by default): your TLS proxy, on the same host, is the way in.

## 4. Put TLS in front

The reverse proxy forwards everything to the web container. It must hand over the client address it sees in `X-Forwarded-For`, replacing any value the client sent, as Caddy does by default (without `trusted_proxies`); the web container drops `Forwarded` itself:

```caddyfile
packages.example.org {
	reverse_proxy 127.0.0.1:8081
}
```

With nginx, keep the defaults that matter: `proxy_buffering` is turned off by the server for the live task stream (`X-Accel-Buffering: no`), and package files can be large, so do not cap response sizes:

```nginx
location / {
    proxy_pass http://127.0.0.1:8081;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $remote_addr;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_read_timeout 1h;
}
```

Sign-in attempts are throttled per client address, which must survive both proxies. Your proxy replaces `X-Forwarded-For` with the client address (Caddy and the nginx example above do; nginx's `$proxy_add_x_forwarded_for` would append to what the client sent, and let a client on a private address put a forged address in front of its own). The web container believes that header only from `WEB_TRUSTED_PROXIES` (CIDR ranges, space-separated; `private_ranges` by default, which covers a proxy on the host or in a container): it takes the right-most address that is not one of them, drops `Forwarded` and `X-Real-IP`, and passes the server that address alone, which the server trusts (`FORGESHELF_TRUSTED_PROXY=1` in the compose files). Keep the server reachable only through the web container, and the web container only through your proxy, which is why its port is published on the loopback. A client reaching the web container directly from a private address (the LAN, another container, or IPv6 or rootless port forwarding, which hide the real source) could otherwise choose the address it is throttled under; Docker's published ports bypass host firewalls such as ufw.

The web container (and the server itself, with `FORGESHELF_WEB_DIR`) sends `Strict-Transport-Security: max-age=31536000`: once a browser has loaded the interface over HTTPS, it refuses plain HTTP for that host name for a year. Browsers ignore the header over plain HTTP. Serve the interface over HTTPS only. If your proxy sends the header itself, set `WEB_HSTS="0"` in `.env` (`FORGESHELF_HSTS="0"` for the native packages) so that only its value is sent; do not choose a stricter one (`includeSubDomains`, `preload`) unless every subdomain serves HTTPS.

If your proxy runs on another host, set `WEB_BIND` to the address it connects to, and `WEB_TRUSTED_PROXIES` to the proxy's exact address (`192.0.2.10/32`), so that nobody else's `X-Forwarded-For` is believed.

If your proxy runs in a container of its own, it cannot reach the host's loopback, nor `172.17.0.1` or `host.docker.internal` on `WEB_HTTP_PORT` any more: attach it to the compose network and proxy to `web:$WEB_HTTP_PORT` (8081 by default), or set `WEB_BIND` to an address it reaches. That network is named after the compose project, `forgeshelf_internal` by default (`docker network ls` shows it); declare it `external: true` in the proxy's compose file. Either way, set `WEB_TRUSTED_PROXIES` to that container's address rather than leaving all private ranges.

Connections to the published port from the host itself reach the web container from the Docker bridge gateway, a private address, whether Docker's userland proxy is on or off; a TLS proxy on the host arrives from that same address. On a host shared with users you do not trust, they could therefore choose the address they are throttled under, and no `WEB_TRUSTED_PROXIES` value tells them apart from your proxy. There, run the TLS proxy on the compose network and publish no port for the web container, with a `compose.override.yml` next to the compose file:

```yaml
services:
  web:
    ports: !reset []
networks:
  internal:
    ipam:
      config:
        - subnet: "172.30.0.0/24"
          ip_range: "172.30.0.0/25"
```

Add it to `COMPOSE_FILE` in `.env` (`compose.sqlite.yml:compose.override.yml`, or with `compose.postgres.yml`), so that every `docker compose` command, upgrades included, loads it. A command with an explicit `-f` loads neither `COMPOSE_FILE` nor the override, and publishes the port again. Check that nothing is published: `docker compose port web 8081` (or your `WEB_HTTP_PORT`) must fail, and `docker compose ps` must show no `127.0.0.1:…->` or `0.0.0.0:…->` mapping for `web`; the bare `<port>/tcp` entries it lists are only exposed on the network. `!reset` needs Docker Compose 2.24.4 or later.

With podman-compose, which rejects `!reset`, use one edited copy of the compose file instead of the override: remove the `ports:` of `web`, add the `ipam` block above to the `internal` network, and name the copy alone in `COMPOSE_FILE`. Check that your podman-compose reads `COMPOSE_FILE` from `.env` (older versions do not); otherwise pass the copy with `-f` every time.

The fixed subnet lets the proxy's own compose file pin its address on that network outside the range Docker hands out (`ipv4_address: "172.30.0.200"`), so that no container of the stack can take it, and `WEB_TRUSTED_PROXIES` name it alone (`172.30.0.200/32`). Changing the subnet of an existing network means recreating it: stop the proxy, since a container still attached keeps the network alive; run `docker compose down` and `docker compose up -d`; then recreate the proxy (`docker compose up -d --force-recreate` in its own project), as a container merely started again still points to the old network. Keep its `ipv4_address` and `WEB_TRUSTED_PROXIES` inside the new subnet.

Behind a CDN or another proxy, restore the client address in your proxy first (nginx `real_ip_header` and `set_real_ip_from`, which set `$remote_addr`), otherwise all clients share the CDN's addresses. This also applies when your proxy talks to the server directly (`FORGESHELF_TRUSTED_PROXY` with the packages).

When clients themselves come from private addresses (an internal deployment), narrow `WEB_TRUSTED_PROXIES` to your proxy's address as the web container sees it: otherwise the web container takes those client addresses for proxies too, skips them, and all such clients share your proxy's throttling bucket. A proxy on the host shows up as the Docker network gateway; that is safe only while the port is published on the loopback (`WEB_BIND=127.0.0.1`): published on a LAN address, LAN clients arrive from the gateway too and could forge `X-Forwarded-For`. A proxy on the compose network shows up under its own address.

## 5. First steps

1. Sign in at `https://packages.example.org` as `admin` with `FORGESHELF_ADMIN_PASSWORD`. You can remove the password from `.env` afterwards: the account exists.
2. **Sources**: add the GitHub repositories to watch, such as `cli/cli`. The dialog suggests repositories as you type, and previews the packages of their latest release. Only packages with a SHA-256 published by GitHub are served.
3. **Repositories**: once the packages are indexed (seconds to minutes), the page shows each repository and gives the commands to install it. See [clients.md](clients.md).
4. Optional:
   - **Users**: add accounts and their permissions.
   - **Read tokens**: create tokens for private repositories.
   - **API tokens**: let CI or Ansible call the API without a password.
   - **Notifications**: announce new releases by webhook, ntfy or email.
   - **Environments**: pin a `prod` state of a repository and promote it when you choose.

## Backups

| Volume | Holds | Lost if not backed up |
|---|---|---|
| `forgeshelf-data` | SQLite database (`forgeshelf.db`) with `compose.sqlite.yml`, and the package cache | The database: sources, users, tokens, **signing keys**. The cache downloads again on its own. |
| `forgeshelf-db` | PostgreSQL data with `compose.postgres.yml` | Same as above |

The signing keys matter most. Clients pin them: the apt and rpm OpenPGP key, and the F-Droid certificate fingerprint. A new key means reconfiguring every client. Back up the database together with `FORGESHELF_SIGNING_KEY_PASSPHRASE` and `FORGESHELF_SECRETS_KEY`, kept apart from the backup files: without the latter, notification channels must have their address, topic and secret entered again (see [Notification secrets](configuration.md#notification-secrets)). For SQLite, copy the file while the server is stopped, or use `sqlite3 forgeshelf.db ".backup …"`. For PostgreSQL, use `pg_dump`.

## Upgrades

```bash
sed -i 's/^FORGESHELF_VERSION=.*/FORGESHELF_VERSION="v0.2.0"/' .env
docker compose pull
docker compose up -d
```

Database migrations run at startup, each in a transaction, SQLite included: a migration that fails leaves the schema as it was, and the server stops until the cause is fixed. Back up first.

Upgrading from 0.5.1 or earlier builds every recipe's packages again, with new maintainer scripts. Until a recipe's packages are built again, its repositories list none of them; the packages already installed stay as they are. Builds take at most 4 archives a minute (one per architecture, every format at once), the newest release of each recipe first. Before promoting environments, wait until the "build" task no longer reports "left for the next rounds", and check that no build fails (see each source's builds): promoting earlier pins a snapshot without those packages. Each round publishes a new snapshot, so the snapshots from before the upgrade are pruned sooner: a client holding older metadata may get 404 until it refreshes it.

Upgrading from 0.6.0 or earlier empties the binary cache once: which source downloaded each cached file was not recorded, so none is trusted. The janitor's first round, right after startup, deletes every file cached before the upgrade, and each file is then downloaded again from the forge on its next request (once per origin, a forge and repository, serving it). Expect that bandwidth after the upgrade, and transient `503` answers with `Retry-After` while many files are downloaded at once (see the download limits in [reference.md](reference.md#binary-cache)); clients retry. During a rolling upgrade, an older instance sharing the database neither serves cached files by origin nor forgets proofs when a forge or source changes, and it caches files without recording which source verified them: those files are evicted by the next janitor round of an upgraded instance, and downloaded again. Stop every instance sharing the database before starting the new version on any of them.

Upgrading from 0.10.0 or earlier adds a database index refusing two sources that watch one repository in different cases (`neovim/neovim` and `Neovim/Neovim` on the same forge). 0.10.0 already refused such a source when created or moved, but a database from an earlier version may hold some: the upgrade then stops at startup, and the error lists those sources (forge, `owner/repo` and id). Nothing has changed in the database: start the previous version again, delete all but one source of each repository listed (from the Sources page or with `DELETE /api/v1/sources/{id}`), then upgrade again. Stop every instance sharing the database first, so that none creates such a source during the upgrade.

Upgrading to the version that brings `FORGESHELF_SECRETS_KEY` changes nothing until the key is set. Once it is, notification channels are encrypted at startup, and an older version can no longer read them: after a downgrade, the Notifications page fails to load and no release is announced until the encrypted channels are deleted (or the backup restored). Keep a backup from before setting the key if you may go back.

## Monitoring

The server answers on port 8080 inside the compose network:

- `GET /health`: liveness, `503` when the database is down;
- `GET /ready`: readiness, `503` until the database and the cache storage answer;
- `GET /metrics`: Prometheus metrics (requests, cache, sources, tasks, publications).

The web container does not forward these. To scrape them, run Prometheus on the same network, or publish the port on the loopback interface only:

```yaml
services:
  http:
    ports:
      - "127.0.0.1:8080:8080"
```

```yaml
scrape_configs:
  - job_name: "forgeshelf"
    static_configs:
      - targets: ["127.0.0.1:8080"]
```

Without a token, `/metrics` reports the public shelves only, since shelf slugs name private shelves and watched repositories. Set `FORGESHELF_METRICS_TOKEN` to require a token and get every shelf, and give it to Prometheus:

```yaml
scrape_configs:
  - job_name: "forgeshelf"
    authorization:
      credentials_file: "/etc/prometheus/forgeshelf-metrics-token"
    static_configs:
      - targets: ["127.0.0.1:8080"]
```

## Storage on S3

Package files can live in an S3-compatible bucket (AWS, MinIO, Garage, SeaweedFS…) instead of the data volume. Set `FORGESHELF_STORAGE=s3` and the `FORGESHELF_S3_*` settings (see [configuration.md](configuration.md)). The database stays where it is.

## Native packages

Each release attaches, for amd64 (`x86_64`) and arm64 (`aarch64`):

| File | For |
|---|---|
| `forgeshelf_X.Y.Z_amd64.deb` | Debian 12 and later, Ubuntu 22.04 and later |
| `forgeshelf-X.Y.Z-1.x86_64.rpm` | Fedora, RHEL, Rocky and AlmaLinux 9 and later, openSUSE |
| `forgeshelf-X.Y.Z-linux-x86_64.tar.gz` | Any other Linux: the binary and the web interface |
| `SHA256SUMS` | Checksums of all of them |
| `SHA256SUMS.sigstore.json` | Signature of `SHA256SUMS` |

The binary is static: it does not depend on the distribution's libraries. The server serves the web interface itself (`FORGESHELF_WEB_DIR`), so there is no second service.

### Install

```bash
VERSION=0.1.0
curl -LO "https://github.com/Forgeshelf/forgeshelf/releases/download/v${VERSION}/forgeshelf_${VERSION}_amd64.deb"
sudo apt install "./forgeshelf_${VERSION}_amd64.deb"
# or: sudo dnf install "https://github.com/Forgeshelf/forgeshelf/releases/download/v${VERSION}/forgeshelf-${VERSION}-1.x86_64.rpm"
```

Check the downloaded file before installing it: see [Verify a release](#verify-a-release).

The installation:

- creates the `forgeshelf` system account;
- installs `/usr/bin/forgeshelf`, the interface in `/usr/share/forgeshelf/web`, and the `forgeshelf` systemd service, hardened (read-only system, no privileges);
- writes the configuration to `/etc/forgeshelf/forgeshelf.env` (readable by root and the service only), with a generated `JWT_SECRET` and a generated password for the first administrator, `admin`, in `FORGESHELF_ADMIN_PASSWORD` (read it there: it is never printed, so it stays out of the apt and dnf logs);
- starts the service on `127.0.0.1:8080`, with SQLite and the cache in `/var/lib/forgeshelf`.

### Configure

1. Edit `/etc/forgeshelf/forgeshelf.env`: set `FORGESHELF_PUBLIC_URL`, and the other settings you need ([configuration.md](configuration.md)). Secrets can come from files: `JWT_SECRET_FILE=…`.
2. `sudo systemctl restart forgeshelf`, and follow the logs with `journalctl -u forgeshelf -f`.
3. Put a TLS reverse proxy in front, as in [step 4](#4-put-tls-in-front), but towards `127.0.0.1:8080`: the server answers the interface, the API and the repositories on that single port. That port also serves `/metrics` and `/ready`, which the web container of the Docker install keeps internal: block them at the proxy, and scrape them on the loopback (see [Monitoring](#monitoring)). With Caddy:

   ```caddyfile
   packages.example.org {
   	respond /metrics 404
   	respond /ready 404
   	reverse_proxy 127.0.0.1:8080
   }
   ```

   With nginx, next to the `location /` of step 4:

   ```nginx
   location = /metrics { return 404; }
   location = /ready { return 404; }
   ```
4. Sign in as `admin` with the generated password (`FORGESHELF_ADMIN_PASSWORD` in the configuration), then follow the [first steps](#5-first-steps).

For PostgreSQL, set `DATABASE_URL=postgres://user:password@host/forgeshelf`.

The service is sandboxed by systemd (`systemd-analyze security forgeshelf`). Inside a container that may not create namespaces, such as an unprivileged LXC or rootless Podman container, it fails to start with `status=217/USER`; relax the sandbox there with `systemctl edit forgeshelf` (`PrivateDevices=no`, `ProtectKernelTunables=no`…).

### Upgrade and removal

Install the new package over the old one: the configuration is kept, migrations run when the service restarts. Removing the package stops the service but keeps `/var/lib/forgeshelf` and the configuration; back them up as described in [Backups](#backups) (the database is `/var/lib/forgeshelf/forgeshelf.db` with SQLite).

A Forgeshelf instance can serve its own packages: add `Forgeshelf/forgeshelf` as a source, and upgrades come with `apt upgrade` or `dnf upgrade`.

## Verify a release

Releases after 0.7.0 are attested and signed by the release workflow, with no long-lived key: each package, archive, `SHA256SUMS` and image carries a [build provenance attestation](https://docs.github.com/actions/security-for-github-actions/using-artifact-attestations), and `SHA256SUMS` and the images carry a [Sigstore](https://www.sigstore.dev/) keyless signature, whose certificate names the workflow that made it. Earlier releases have neither.

### Files

With `VERSION` set as in [Install](#install) and the [GitHub CLI](https://cli.github.com/), check a downloaded file against its attestation. `-R` alone accepts an attestation made by any workflow of the repository, from any branch; `--signer-workflow` and `--source-ref` require the release workflow, run on `main`:

```bash
gh attestation verify "forgeshelf_${VERSION}_amd64.deb" -R Forgeshelf/forgeshelf \
  --signer-workflow Forgeshelf/forgeshelf/.github/workflows/release.yml \
  --source-ref refs/heads/main
```

Or, with [cosign](https://docs.sigstore.dev/cosign/system_config/installation/) 3 or later, check the signature of `SHA256SUMS`, then the files against it:

```bash
BASE="https://github.com/Forgeshelf/forgeshelf/releases/download/v${VERSION}"
curl -LO "${BASE}/SHA256SUMS" -LO "${BASE}/SHA256SUMS.sigstore.json"
cosign verify-blob SHA256SUMS \
  --bundle SHA256SUMS.sigstore.json \
  --certificate-identity-regexp '^https://github\.com/Forgeshelf/forgeshelf/\.github/workflows/release\.yml@refs/heads/main$' \
  --certificate-oidc-issuer 'https://token.actions.githubusercontent.com'
sha256sum --check --ignore-missing SHA256SUMS
```

### Images

With `FORGESHELF_VERSION` set to the image tag from `.env` (`vX.Y.Z`, or `latest`):

```bash
gh attestation verify "oci://ghcr.io/forgeshelf/forgeshelf-http:${FORGESHELF_VERSION}" -R Forgeshelf/forgeshelf \
  --signer-workflow Forgeshelf/forgeshelf/.github/workflows/release.yml \
  --source-ref refs/heads/main
cosign verify "ghcr.io/forgeshelf/forgeshelf-http:${FORGESHELF_VERSION}" \
  --certificate-identity-regexp '^https://github\.com/Forgeshelf/forgeshelf/\.github/workflows/release\.yml@refs/heads/main$' \
  --certificate-oidc-issuer 'https://token.actions.githubusercontent.com'
```

Do the same for `forgeshelf-web`. Both check the multi-arch manifest the tag points to when they run. To be sure that what runs is what was checked, verify by digest instead (`docker buildx imagetools inspect ghcr.io/forgeshelf/forgeshelf-http:${FORGESHELF_VERSION}` shows it) and pin that digest in a compose override (`image: "ghcr.io/forgeshelf/forgeshelf-http@sha256:…"`).
