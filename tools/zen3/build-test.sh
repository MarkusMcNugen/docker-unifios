#!/bin/sh
# Builds and tests docker-unifios on the host it runs on: the crate-age
# policy check against crates.io and the unit tests of the Python scripts,
# then inside the pinned Rust Alpine image
# rustfmt's check, clippy with warnings as errors, the unit tests, and the
# release build for the musl target as the Dockerfile builds it, which must
# come out statically linked. Each step prints `STEP <name> ok` or
# `STEP <name> FAILED`, and the closing `RESULT rc=0` means every step
# passed. The source tarball given as $1 is unpacked into a folder of its
# own under /data, removed on every exit path.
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
failed=0
if python3 -u -I "$WORK/src/scripts/check-crate-age.py" "$WORK/src/Cargo.lock" >"$WORK/crate-age.log" 2>&1; then
    echo "STEP crate age ok: $(tail -n 1 "$WORK/crate-age.log")"
else
    echo "STEP crate age FAILED: $(tr '\n' ' ' <"$WORK/crate-age.log" | cut -c1-600)"
    failed=1
fi
if python3 -I -m unittest discover -s "$WORK/src/scripts" -p 'test_*.py' >"$WORK/python-tests.log" 2>&1; then
    echo "STEP python tests ok: $(tail -n 3 "$WORK/python-tests.log" | tr '\n' ' ')"
else
    echo "STEP python tests FAILED"
    cat "$WORK/python-tests.log"
    failed=1
fi
podman run --rm -v "$WORK/src:/src" -w /src "$IMAGE" sh -euc '
    apk add --no-cache musl-dev cmake make perl clang clang-dev linux-headers file >/dev/null
    rustup component add clippy rustfmt >/dev/null 2>&1
    install -m 0755 tools/build/rustc-host-dynamic.sh /usr/local/bin/rustc-host-dynamic
    export RUSTC_WRAPPER=/usr/local/bin/rustc-host-dynamic
    target="$(uname -m)-unknown-linux-musl"
    failed=0
    step() {
        name=$1
        shift
        if "$@"; then echo "STEP $name ok"; else echo "STEP $name FAILED"; failed=1; fi
    }
    step fmt cargo fmt --check
    step clippy cargo clippy --locked --all-targets -- -D warnings
    step test cargo test --locked
    step build cargo build --locked --release --target "$target"
    binary="target/$target/release/unifios"
    if [ -f "$binary" ]; then
        ls -l "$binary"
        linking=$(file -b "$binary")
        case $linking in
            *"static-pie linked"* | *"statically linked"*) echo "STEP static ok: $linking" ;;
            *) echo "STEP static FAILED: $linking"; failed=1 ;;
        esac
    else
        echo "STEP static FAILED: no $binary"
        failed=1
    fi
    exit "$failed"' || failed=1
echo "RESULT rc=$failed"
[ "$failed" -eq 0 ]
