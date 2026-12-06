#!/bin/sh
# First-boot test of the docker-unifios image: build the image, start it on
# a test network of its own with NET_ADMIN, NET_RAW and appdata at
# /unifios, its cgroup tree as CGROUP_MODE below sets up, wait for the
# unpack and for systemd, then check systemd's bounding set, that Debian's
# daily apt timers are masked, that only sudo and D-Bus's helper keep
# setuid or setgid bits while UniFi Network's account can still use sudo,
# the install's machine ID, UniFi OS's health and its listening sockets,
# that from another container every listening tcp port the firewall allows
# answers and every other one is dropped, a restart that must not unpack
# again, a recreate that must reuse the cached installer and keep the
# machine ID and the journal's earlier boots, a marker naming another build
# that must clean the root, a tampered cached installer that must be
# refused and fetched again, a recreate with the older UOS_VERSION 6.0.21
# that must be refused before anything changes, and one with
# UNIFIOS_ALLOW_DOWNGRADE=true that must install it and keep the machine ID.
# Prints PASS, FAIL and INFO lines; the container, the test network, the
# image and the work folder are removed on every exit path.
# A wait that passes its bound is a FAIL: 1800 s for an unpack, 900 s for
# systemd.
#
# usage: sh first-boot.sh SOURCE.tar.gz [UOS_VERSION]
# ENGINE is podman (default) or docker; WORK_BASE is the folder the work
# folder is made in (default /data). CGROUP_MODE podman (default) lets podman
# give systemd a writable cgroup tree, as Ubiquiti's own launcher does, since
# rootless podman cannot remount one, and maps a folder to /var/log/journal,
# where podman's systemd mode otherwise mounts a tmpfs; CGROUP_MODE docker
# starts the container as the Unraid template does: Docker's private cgroup
# namespace with SYS_ADMIN for the bootstrapper, and tmpfs for /run and
# /tmp.
set -u
TARBALL=${1:?usage: sh first-boot.sh SOURCE.tar.gz [UOS_VERSION]}
VERSION=${2:-latest}
ENGINE=${ENGINE:-podman}
WORK_BASE=${WORK_BASE:-/data}
WORK=$WORK_BASE/unifios-boot-$$
NAME=unifios-boot-$$
TAG=localhost/unifios:boot-$$
NET=unifios-net-$$
PROBE=docker.io/library/alpine:3.24@sha256:f59abe656b692d901e184be3445e084786602108599d2a51d229c0f5a48c71bf
FAILED=0

case $ENGINE in podman | docker) ;; *) echo "ENGINE is podman or docker" >&2; exit 2 ;; esac
[ -d "$WORK_BASE" ] || { echo "WORK_BASE $WORK_BASE is not a folder" >&2; exit 2; }

cleanup() {
    "$ENGINE" rm -f "$NAME" >/dev/null 2>&1
    "$ENGINE" network rm "$NET" >/dev/null 2>&1
    "$ENGINE" rmi -f "$TAG" >/dev/null 2>&1
    [ "$ENGINE" = podman ] && podman unshare rm -rf "$WORK_BASE/unifios-boot-$$" 2>/dev/null
    rm -rf "$WORK_BASE/unifios-boot-$$" 2>/dev/null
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
        "$ENGINE" logs "$NAME" 2>&1 | grep -q -E "$1" && return 0
        [ "$("$ENGINE" inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null)" = true ] || return 1
        sleep 10
        waited=$((waited + 10))
    done
    return 1
}

# wait_systemd SECONDS: waits for systemd to reach running or degraded,
# leaving its last answer in $state and the seconds waited in $waited.
wait_systemd() {
    state=""
    waited=0
    while [ "$waited" -lt "$1" ]; do
        state=$("$ENGINE" exec "$NAME" systemctl is-system-running 2>/dev/null)
        case $state in running | degraded) return 0 ;; esac
        sleep 10
        waited=$((waited + 10))
    done
    return 1
}

# machine_id: prints the container's /etc/machine-id.
machine_id() {
    "$ENGINE" exec "$NAME" cat /etc/machine-id 2>/dev/null
}

start() {
    case ${CGROUP_MODE:-podman} in
        podman) set -- --systemd=always -v "$WORK/journal:/var/log/journal" ;;
        docker) set -- --cgroupns=private --cap-add SYS_ADMIN --tmpfs /run:exec --tmpfs /run/lock --tmpfs /tmp:exec ;;
        *) echo "CGROUP_MODE is podman or docker" >&2; return 1 ;;
    esac
    "$ENGINE" run -d --name "$NAME" --hostname unifios-test --network "$NET" "$@" --cap-add NET_ADMIN --cap-add NET_RAW \
        -v "$WORK/appdata:/unifios" -e UOS_VERSION="$VERSION" \
        -e UNIFIOS_ALLOW_DOWNGRADE="${ALLOW_DOWNGRADE:-}" "$TAG" >/dev/null
}

# probe ADDRESS PORT: whether a container on the test network opens tcp PORT.
probe() {
    "$ENGINE" run --rm --network "$NET" "$PROBE" nc -z -w 5 "$1" "$2" >/dev/null 2>&1
}

mkdir -p "$WORK/src" "$WORK/appdata" "$WORK/journal" && tar -xzf "$TARBALL" -C "$WORK/src" || exit 1
echo "INFO source $(sha256sum "$TARBALL")"
if [ "$ENGINE" = podman ]; then set -- --format docker; else set --; fi
if "$ENGINE" build "$@" -q -t "$TAG" "$WORK/src" >/dev/null 2>"$WORK/build.err"; then
    result PASS "image builds" "$("$ENGINE" image inspect -f '{{.Size}}' "$TAG") bytes"
else
    result FAIL "image builds" "$(tail -n 5 "$WORK/build.err" | tr '\n' ' ')"
    exit 1
fi

"$ENGINE" network create "$NET" >/dev/null || { result FAIL "test network is created" "$ENGINE network create failed"; exit 1; }
"$ENGINE" pull -q "$PROBE" >/dev/null || { result FAIL "probe image is pulled" "$ENGINE pull failed"; exit 1; }
start || { result FAIL "container starts" "$ENGINE run failed"; exit 1; }
if wait_log 'starting UniFi OS Server' 1800; then
    result PASS "first start downloads, checks and unpacks" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'unpacked:' | tail -n 1)"
else
    result FAIL "first start downloads, checks and unpacks" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
    exit 1
fi
"$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | grep -v 'downloaded ' | sed 's/^/INFO /'

if wait_systemd 900; then
    result PASS "systemd reaches a final state" "$state after about $waited s"
else
    result FAIL "systemd reaches a final state" "'$state' after $waited s"
fi
echo "INFO failed units: $("$ENGINE" exec "$NAME" systemctl --failed --no-legend --plain 2>/dev/null | awk '{print $1}' | tr '\n' ' ')"
# An awk program run inside the container; its $2 is awk's field.
# shellcheck disable=SC2016
capbnd=$("$ENGINE" exec "$NAME" awk '/^CapBnd/ {print $2}' /proc/1/status 2>/dev/null)
if [ -n "$capbnd" ] && [ $(((0x$capbnd >> 21) & 1)) -eq 0 ]; then
    result PASS "systemd runs without SYS_ADMIN" "CapBnd $capbnd"
else
    result FAIL "systemd runs without SYS_ADMIN" "CapBnd ${capbnd:-unreadable}"
fi
masked=$("$ENGINE" exec "$NAME" systemctl is-enabled apt-daily.timer apt-daily-upgrade.timer 2>/dev/null | tr '\n' ' ')
case $masked in
    "masked masked ") result PASS "Debian's daily apt timers are masked" "$masked" ;;
    *) result FAIL "Debian's daily apt timers are masked" "${masked:-no answer}" ;;
esac
setid=$("$ENGINE" exec "$NAME" find / -xdev -type f -perm /6000 2>/dev/null | sort | tr '\n' ' ')
case $setid in
    "/usr/bin/sudo /usr/lib/dbus-1.0/dbus-daemon-launch-helper ")
        result PASS "only sudo and D-Bus's helper keep setuid or setgid bits" "$setid" ;;
    *) result FAIL "only sudo and D-Bus's helper keep setuid or setgid bits" "${setid:-no answer}" ;;
esac
if "$ENGINE" exec "$NAME" runuser -u unifi -- sudo -n /usr/bin/test -d / >/dev/null 2>&1; then
    result PASS "UniFi Network's account still runs its sudo rules" "sudo -n /usr/bin/test as unifi"
else
    result FAIL "UniFi Network's account still runs its sudo rules" "sudo -n /usr/bin/test as unifi was refused"
fi
first_id=$(machine_id)
if printf '%s\n' "$first_id" | grep -q -E '^[0-9a-f]{32}$'; then
    result PASS "the install has a machine ID" "$first_id"
else
    result FAIL "the install has a machine ID" "'$first_id'"
fi
ping=""
waited=0
while [ "$waited" -lt 600 ]; do
    ping=$("$ENGINE" exec "$NAME" curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1/api/ping 2>/dev/null)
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
"$ENGINE" exec "$NAME" ss -H -ltnup 2>/dev/null | awk '{print "INFO   " $1, $5}' | sort -u
firewall=$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios: firewall: ' | tail -n 1)
if [ -n "$firewall" ]; then
    result PASS "the bootstrapper writes the firewall" "${firewall#unifios: }"
else
    result FAIL "the bootstrapper writes the firewall" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'firewall' | tail -n 1)"
fi
allowed_tcp=$(printf '%s\n' "$firewall" | sed -n 's/.*inbound tcp \(.*\) and udp .*/\1/p' | tr -d ',')
address=$("$ENGINE" inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$NAME")
listening=$("$ENGINE" exec "$NAME" ss -H -ltn 2>/dev/null | awk '{print $4}' \
    | grep -v -E '^(127\.|\[::1\]|\[::ffff:127\.)' | sed 's/.*://' | sort -un)
reached="" dropped="" wrong=""
for port in $listening; do
    case " $allowed_tcp " in
        *" $port "*)
            if probe "$address" "$port"; then reached="$reached $port"; else wrong="$wrong $port:no-answer"; fi ;;
        *)
            if probe "$address" "$port"; then wrong="$wrong $port:answered"; else dropped="$dropped $port"; fi ;;
    esac
done
if [ -n "$reached" ] && [ -n "$dropped" ] && [ -z "$wrong" ]; then
    result PASS "from another container, allowed ports answer and the rest are dropped" "answer:$reached; dropped:$dropped"
else
    result FAIL "from another container, allowed ports answer and the rest are dropped" "answer:${reached:- none}; dropped:${dropped:- none}; wrong:${wrong:- none}"
fi

"$ENGINE" restart -t 120 "$NAME" >/dev/null 2>&1
if wait_log 'is already unpacked' 300; then result PASS "a restart does not unpack again" "marker kept"; else result FAIL "a restart does not unpack again" "no 'already unpacked' line"; fi

"$ENGINE" rm -f "$NAME" >/dev/null 2>&1
start || { result FAIL "recreated container starts" "$ENGINE run failed"; exit 1; }
if wait_log 'starting UniFi OS Server' 1800 && "$ENGINE" logs "$NAME" 2>&1 | grep -q 'using the cached installer'; then
    result PASS "a recreated container reuses the cached installer" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'unpacked:' | tail -n 1)"
else
    result FAIL "a recreated container reuses the cached installer" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi
wait_systemd 900 || result FAIL "systemd reaches a final state after a recreate" "'$state' after $waited s"
boots=$("$ENGINE" exec "$NAME" journalctl --list-boots --no-pager 2>/dev/null | grep -c -E '[0-9a-f]{32}')
boots=${boots:-0}
if [ "$boots" -ge 3 ]; then
    result PASS "the persistent journal keeps the boots before a recreate" "$boots boots listed"
else
    result FAIL "the persistent journal keeps the boots before a recreate" "$boots boots listed, 3 expected"
fi
if [ -n "$first_id" ] && [ "$(machine_id)" = "$first_id" ]; then
    result PASS "a recreate keeps the machine ID" "$first_id"
else
    result FAIL "a recreate keeps the machine ID" "'$(machine_id)' after '$first_id'"
fi
# as_owner COMMAND: runs a host command on files the container's root owns,
# which under rootless podman belong to a mapped user.
as_owner() {
    if [ "$ENGINE" = podman ]; then podman unshare "$@"; else "$@"; fi
}

"$ENGINE" exec "$NAME" sed -i 's/"sha256": "[0-9a-f]*"/"sha256": "0000"/' /.unifios/state/installed.json
"$ENGINE" restart -t 120 "$NAME" >/dev/null 2>&1
if wait_log 'removing the previous unpack' 300 && wait_log 'starting UniFi OS Server' 1800; then
    result PASS "a marker naming another build cleans the root and unpacks again" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'unpacked:' | tail -n 1)"
else
    result FAIL "a marker naming another build cleans the root and unpacks again" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi

"$ENGINE" rm -f "$NAME" >/dev/null 2>&1
cached=$(as_owner sh -c "ls $WORK/appdata/cache/installers/unifi-os-server-*" 2>/dev/null | head -n 1)
as_owner sh -c "printf 'tampered' | dd of='$cached' bs=1 seek=4096 conv=notrunc 2>/dev/null"
start || { result FAIL "container starts after tampering" "$ENGINE run failed"; exit 1; }
if wait_log 'starting UniFi OS Server' 1800 && "$ENGINE" logs "$NAME" 2>&1 | grep -q 'does not match; downloading it again'; then
    result PASS "a tampered cached installer is refused and downloaded again" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'installer verified' | tail -n 1)"
else
    result FAIL "a tampered cached installer is refused and downloaded again" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi

"$ENGINE" rm -f "$NAME" >/dev/null 2>&1
VERSION=6.0.21
start || { result FAIL "container starts with an older version" "$ENGINE run failed"; exit 1; }
waited=0
while [ "$waited" -lt 300 ] && [ "$("$ENGINE" inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null)" = true ]; do
    sleep 5
    waited=$((waited + 5))
done
refusal=$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'UNIFIOS_ALLOW_DOWNGRADE=true' | tail -n 1)
last_run=$(as_owner cat "$WORK/appdata/last-run.json" 2>/dev/null | tr -d ' \n')
if [ -n "$refusal" ] && ! "$ENGINE" logs "$NAME" 2>&1 | grep -q 'removing the previous unpack' \
    && [ -n "$last_run" ] && ! printf '%s' "$last_run" | grep -q '6.0.21'; then
    result PASS "an older build on newer data is refused before anything changes" "$last_run kept; ${refusal#unifios: }"
else
    result FAIL "an older build on newer data is refused before anything changes" "last-run '$last_run'; $("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi

"$ENGINE" rm -f "$NAME" >/dev/null 2>&1
ALLOW_DOWNGRADE=true
start || { result FAIL "container starts with an older version allowed" "$ENGINE run failed"; exit 1; }
if wait_log 'starting UniFi OS Server 6.0.21' 1800; then
    result PASS "UNIFIOS_ALLOW_DOWNGRADE=true installs the older 6.0.21" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'unpacked:' | tail -n 1)"
else
    result FAIL "UNIFIOS_ALLOW_DOWNGRADE=true installs the older 6.0.21" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi
wait_systemd 900 || result FAIL "systemd reaches a final state after the version change" "'$state' after $waited s"
if [ -n "$first_id" ] && [ "$(machine_id)" = "$first_id" ]; then
    result PASS "a version change keeps the machine ID" "$first_id"
else
    result FAIL "a version change keeps the machine ID" "'$(machine_id)' after '$first_id'"
fi

echo "RESULT $FAILED failed"
[ "$FAILED" -eq 0 ]
