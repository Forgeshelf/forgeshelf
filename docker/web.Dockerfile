# syntax=docker/dockerfile:1.29

FROM docker.io/oven/bun:1.5-slim AS builder

WORKDIR /build

COPY package.json bun.lock ./
COPY packages/forgeshelf-client/package.json packages/forgeshelf-client/package.json
COPY packages/forgeshelf-web/package.json packages/forgeshelf-web/package.json
COPY packages/forgeshelf-e2e/package.json packages/forgeshelf-e2e/package.json

RUN --mount=type=cache,target=/root/.bun/install/cache \
    bun install --frozen-lockfile

COPY packages/forgeshelf-client ./packages/forgeshelf-client
COPY packages/forgeshelf-web ./packages/forgeshelf-web
# The recipe catalog, built into the interface.
COPY recipes ./recipes

ARG VITE_API_BASE_URL=""
ENV VITE_API_BASE_URL=$VITE_API_BASE_URL

# The client is source-only (main -> src/index.ts): only the web app builds.
RUN bun run --filter '@forgeshelf/web' build

FROM docker.io/library/caddy:2.11-alpine AS runtime

# Real user (not just a numeric UID) so $HOME resolves: Caddy touches XDG
# dirs even with admin and persist_config disabled.
RUN addgroup -S -g 10001 forgeshelf \
    && adduser -S -D -u 10001 -G forgeshelf -h /var/lib/caddy -s /sbin/nologin forgeshelf \
    && mkdir -p /var/lib/caddy /config \
    && chown -R forgeshelf:forgeshelf /var/lib/caddy /config

COPY --from=builder --chown=forgeshelf:forgeshelf /build/packages/forgeshelf-web/dist /srv
COPY --chown=forgeshelf:forgeshelf docker/Caddyfile /etc/caddy/Caddyfile

ENV WEB_HTTP_PORT=8081 \
    API_HOST=http \
    API_PORT=8080 \
    TRUSTED_PROXIES=private_ranges \
    XDG_DATA_HOME=/var/lib/caddy \
    XDG_CONFIG_HOME=/config
EXPOSE 8081

USER forgeshelf

HEALTHCHECK --interval=30s --timeout=3s --start-period=10s --retries=3 \
    CMD wget --quiet --spider "http://127.0.0.1:${WEB_HTTP_PORT}/healthz" || exit 1
