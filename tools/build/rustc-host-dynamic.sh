#!/bin/sh
# rustc wrapper for building on Alpine: whatever cargo builds for the
# builder itself (build scripts, proc macros and the crates they use) is
# linked to musl dynamically, so that bindgen in rustables' build script can
# load libclang, which musl cannot do from a statically linked program.
# cargo passes --target only to what it builds for --target, which is left
# as is, so the program stays statically linked.
for arg in "$@"; do
    case $arg in
        --target | --target=*) exec "$@" ;;
    esac
done
exec "$@" -C target-feature=-crt-static
