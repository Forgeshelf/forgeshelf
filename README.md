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

## Frontend commands

```bash
bun install
bun run --filter @forgeshelf/web dev   # http://localhost:5173, proxies the backend on :8080
bun run type-check
bun run test:unit
bun run build
```

## License

[MPL-2.0](LICENSE)
