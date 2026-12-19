# syntax=docker/dockerfile:1.29

# Native packages: a static binary (musl) and the built web interface,
# packed for any Linux distribution. `task package:build` writes the result
# to dist/packages; the architecture is the one of the build machine.

FROM docker.io/oven/bun:1.4-slim AS web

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

RUN bun run --filter '@forgeshelf/web' build

# Alpine builds for musl natively: the binary is static and runs on any
# distribution, whatever its glibc. Same compiler as the devbox toolchain.
FROM docker.io/library/rust:1.100-alpine AS builder

RUN apk add --no-cache musl-dev binutils

WORKDIR /build

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

ARG CARGO_BUILD_JOBS=default
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    cargo build --release --locked -p shelf-http \
    && cp /build/target/release/forgeshelf /build/forgeshelf \
    # Refuse a binary that needs shared libraries: it would not run everywhere.
    && ! readelf --dynamic /build/forgeshelf | grep -q NEEDED

FROM docker.io/goreleaser/nfpm:v2.49.2 AS nfpm

# A tarball for any distribution (the binary and the interface, to run with
# FORGESHELF_WEB_DIR pointing to web/), and Debian and RPM packages with a
# systemd service (packaging/).
FROM docker.io/library/alpine:3.25 AS archive

RUN apk add --no-cache tar
COPY --from=nfpm /usr/bin/nfpm /usr/local/bin/nfpm

ARG VERSION
WORKDIR /pack

COPY --from=builder /build/forgeshelf forgeshelf/forgeshelf
COPY --from=web /build/packages/forgeshelf-web/dist forgeshelf/web
COPY LICENSE README.md forgeshelf/
COPY packaging packaging

RUN test -n "$VERSION" \
    && mkdir /out \
    && tar -czf "/out/forgeshelf-${VERSION}-linux-$(uname -m).tar.gz" --owner=0 --group=0 forgeshelf \
    && case "$(uname -m)" in x86_64) ARCH=amd64 ;; aarch64) ARCH=arm64 ;; *) exit 1 ;; esac \
    && export ARCH VERSION \
    && nfpm package --config packaging/nfpm.yaml --packager deb --target /out/ \
    && nfpm package --config packaging/nfpm.yaml --packager rpm --target /out/

FROM scratch AS packages

COPY --from=archive /out/ /
