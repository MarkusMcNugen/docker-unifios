# docker-unifios: a container that installs Ubiquiti's UniFi OS Server from
# Ubiquiti's own installer on its first start. The image contains only our
# static bootstrapper; no Ubiquiti code.

FROM docker.io/library/rust:1.100.0-alpine3.24@sha256:8d0e82abfdf9a38071e07cabc5afba4ddbe077631a80e4e742a760c38beadc33 AS build
ARG TARGETARCH
# The release's tag, which the start's banner names; empty in a local build.
ARG UNIFIOS_IMAGE_TAG=
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY --chmod=0755 tools/build/rustc-host-dynamic.sh /usr/local/bin/rustc-host-dynamic
COPY catalog catalog
COPY src src
RUN case "$TARGETARCH" in \
        amd64) target=x86_64-unknown-linux-musl ;; \
        arm64) target=aarch64-unknown-linux-musl ;; \
        *) echo "no build for $TARGETARCH" >&2; exit 1 ;; \
    esac \
    && apk add --no-cache musl-dev cmake make perl clang clang-dev linux-headers \
    && rustup target add "$target" \
    && RUSTC_WRAPPER=/usr/local/bin/rustc-host-dynamic cargo build --locked --release --target "$target" \
    && install -D -m 0755 "target/$target/release/unifios" /out/.unifios/unifios \
    && mkdir -p /out/.unifios/state /out/unifios

FROM scratch
COPY --from=build /out/ /
LABEL org.opencontainers.image.title="docker-unifios" \
      org.opencontainers.image.description="Installs and runs Ubiquiti's UniFi OS Server from Ubiquiti's own installer, checked against Ubiquiti's SHA-256" \
      org.opencontainers.image.licenses="GPL-3.0-only" \
      org.opencontainers.image.source="https://github.com/MarkusMcNugen/docker-unifios"
VOLUME ["/unifios"]
STOPSIGNAL SIGRTMIN+3
ENTRYPOINT ["/.unifios/unifios", "boot"]
