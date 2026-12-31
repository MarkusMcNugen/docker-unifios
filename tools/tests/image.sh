#!/bin/sh
# Builds the docker-unifios image of SOURCE.tar.gz as TAG, unless the engine
# already has TAG, and prints its size. The image's
# docker-unifios.source.sha256 label is SOURCE.tar.gz's SHA-256; a TAG with
# another label fails.
#
# usage: sh image.sh SOURCE.tar.gz TAG
# ENGINE is podman (default) or docker; WORK_BASE is the folder the source is
# unpacked in (default /data).
set -eu
TARBALL=${1:?usage: sh image.sh SOURCE.tar.gz TAG}
TAG=${2:?usage: sh image.sh SOURCE.tar.gz TAG}
ENGINE=${ENGINE:-podman}
LABEL=docker-unifios.source.sha256
SUM=$(sha256sum <"$TARBALL" | cut -c 1-64)

if ! "$ENGINE" image inspect "$TAG" >/dev/null 2>&1; then
    SOURCE=$(mktemp -d "${WORK_BASE:-/data}/unifios-image-XXXXXX")
    trap 'rm -rf "$SOURCE"' EXIT
    tar -xzf "$TARBALL" -C "$SOURCE"
    if [ "$ENGINE" = podman ]; then set -- --format docker; else set --; fi
    "$ENGINE" build "$@" -q --label "$LABEL=$SUM" -t "$TAG" "$SOURCE" >/dev/null
fi

built=$("$ENGINE" image inspect -f "{{index .Config.Labels \"$LABEL\"}}" "$TAG")
if [ "$built" != "$SUM" ]; then
    echo "$TAG is not built from $TARBALL: its $LABEL label is '$built', and the source's SHA-256 is $SUM" >&2
    exit 1
fi
echo "$("$ENGINE" image inspect -f '{{.Size}}' "$TAG") bytes"
