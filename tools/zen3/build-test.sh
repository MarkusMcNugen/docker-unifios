#!/bin/sh
# Builds and tests docker-unifios inside the pinned Rust Alpine image on the
# host it runs on: rustfmt's check, clippy with warnings as errors, the unit
# tests, and the release build for the musl target as the Dockerfile builds
# it, which must come out statically linked. The source tarball given as $1
# is unpacked into a folder of its own under /data, removed on every exit
# path.
#
# usage: sh build-test.sh SOURCE.tar.gz
set -u
TARBALL=${1:?usage: sh build-test.sh SOURCE.tar.gz}
WORK=/data/unifios-build-$$
IMAGE=docker.io/library/rust:1.100.0-alpine3.24@sha256:8d0e82abfdf9a38071e07cabc5afba4ddbe077631a80e4e742a760c38beadc33

cleanup() {
    podman unshare rm -rf "/data/unifios-build-$$" 2>/dev/null
    rm -rf "/data/unifios-build-$$" 2>/dev/null
    echo "cleanup done"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

mkdir -p "$WORK/src" && tar -xzf "$TARBALL" -C "$WORK/src" || exit 1
echo "source $(sha256sum "$TARBALL")"
podman run --rm -v "$WORK/src:/src" -w /src "$IMAGE" sh -euc '
    apk add --no-cache musl-dev cmake make perl clang clang-dev linux-headers file >/dev/null
    rustup component add clippy rustfmt >/dev/null 2>&1
    install -m 0755 tools/build/rustc-host-dynamic.sh /usr/local/bin/rustc-host-dynamic
    export RUSTC_WRAPPER=/usr/local/bin/rustc-host-dynamic
    target="$(uname -m)-unknown-linux-musl"
    cargo fmt --check && echo "STEP fmt ok"
    cargo clippy --locked --all-targets -- -D warnings && echo "STEP clippy ok"
    cargo test --locked && echo "STEP test ok"
    cargo build --locked --release --target "$target" && echo "STEP build ok"
    ls -l "target/$target/release/unifios"
    linking=$(file -b "target/$target/release/unifios")
    case $linking in
        *"static-pie linked"* | *"statically linked"*) echo "STEP static ok: $linking" ;;
        *) echo "STEP static FAILED: $linking"; exit 1 ;;
    esac'
echo "RESULT rc=$?"
