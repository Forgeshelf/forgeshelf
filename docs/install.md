# Installation

Forgeshelf runs as two containers: `forgeshelf-http` (the server) and `forgeshelf-web` (the web interface, behind Caddy, which also forwards the API and the package repositories to the server). This guide sets them up with Docker Compose, behind a TLS reverse proxy.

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
FORGESHELF_VERSION="v0.1.0"                            # or latest
FORGESHELF_PUBLIC_URL="https://packages.example.org"   # the address clients use
JWT_SECRET="$(openssl rand -base64 48)"                # write the value, not the command
FORGESHELF_ADMIN_PASSWORD="…"                          # first start only
FORGESHELF_SIGNING_KEY_PASSPHRASE="…"                  # protects the signing keys in the database
FORGESHELF_GITHUB_TOKEN="github_pat_…"                 # optional
POSTGRES_PASSWORD="…"                                  # compose.postgres.yml only
```

`FORGESHELF_PUBLIC_URL` matters for F-Droid: its clients download from the address the index announces. Every setting is described in [configuration.md](configuration.md).

## 3. Start

```bash
docker compose -f compose.sqlite.yml up -d
docker compose -f compose.sqlite.yml logs -f http   # "Forgeshelf … listening"
```

The web interface answers on `WEB_HTTP_PORT` (8081 by default) in plain HTTP.

## 4. Put TLS in front

The reverse proxy forwards everything to the web container. With Caddy:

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
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_read_timeout 1h;
}
```

The server trusts the `X-Forwarded-For` header it receives from Caddy (`FORGESHELF_TRUSTED_PROXY=1` in the compose files), to throttle sign-in attempts per client. Keep the web container reachable only through your proxy.

## 5. First steps

1. Sign in at `https://packages.example.org` as `admin` with `FORGESHELF_ADMIN_PASSWORD`. You can remove the password from `.env` afterwards: the account exists.
2. **Sources**: add the GitHub repositories to watch, such as `cli/cli`. The dialog suggests repositories as you type, and previews the packages of their latest release. Only packages with a SHA-256 published by GitHub are served.
3. **Repositories**: once the packages are indexed (seconds to minutes), the page shows each repository and gives the commands to install it. See [clients.md](clients.md).
4. Optional:
   - **Users**: add accounts and their permissions.
   - **Read tokens**: create tokens for private repositories.
   - **Notifications**: announce new releases by webhook, ntfy or email.
   - **Environments**: pin a `prod` state of a repository and promote it when you choose.

## Backups

| Volume | Holds | Lost if not backed up |
|---|---|---|
| `forgeshelf-data` | SQLite database (`forgeshelf.db`) with `compose.sqlite.yml`, and the package cache | The database: sources, users, tokens, **signing keys**. The cache downloads again on its own. |
| `forgeshelf-db` | PostgreSQL data with `compose.postgres.yml` | Same as above |

The signing keys matter most. Clients pin them: the apt and rpm OpenPGP key, and the F-Droid certificate fingerprint. A new key means reconfiguring every client. Back up the database together with `FORGESHELF_SIGNING_KEY_PASSPHRASE`. For SQLite, copy the file while the server is stopped, or use `sqlite3 forgeshelf.db ".backup …"`. For PostgreSQL, use `pg_dump`.

## Upgrades

```bash
sed -i 's/^FORGESHELF_VERSION=.*/FORGESHELF_VERSION="v0.2.0"/' .env
docker compose -f compose.sqlite.yml pull
docker compose -f compose.sqlite.yml up -d
```

Database migrations run at startup. Back up first.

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

## Storage on S3

Package files can live in an S3-compatible bucket (AWS, MinIO, Garage, SeaweedFS…) instead of the data volume. Set `FORGESHELF_STORAGE=s3` and the `FORGESHELF_S3_*` settings (see [configuration.md](configuration.md)). The database stays where it is.
