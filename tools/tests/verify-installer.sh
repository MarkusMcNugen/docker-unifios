#!/bin/sh
# Builds docker-unifios in the pinned Rust Alpine image and runs
# `unifios verify` against a real UniFi OS Server installer: the appended
# ZIP, every entry's CRC-32 and every image blob's SHA-256. The installer is
# downloaded from Ubiquiti and checked against the .sha256sum Ubiquiti
# publishes beside it before it is used. Everything lives in a folder of its
# own under /data, removed on every exit path.
#
# usage: sh verify-installer.sh SOURCE.tar.gz INSTALLER_URL
set -u
TARBALL=${1:?usage: sh verify-installer.sh SOURCE.tar.gz INSTALLER_URL}
URL=${2:?usage: sh verify-installer.sh SOURCE.tar.gz INSTALLER_URL}
WORK=/data/unifios-verify-$$
IMAGE=docker.io/library/rust:1.100.0-alpine3.24@sha256:8d0e82abfdf9a38071e07cabc5afba4ddbe077631a80e4e742a760c38beadc33

cleanup() {
    podman unshare rm -rf "/data/unifios-verify-$$" 2>/dev/null
    rm -rf "/data/unifios-verify-$$" 2>/dev/null
    echo "cleanup done"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

mkdir -p "$WORK/src" "$WORK/in" && tar -xzf "$TARBALL" -C "$WORK/src" || exit 1
echo "source $(sha256sum "$TARBALL")"
expected=$(curl -fsS --max-time 60 "$URL.sha256sum" | awk '{print $1}')
echo "Ubiquiti's SHA-256: $expected"
curl -fsSL --retry 3 -o "$WORK/in/installer" "$URL" || { echo "RESULT download failed"; exit 1; }
actual=$(sha256sum "$WORK/in/installer" | awk '{print $1}')
[ -n "$expected" ] && [ "$actual" = "$expected" ] || { echo "RESULT checksum mismatch: $actual"; exit 1; }
echo "STEP installer verified $(stat -c %s "$WORK/in/installer") bytes"
podman run --rm -v "$WORK/src:/src" -v "$WORK/in:/in:ro" -w /src "$IMAGE" sh -euc '
    apk add --no-cache musl-dev cmake make perl clang >/dev/null
    cargo build --locked --release 2>&1 | tail -n 2
    echo "STEP build ok"
    mkdir -p /tmp/blobs
    ./target/release/unifios verify /in/installer /tmp/blobs
    echo "STEP verify ok"'
echo "RESULT rc=$?"
