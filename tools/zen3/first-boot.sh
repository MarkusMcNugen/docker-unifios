#!/bin/sh
# First-boot test of the docker-unifios image under rootless podman: build
# the image, start it with NET_ADMIN, NET_RAW and appdata at /unifios, its
# cgroup tree as CGROUP_MODE below sets up, wait for the unpack and for
# systemd, then check
# UniFi OS's health, its listening sockets and systemd's bounding set, a
# restart that must not unpack again, and a recreate that must reuse the
# cached installer. Prints PASS, FAIL and INFO lines; the container, the
# image and the work folder are removed on every exit path. A wait that
# passes its bound is a FAIL: 1800 s for the first unpack, 900 s for systemd.
#
# usage: sh first-boot.sh SOURCE.tar.gz [UOS_VERSION]
set -u
TARBALL=${1:?usage: sh first-boot.sh SOURCE.tar.gz [UOS_VERSION]}
VERSION=${2:-latest}
WORK=/data/unifios-boot-$$
NAME=unifios-boot-$$
TAG=localhost/unifios:boot-$$
FAILED=0

cleanup() {
    podman rm -f "$NAME" >/dev/null 2>&1
    podman rmi -f "$TAG" >/dev/null 2>&1
    podman unshare rm -rf "/data/unifios-boot-$$" 2>/dev/null
    rm -rf "/data/unifios-boot-$$" 2>/dev/null
    echo "cleanup done"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

result() {
    [ "$1" = PASS ] || FAILED=$((FAILED + 1))
    printf '%s %s: %s\n' "$1" "$2" "$3"
}

# wait_log PATTERN SECONDS: waits for a line in the container's log.
wait_log() {
    waited=0
    while [ "$waited" -lt "$2" ]; do
        podman logs "$NAME" 2>&1 | grep -q -E "$1" && return 0
        [ "$(podman inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null)" = true ] || return 1
        sleep 10
        waited=$((waited + 10))
    done
    return 1
}

# CGROUP_MODE podman (the default) lets podman give systemd a writable cgroup
# tree, as Ubiquiti's own launcher does; rootless podman cannot remount one.
# CGROUP_MODE docker starts it as Docker does, for rootful engines.
start() {
    case ${CGROUP_MODE:-podman} in
        podman) set -- --systemd=always ;;
        docker) set -- --cgroupns=private --cap-add SYS_ADMIN --tmpfs /run:exec --tmpfs /run/lock --tmpfs /tmp:exec ;;
        *) echo "CGROUP_MODE is podman or docker" >&2; return 1 ;;
    esac
    podman run -d --name "$NAME" --hostname unifios-test "$@" --cap-add NET_ADMIN --cap-add NET_RAW \
        -v "$WORK/appdata:/unifios" -e UOS_VERSION="$VERSION" "$TAG" >/dev/null
}

mkdir -p "$WORK/src" "$WORK/appdata" && tar -xzf "$TARBALL" -C "$WORK/src" || exit 1
echo "INFO source $(sha256sum "$TARBALL")"
if podman build --format docker -q -t "$TAG" "$WORK/src" >/dev/null 2>"$WORK/build.err"; then
    result PASS "image builds" "$(podman image inspect -f '{{.Size}}' "$TAG") bytes"
else
    result FAIL "image builds" "$(tail -n 5 "$WORK/build.err" | tr '\n' ' ')"
    exit 1
fi

start || { result FAIL "container starts" "podman run failed"; exit 1; }
if wait_log 'starting UniFi OS Server' 1800; then
    result PASS "first start downloads, checks and unpacks" "$(podman logs "$NAME" 2>&1 | grep -E 'unpacked:' | tail -n 1)"
else
    result FAIL "first start downloads, checks and unpacks" "$(podman logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
    exit 1
fi
podman logs "$NAME" 2>&1 | grep -E '^unifios:' | sed 's/^/INFO /'

state=""
waited=0
while [ "$waited" -lt 900 ]; do
    state=$(podman exec "$NAME" systemctl is-system-running 2>/dev/null)
    case $state in running | degraded) break ;; esac
    sleep 10
    waited=$((waited + 10))
done
case $state in
    running | degraded) result PASS "systemd reaches a final state" "$state after about $waited s" ;;
    *) result FAIL "systemd reaches a final state" "'$state' after $waited s" ;;
esac
echo "INFO failed units: $(podman exec "$NAME" systemctl --failed --no-legend --plain 2>/dev/null | awk '{print $1}' | tr '\n' ' ')"
capbnd=$(podman exec "$NAME" awk '/^CapBnd/ {print $2}' /proc/1/status 2>/dev/null)
if [ -n "$capbnd" ] && [ $(((0x$capbnd >> 21) & 1)) -eq 0 ]; then
    result PASS "systemd runs without SYS_ADMIN" "CapBnd $capbnd"
else
    result FAIL "systemd runs without SYS_ADMIN" "CapBnd ${capbnd:-unreadable}"
fi
ping=""
waited=0
while [ "$waited" -lt 600 ]; do
    ping=$(podman exec "$NAME" curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1/api/ping 2>/dev/null)
    case $ping in 2??) break ;; esac
    sleep 15
    waited=$((waited + 15))
done
# Ubiquiti's own health check is curl --fail, which takes any 2xx answer.
case $ping in
    2??) result PASS "UniFi OS answers /api/ping" "HTTP $ping after about $waited s more" ;;
    *) result FAIL "UniFi OS answers /api/ping" "HTTP ${ping:-none}" ;;
esac
echo "INFO listening sockets:"
podman exec "$NAME" ss -H -ltnup 2>/dev/null | awk '{print "INFO   " $1, $5, $7}' | sort -u

podman restart -t 120 "$NAME" >/dev/null 2>&1
if wait_log 'is already unpacked' 300; then result PASS "a restart does not unpack again" "marker kept"; else result FAIL "a restart does not unpack again" "no 'already unpacked' line"; fi

podman rm -f "$NAME" >/dev/null 2>&1
start || { result FAIL "recreated container starts" "podman run failed"; exit 1; }
if wait_log 'starting UniFi OS Server' 1800 && podman logs "$NAME" 2>&1 | grep -q 'using the cached installer'; then
    result PASS "a recreated container reuses the cached installer" "$(podman logs "$NAME" 2>&1 | grep -E 'unpacked:' | tail -n 1)"
else
    result FAIL "a recreated container reuses the cached installer" "$(podman logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi
echo "RESULT $FAILED failed"
[ "$FAILED" -eq 0 ]
