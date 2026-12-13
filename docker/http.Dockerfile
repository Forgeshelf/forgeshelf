# syntax=docker/dockerfile:1.29

# Same compiler as the devbox toolchain.
FROM docker.io/library/rust:1.100-slim-trixie AS builder

WORKDIR /build

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

# Fewer parallel jobs on small build machines (the release build links
# with LTO): `--build-arg CARGO_BUILD_JOBS=2`. Cargo refuses an empty value:
# `default` is one job per CPU.
ARG CARGO_BUILD_JOBS=default
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    cargo build --release --locked -p shelf-http \
    && cp /build/target/release/forgeshelf /build/forgeshelf

FROM docker.io/library/debian:trixie-slim AS runtime

# ca-certificates: HTTPS to the forges. curl: healthcheck.
RUN apt-get update \
    && apt-get install --yes --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 10001 forgeshelf \
    && useradd --system --uid 10001 --gid forgeshelf --home-dir /app --shell /usr/sbin/nologin forgeshelf \
    && mkdir -p /app/data \
    && chown -R forgeshelf:forgeshelf /app

WORKDIR /app
COPY --from=builder --chown=forgeshelf:forgeshelf /build/forgeshelf /app/forgeshelf

USER forgeshelf
VOLUME ["/app/data"]

# The dev default 127.0.0.1 would refuse connections from other containers.
ENV BIND_ADDR=0.0.0.0:8080 \
    DATABASE_URL=sqlite:///app/data/forgeshelf.db?mode=rwc \
    FORGESHELF_STORAGE_PATH=/app/data/cache \
    RUST_LOG=info

EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=3s --start-period=15s --retries=3 \
    CMD curl --silent --fail http://127.0.0.1:8080/health >/dev/null || exit 1

ENTRYPOINT ["/app/forgeshelf"]
