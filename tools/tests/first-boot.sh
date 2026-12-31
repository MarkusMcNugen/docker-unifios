#!/bin/sh
# First-boot test of the docker-unifios image: build the image, check that an
# appdata folder at mode 700 and a container without a virtual eth0
# (--network none) are refused before anything changes, start it on
# a test network of its own with NET_ADMIN, NET_RAW, --ulimit core=-1 and
# appdata at /unifios, its cgroup tree as CGROUP_MODE below sets up, wait for the
# unpack and for systemd, then check that the unpack made the snakeoil key
# without debconf frontend lines in the log, systemd's bounding set, that Debian's
# daily apt timers are masked, that only sudo and D-Bus's helper keep
# setuid or setgid bits while UniFi Network's account can still use sudo,
# that the build's tested Debian updates are installed at their versions,
# the install's machine ID, UniFi OS's health, that the UOS Server Manager
# connects to UniFi Core and keeps its state, that the discovery relay runs,
# that UniFi OS's services have no task limit below the container's pids
# limit, that systemd starts without a core limit warning and every running
# service has a core limit of 0, that a support file UniFi OS builds has the manager's folder of the
# image's state and leaves no root-owned folder behind, the listening sockets, that from another container every listening tcp
# port the firewall allows
# is open and every other one is dropped, that UniFi OS sets up a local owner
# through its own setup request, a restart asked for in UniFi OS that the
# manager must complete by ending the container and that must not unpack
# again, a recreate with a hard core limit of 0, whose systemd must warn at
# start, that must reuse the cached installer, keep the
# machine ID and what the journal has from before, and make a snakeoil key of its
# own, unlike the first start's, a marker naming another build
# that must clean the root, a tampered cached installer and a tampered
# cached Debian package that must be refused and fetched again, a recreate
# over data whose last-run record names a newer build, 99.0.0,
# that must be refused before anything changes, and one with
# UNIFIOS_ALLOW_DOWNGRADE=true, with Debian's mirrors blocked, that must
# install the build on Ubiquiti's packages and keep the machine ID, then a recreate
# with UNIFIOS_DEBIAN_UPDATES=none that must install no Debian update and,
# with UNIFIOS_ALLOW_8443=true, must open tcp 8443 to another container,
# and one with UNIFIOS_DEBIAN_UPDATES=latest that must install Debian's newest
# fixes and still leave setuid bits only on sudo and D-Bus's helper, then a
# forced kill, after which UniFi OS must start again on its data with the
# owner signing in, with what the journal kept of the killed run reported,
# then a reset asked for in UniFi OS, which the manager must record before
# ending the container, and which the next start must complete by moving
# UniFi OS's data into appdata/reset-<stamp>/ so that UniFi OS starts
# without the owner set up before. Then a
# start in a helper's network namespace that has an ipvlan interface, with
# UNIFIOS_COLOR=always, that must add tc's ct action to its ingress and write
# the banner and its lines in color; two short starts with UNIFIOS_COLOR=auto
# that must color their lines with a terminal and only then; and a start on
# that interface with its ingress taken beforehand, which must write the
# stateless reply rules, get replies from outside, and still open a new
# connection only on a published port. Last, two starts with UOS_VERSION=live:
# with Ubiquiti's community site blocked, which must warn in three lines
# and install the catalog's newest, and with it open, which must name the
# newest release Ubiquiti's posts list.
# Prints PASS, FAIL and INFO lines; the containers, the test network, the
# image and the work folder are removed on every exit path.
# A wait that passes its bound is a FAIL: 1800 s for an unpack, 900 s for
# systemd.
#
# usage: sh first-boot.sh SOURCE.tar.gz [UOS_VERSION]
# IMAGE is the tag of SOURCE.tar.gz's image, which image.sh builds if the
# engine does not have it and which is not removed; without IMAGE, the test
# builds an image of its own.
# ENGINE is podman (default) or docker; WORK_BASE is the folder the work
# folder is made in (default /data). CGROUP_MODE podman (default) lets podman
# give systemd a writable cgroup tree, as Ubiquiti's own launcher does, since
# rootless podman cannot remount one, and maps a folder to /var/log/journal,
# where podman's systemd mode otherwise mounts a tmpfs; CGROUP_MODE docker
# starts the container as the Unraid template does: Docker's private cgroup
# namespace with SYS_ADMIN for the bootstrapper, and tmpfs for /run and
# /tmp. SECURITY_REPORTS, when set, is a folder that receives trivy's JSON
# reports of the image and of the assembled UniFi OS system, committed once
# systemd is up, testssl.sh's of tcp 443 and 8444, ZAP's baseline scan of the
# web interface and BishopFox's check for the login bypass fixed in 5.0.8,
# which must find it patched; judge.py then checks every finding against
# accepted.tsv. trivy's database is kept in WORK_BASE/unifios-trivy-cache.
set -u
TARBALL=${1:?usage: sh first-boot.sh SOURCE.tar.gz [UOS_VERSION]}
VERSION=${2:-latest}
ENGINE=${ENGINE:-podman}
WORK_BASE=${WORK_BASE:-/data}
WORK=$WORK_BASE/unifios-boot-$$
NAME=unifios-boot-$$
TAG=${IMAGE:-localhost/unifios:boot-$$}
NET=unifios-net-$$
PROBE=docker.io/library/alpine:3.24@sha256:f59abe656b692d901e184be3445e084786602108599d2a51d229c0f5a48c71bf
TRIVY=docker.io/aquasec/trivy:0.76.2@sha256:8f6bb947dbc528902e11f2f5be52f7b519f6a39d5d148f41166f2040499768fb
TESTSSL=docker.io/drwetter/testssl.sh:3.2@sha256:4d416222ad11e88e16c715e99ebb159a8f535e2f052dd722099e0a3955202e82
ZAP=ghcr.io/zaproxy/zaproxy:2.17.1@sha256:d0fa70b1d435b883ed66ab97f8b50a5406dc75e9fbaeef80a8884293c8f9437c
# BishopFox's read-only check for the login bypass Ubiquiti fixed in UniFi
# OS Server 5.0.8, pinned by commit and hash.
CVE_CHECK_URL=https://raw.githubusercontent.com/BishopFox/CVE-2026-34908-check/768d57f31d87ed3eadbb0c04ca592aef2c20e3eb/cve_2026_34908_check.py
CVE_CHECK_SHA256=cf94a2fb6427d3d8cd725202623bcc1acc65daf70866c10d843485f4aa15cba4
SYSTEM_TAG=localhost/unifios:system-$$
FAILED=0

case $ENGINE in podman | docker) ;; *) echo "ENGINE is podman or docker" >&2; exit 2 ;; esac
[ -d "$WORK_BASE" ] || { echo "WORK_BASE $WORK_BASE is not a folder" >&2; exit 2; }

cleanup() {
    # One name per call: podman removes nothing when any name it is given is
    # unknown.
    for name in "$NAME" "$NAME-closed" "$NAME-nonet" "$NAME-color" "$NAME-ipvlan" "$NAME-keeper"; do
        "$ENGINE" rm -f -v "$name" >/dev/null 2>&1
    done
    "$ENGINE" network rm "$NET" >/dev/null 2>&1
    "$ENGINE" rmi -f "$SYSTEM_TAG" >/dev/null 2>&1
    [ -n "${IMAGE:-}" ] || "$ENGINE" rmi -f "$TAG" >/dev/null 2>&1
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

# wait_systemd SECONDS: waits until systemd is running or degraded,
# leaving its last state in $state and the seconds waited in $waited.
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

# marker_kept: whether the container's journal still has the line this run
# wrote at the first boot. Every start of a container shares the host kernel's
# boot ID, so the journal's own boot list cannot count the starts.
marker_kept() {
    [ "$("$ENGINE" exec "$NAME" journalctl -t unifios-test --no-pager -q 2>/dev/null | grep -c "journal marker $$")" -gt 0 ]
}

# snakeoil_key: prints the SHA-256 of the container's snakeoil private key.
snakeoil_key() {
    "$ENGINE" exec "$NAME" sha256sum /etc/ssl/private/ssl-cert-snakeoil.key 2>/dev/null | cut -d ' ' -f 1
}

start() {
    case ${CGROUP_MODE:-podman} in
        podman) set -- --systemd=always -v "$WORK/journal:/var/log/journal" ;;
        docker) set -- --cgroupns=private --cap-add SYS_ADMIN --tmpfs /run:exec --tmpfs /run/lock --tmpfs /tmp:exec ;;
        *) echo "CGROUP_MODE is podman or docker" >&2; return 1 ;;
    esac
    if [ -n "${BLOCK_DEBIAN:-}" ]; then
        set -- "$@" --add-host deb.debian.org:127.0.0.1 --add-host snapshot.debian.org:127.0.0.1
    fi
    if [ -n "${BLOCK_COMMUNITY:-}" ]; then
        set -- "$@" --add-host community.ui.com:127.0.0.1 --add-host community.svc.ui.com:127.0.0.1
    fi
    "$ENGINE" run -d --name "$NAME" --hostname unifios-test --network "$NET" "$@" --cap-add NET_ADMIN --cap-add NET_RAW \
        --ulimit "core=${CORE_LIMIT:--1}" -v "$WORK/appdata:/unifios" -e UOS_VERSION="$VERSION" \
        -e UNIFIOS_ALLOW_DOWNGRADE="${ALLOW_DOWNGRADE:-}" -e UNIFIOS_DEBIAN_UPDATES="${DEBIAN_UPDATES:-}" \
        -e UNIFIOS_ALLOW_8443="${ALLOW_8443:-}" -e UNIFIOS_COLOR="${COLOR:-never}" "$TAG" >/dev/null
}

# remove_container: stops the container as Docker and Unraid stop one,
# giving systemd 120 s to close UniFi OS and its journal, then removes it.
remove_container() {
    "$ENGINE" stop -t 120 "$NAME" >/dev/null 2>&1
    "$ENGINE" rm -f "$NAME" >/dev/null 2>&1
}

# probe ADDRESS PORT: whether a container on the test network opens tcp PORT.
probe() {
    "$ENGINE" run --rm --network "$NET" "$PROBE" nc -z -w 5 "$1" "$2" >/dev/null 2>&1
}

mkdir -p "$WORK/src" "$WORK/appdata" "$WORK/journal" && tar -xzf "$TARBALL" -C "$WORK/src" || exit 1
echo "INFO source $(sha256sum "$TARBALL")"
if built=$(ENGINE=$ENGINE WORK_BASE=$WORK sh "$WORK/src/tools/tests/image.sh" "$TARBALL" "$TAG" 2>"$WORK/build.err"); then
    result PASS "image builds" "$built"
else
    result FAIL "image builds" "$(tail -n 5 "$WORK/build.err" | tr '\n' ' ')"
    exit 1
fi

# Podman's network is made without aardvark-dns, whose instance left from an
# earlier network leaves a new network's containers with no DNS server. No
# container is looked up by name; each uses the host's resolvers.
if [ "$ENGINE" = podman ]; then set -- --disable-dns; else set --; fi
"$ENGINE" network create "$@" "$NET" >/dev/null || { result FAIL "test network is created" "$ENGINE network create failed"; exit 1; }
"$ENGINE" pull -q "$PROBE" >/dev/null || { result FAIL "probe image is pulled" "$ENGINE pull failed"; exit 1; }
mkdir -p "$WORK/closed" && chmod 700 "$WORK/closed"
"$ENGINE" run --name "$NAME-closed" --network "$NET" -v "$WORK/closed:/unifios" "$TAG" >"$WORK/closed.log" 2>&1
refusal=$(grep -E 'is mode 0700, so UniFi OS' "$WORK/closed.log" | tail -n 1)
if [ -n "$refusal" ] && [ -z "$(ls -A "$WORK/closed")" ]; then
    result PASS "an appdata folder other users cannot pass through is refused before anything changes" "${refusal#unifios: }"
else
    result FAIL "an appdata folder other users cannot pass through is refused before anything changes" \
        "$(tail -n 3 "$WORK/closed.log" | tr '\n' ' ')"
fi
"$ENGINE" rm -f "$NAME-closed" >/dev/null 2>&1
mkdir -p "$WORK/nonet"
"$ENGINE" run --name "$NAME-nonet" --network none -v "$WORK/nonet:/unifios" "$TAG" >"$WORK/nonet.log" 2>&1
refusal=$(grep -E 'no virtual network interface named eth0' "$WORK/nonet.log" | tail -n 1)
if [ -n "$refusal" ] && [ -z "$(ls -A "$WORK/nonet")" ]; then
    result PASS "a container without a virtual eth0 is refused before anything changes" "${refusal#unifios: }"
else
    result FAIL "a container without a virtual eth0 is refused before anything changes" \
        "$(tail -n 3 "$WORK/nonet.log" | tr '\n' ' ')"
fi
"$ENGINE" rm -f "$NAME-nonet" >/dev/null 2>&1
start || { result FAIL "container starts" "$ENGINE run failed"; exit 1; }
if wait_log 'starting UniFi OS Server' 1800; then
    result PASS "first start downloads, checks and unpacks" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'unpacked:' | tail -n 1)"
else
    result FAIL "first start downloads, checks and unpacks" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
    exit 1
fi
"$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | grep -v 'downloaded ' | sed 's/^/INFO /'
# make-ssl-cert runs with DEBIAN_FRONTEND=noninteractive, so its debconf
# writes nothing about the frontends it cannot use without a terminal.
case $("$ENGINE" logs "$NAME" 2>&1) in
    *'debconf: unable to initialize frontend'*)
        result FAIL "the unpack makes the snakeoil key without debconf frontend lines" "the log has 'debconf: unable to initialize frontend'" ;;
    *'made this install its own snakeoil key'*)
        result PASS "the unpack makes the snakeoil key without debconf frontend lines" "no 'debconf:' line in the log" ;;
    *)
        result FAIL "the unpack makes the snakeoil key without debconf frontend lines" "the log has no 'made this install its own snakeoil key' line" ;;
esac

if wait_systemd 900; then
    result PASS "systemd settles in a final state" "$state after about $waited s"
else
    result FAIL "systemd settles in a final state" "'$state' after $waited s"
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
    *) result FAIL "Debian's daily apt timers are masked" "${masked:-no output}" ;;
esac
setid=$("$ENGINE" exec "$NAME" find / -xdev -type f -perm /6000 2>/dev/null | sort | tr '\n' ' ')
case $setid in
    "/usr/bin/sudo /usr/lib/dbus-1.0/dbus-daemon-launch-helper ")
        result PASS "only sudo and D-Bus's helper keep setuid or setgid bits" "$setid" ;;
    *) result FAIL "only sudo and D-Bus's helper keep setuid or setgid bits" "${setid:-no output}" ;;
esac
if "$ENGINE" exec "$NAME" runuser -u unifi -- sudo -n /usr/bin/test -d / >/dev/null 2>&1; then
    result PASS "UniFi Network's account still runs its sudo rules" "sudo -n /usr/bin/test as unifi"
else
    result FAIL "UniFi Network's account still runs its sudo rules" "sudo -n /usr/bin/test as unifi was refused"
fi
started=$("$ENGINE" logs "$NAME" 2>&1 | sed -n 's/^unifios: starting UniFi OS Server \([0-9.]*\) with .*/\1/p' | tail -n 1)
case $(uname -m) in aarch64) platform=linux-arm64 ;; *) platform=linux-x64 ;; esac
if command -v python3 >/dev/null 2>&1; then
    expected=$(python3 -I -c 'import json, sys
for build in json.load(open(sys.argv[1]))["builds"]:
    if build["version"] == sys.argv[2] and build["platform"] == sys.argv[3]:
        for update in build["updates"]:
            print(update["package"], update["version"])' "$WORK/src/catalog/debian.json" "$started" "$platform")
else
    echo "INFO python3 is not on this host, so the expected Debian updates come from the start's log line"
    expected=$("$ENGINE" logs "$NAME" 2>&1 | sed -n 's/^unifios: installed [0-9]* tested Debian updates: //p' \
        | tail -n 1 | tr ',' '\n' | sed 's/^ *//')
fi
wrong=""
count=0
while read -r package version; do
    [ -n "$package" ] || continue
    count=$((count + 1))
    # dpkg-query's format field, expanded by dpkg-query.
    # shellcheck disable=SC2016
    have=$("$ENGINE" exec "$NAME" dpkg-query -W -f '${Version}' "$package" 2>/dev/null)
    [ "$have" = "$version" ] || wrong="$wrong $package=${have:-none},expected:$version"
done <<EOF
$expected
EOF
if [ -z "$wrong" ]; then
    result PASS "the tested Debian updates are installed" "$count packages for $started"
else
    result FAIL "the tested Debian updates are installed" "$wrong"
fi
first_id=$(machine_id)
if printf '%s\n' "$first_id" | grep -q -E '^[0-9a-f]{32}$'; then
    result PASS "the install has a machine ID" "$first_id"
else
    result FAIL "the install has a machine ID" "'$first_id'"
fi
first_key=$(snakeoil_key)
first_renewed=$("$ENGINE" logs "$NAME" 2>&1 | grep -c 'made this install its own snakeoil key')
ping=""
waited=0
while [ "$waited" -lt 600 ]; do
    ping=$("$ENGINE" exec "$NAME" curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1/api/ping 2>/dev/null)
    case $ping in 2??) break ;; esac
    sleep 15
    waited=$((waited + 15))
done
# Ubiquiti's own health check is curl --fail, which accepts any 2xx reply.
case $ping in
    2??) result PASS "UniFi OS replies to /api/ping" "HTTP $ping after about $waited s more" ;;
    *) result FAIL "UniFi OS replies to /api/ping" "HTTP ${ping:-none}" ;;
esac
connected=0
waited=0
while [ "$waited" -lt 180 ]; do
    connected=$("$ENGINE" exec "$NAME" journalctl -u unifios-manager --no-pager -q 2>/dev/null \
        | grep -c "connected to UniFi Core's supervisor socket")
    [ "${connected:-0}" -gt 0 ] && "$ENGINE" exec "$NAME" test -s /unifios/uos-systemState.json && break
    sleep 10
    waited=$((waited + 10))
done
if [ "${connected:-0}" -gt 0 ] && "$ENGINE" exec "$NAME" test -s /unifios/uos-systemState.json; then
    result PASS "the UOS Server Manager connects and keeps UniFi OS's state" "after about $waited s more"
else
    result FAIL "the UOS Server Manager connects and keeps UniFi OS's state" \
        "$("$ENGINE" exec "$NAME" journalctl -u unifios-manager --no-pager -q 2>&1 | tail -n 3 | tr '\n' ' ')"
fi
relay=$("$ENGINE" exec "$NAME" systemctl is-active unifios-discovery-relay 2>&1)
if [ "$relay" = active ]; then
    result PASS "the discovery relay runs" "unifios-discovery-relay.service is active"
else
    result FAIL "the discovery relay runs" \
        "$relay; $("$ENGINE" exec "$NAME" journalctl -u unifios-discovery-relay --no-pager -q 2>&1 | tail -n 3 | tr '\n' ' ')"
fi
"$ENGINE" exec "$NAME" sh -c 'findmnt -n /var/log/journal; df -h /var/log/journal; ls -la --time-style=full-iso /var/log/journal /var/log/journal/*/;
    journalctl --header -q 2>&1 | grep -E "^(File path|State|Boot ID)"' 2>&1 | sed 's/^/INFO journal at the first boot: /'
echo "unifios-test journal marker $$" | "$ENGINE" exec -i "$NAME" systemd-cat -t unifios-test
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
            if probe "$address" "$port"; then reached="$reached $port"; else wrong="$wrong $port:no-reply"; fi ;;
        *)
            if probe "$address" "$port"; then wrong="$wrong $port:open"; else dropped="$dropped $port"; fi ;;
    esac
done
if [ -n "$reached" ] && [ -n "$dropped" ] && [ -z "$wrong" ]; then
    result PASS "from another container, allowed ports are open and the rest are dropped" "open:$reached; dropped:$dropped"
else
    result FAIL "from another container, allowed ports are open and the rest are dropped" "open:${reached:- none}; dropped:${dropped:- none}; wrong:${wrong:- none}"
fi
if [ -n "${SECURITY_REPORTS:-}" ]; then
    mkdir -p "$SECURITY_REPORTS" "$WORK_BASE/unifios-trivy-cache"
    "$ENGINE" save -o "$WORK/image.tar" "$TAG" >/dev/null 2>&1
    "$ENGINE" commit "$NAME" "$SYSTEM_TAG" >/dev/null 2>&1
    "$ENGINE" save -o "$WORK/system.tar" "$SYSTEM_TAG" >/dev/null 2>&1
    for scanned in image system; do
        if "$ENGINE" run --rm -v "$WORK:/work:ro" -v "$SECURITY_REPORTS:/out" \
            -v "$WORK_BASE/unifios-trivy-cache:/root/.cache/trivy" "$TRIVY" image --quiet \
            --input "/work/$scanned.tar" --scanners vuln,secret --format json \
            --output "/out/trivy-$scanned.json" >"$WORK/trivy-$scanned.log" 2>&1; then
            counts=$(python3 -I -c 'import collections, json, sys
results = json.load(open(sys.argv[1])).get("Results") or []
found = collections.Counter(v["Severity"] for r in results for v in r.get("Vulnerabilities") or [])
secrets = sum(len(r.get("Secrets") or []) for r in results)
print(" ".join(f"{k}={found[k]}" for k in ("CRITICAL", "HIGH", "MEDIUM", "LOW", "UNKNOWN")), f"secrets={secrets}")' \
                "$SECURITY_REPORTS/trivy-$scanned.json" 2>&1)
            result PASS "trivy scans the $scanned" "$counts; $SECURITY_REPORTS/trivy-$scanned.json"
        else
            result FAIL "trivy scans the $scanned" "$(tail -n 3 "$WORK/trivy-$scanned.log" | tr '\n' ' ')"
        fi
    done
    chmod 0777 "$SECURITY_REPORTS"
    for port in 443 8444; do
        "$ENGINE" run --rm --network "$NET" -v "$SECURITY_REPORTS:/out" "$TESTSSL" --warnings batch --quiet \
            --color 0 --jsonfile "/out/testssl-$port.json" "$address:$port" >"$SECURITY_REPORTS/testssl-$port.txt" 2>&1
        if [ -s "$SECURITY_REPORTS/testssl-$port.json" ]; then
            result PASS "testssl.sh reports on tcp $port" "$SECURITY_REPORTS/testssl-$port.json"
        else
            result FAIL "testssl.sh reports on tcp $port" "$(tail -n 3 "$SECURITY_REPORTS/testssl-$port.txt" | tr '\n' ' ')"
        fi
    done
    "$ENGINE" run --rm --network "$NET" -v "$SECURITY_REPORTS:/zap/wrk:rw" "$ZAP" zap-baseline.py -I \
        -t "https://$address/" -J zap-gui.json -r zap-gui.html >"$SECURITY_REPORTS/zap-gui.txt" 2>&1
    if [ -s "$SECURITY_REPORTS/zap-gui.json" ]; then
        result PASS "ZAP's baseline scan reports on the web interface" "$SECURITY_REPORTS/zap-gui.json"
    else
        result FAIL "ZAP's baseline scan reports on the web interface" "$(tail -n 3 "$SECURITY_REPORTS/zap-gui.txt" | tr '\n' ' ')"
    fi
    checker="$WORK/cve_2026_34908_check.py"
    if curl -fsSL -o "$checker" "$CVE_CHECK_URL" \
        && [ "$(sha256sum "$checker" | cut -d ' ' -f 1)" = "$CVE_CHECK_SHA256" ]; then
        "$ENGINE" run --rm --network "$NET" -v "$checker:/check.py:ro" --entrypoint python3 "$ZAP" \
            /check.py --json "https://$address:443" >"$SECURITY_REPORTS/cve-2026-34908.json" 2>"$WORK/cve-check.log"
        verdict=$(python3 -I -c 'import json, sys
print(" ".join(str(e.get("verdict") or e.get("error")) for e in json.load(open(sys.argv[1]))))' \
            "$SECURITY_REPORTS/cve-2026-34908.json" 2>&1)
        case $verdict in
            PATCHED*) result PASS "BishopFox's CVE-2026-34908 check finds the web interface patched" "$verdict" ;;
            *) result FAIL "BishopFox's CVE-2026-34908 check finds the web interface patched" "$verdict" ;;
        esac
    else
        result FAIL "BishopFox's CVE-2026-34908 check is fetched as pinned" "$CVE_CHECK_URL"
    fi
    if python3 -I "$WORK/src/tools/security/judge.py" "$SECURITY_REPORTS" "$WORK/src/tools/security/accepted.tsv" \
        trivy-image trivy-system testssl zap >"$SECURITY_REPORTS/judge.txt" 2>&1; then
        result PASS "every finding is accepted with its reason" "$(tail -n 1 "$SECURITY_REPORTS/judge.txt")"
    else
        result FAIL "every finding is accepted with its reason" "$(tail -n 1 "$SECURITY_REPORTS/judge.txt"); $SECURITY_REPORTS/judge.txt"
    fi
fi

# The container's pids limit is the only task limit: systemd's default share
# of it, 15%, leaves UniFi Core no room for its support-file worker.
tasks=$("$ENGINE" exec "$NAME" systemctl show -p DefaultTasksMax --value 2>&1)
pids=$("$ENGINE" exec "$NAME" cat /sys/fs/cgroup/pids.max 2>&1)
if [ "$tasks" = infinity ]; then
    result PASS "UniFi OS's services have no task limit below the container's" "DefaultTasksMax=$tasks; container pids.max $pids"
else
    result FAIL "UniFi OS's services have no task limit below the container's" "DefaultTasksMax=$tasks; container pids.max $pids"
fi

# systemd as PID 1 raises its core limit to infinity at start and warns when
# the container's hard limit is lower; --ulimit core=-1 lets the raise
# succeed, and the image's DefaultLimitCORE=0 keeps every service at 0.
case $("$ENGINE" logs "$NAME" 2>&1) in
    *'Failed to set RLIMIT_CORE'*) result FAIL "systemd starts without a core limit warning" "the log has 'Failed to set RLIMIT_CORE'" ;;
    *) result PASS "systemd starts without a core limit warning" "started with --ulimit core=-1" ;;
esac
core_default=$("$ENGINE" exec "$NAME" systemctl show -p DefaultLimitCORE --value 2>&1)
# Prints "checked N" and then each running service whose main process has a
# core limit other than 0, as unit:soft/hard. The inner shell expands its own
# variables.
# shellcheck disable=SC2016
core_services=$("$ENGINE" exec "$NAME" sh -c '
checked=0
for unit in $(systemctl list-units --type=service --state=running --no-legend --plain | while read -r u _; do echo "$u"; done); do
    pid=$(systemctl show -p MainPID --value "$unit")
    case $pid in "" | 0) continue ;; esac
    checked=$((checked + 1))
    while read -r a b c d soft hard _; do
        if [ "$a $b $c $d" = "Max core file size" ] && [ "$soft $hard" != "0 0" ]; then
            echo "$unit:$soft/$hard"
        fi
    done <"/proc/$pid/limits"
done
echo "checked $checked"' 2>&1)
case $core_services in
    "checked "*) core_open="" ;;
    *) core_open=$core_services ;;
esac
if [ "$core_default" = 0 ] && [ -z "$core_open" ] && [ "${core_services#checked }" != 0 ]; then
    result PASS "UniFi OS's services write no core dumps" "DefaultLimitCORE=$core_default; $core_services running services at core limit 0"
else
    result FAIL "UniFi OS's services write no core dumps" "DefaultLimitCORE=$core_default; $(printf '%s' "$core_services" | tr '\n' ' ')"
fi

# A support file built through setup's own request has the manager's
# folder: the image's state, the settings the start read and the services'
# journal, and no backup. What the manager adds belongs to UniFi Core's user,
# so no root-owned unifios folder stays in a support folder.
fetched=$("$ENGINE" exec "$NAME" curl -sk -m 600 -o /tmp/support.tgz -w '%{http_code}' \
    https://127.0.0.1/api/setup/support/generate 2>&1)
support=$("$ENGINE" exec "$NAME" tar -tzf /tmp/support.tgz 2>&1)
added=$(printf '%s\n' "$support" | grep -E '(^|/)unifios/[^/]+$' | sed 's|.*unifios/||' | sort | tr '\n' ' ')
missing=""
for name in installed.json portmap.json settings.json last-run.json journal.txt; do
    printf '%s\n' "$support" | grep -q -E "(^|/)unifios/$name\$" || missing="$missing $name"
done
if [ "$fetched" = 200 ] && [ -z "$missing" ] && ! printf '%s\n' "$support" | grep -q -E '(^|/)unifios/.*\.(zip|unf)$'; then
    result PASS "a support file has the image's state, settings and journal" "$added"
else
    result FAIL "a support file has the image's state, settings and journal" \
        "HTTP $fetched; missing:${missing:- none}; unifios/ has: ${added:-nothing}; $("$ENGINE" exec "$NAME" journalctl -u unifios-manager --no-pager -q 2>&1 | grep -i support | tail -n 2 | tr '\n' ' ')"
fi
left=$("$ENGINE" exec "$NAME" find / \( -path /proc -o -path /sys \) -prune -o \
    -type d -name unifios -path '*support-*' -user root -print 2>/dev/null)
if [ -z "$left" ]; then
    result PASS "no root-owned unifios folder stays in a support folder" "UniFi Core's own user can remove what the manager added"
else
    result FAIL "no root-owned unifios folder stays in a support folder" "$(printf '%s' "$left" | tr '\n' ' ')"
fi

# A local owner through UniFi OS's own setup request, signed in, then a
# restart asked for in UniFi OS, which UniFi Core passes to the manager.
owner_password="Aa1-$(openssl rand -hex 16)"
setup=$("$ENGINE" exec "$NAME" curl -sk -m 300 -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' \
    --data "{\"name\":\"unifios-test\",\"username\":\"tester\",\"password\":\"$owner_password\",\"timezone\":\"UTC\",\"updateFirmware\":false}" \
    https://127.0.0.1/api/setup 2>&1)
login=$("$ENGINE" exec "$NAME" curl -sk -m 60 -c /tmp/unifios-test.jar -D - -o /dev/null -H 'Content-Type: application/json' \
    --data "{\"username\":\"tester\",\"password\":\"$owner_password\"}" https://127.0.0.1/api/auth/login 2>&1)
csrf=$(printf '%s\n' "$login" | tr -d '\r' | sed -n 's/^[Xx]-[Cc][Ss][Rr][Ff]-[Tt][Oo][Kk][Ee][Nn]: *//p' | tail -n 1)
if [ "$setup" = 200 ] && [ -n "$csrf" ]; then
    result PASS "UniFi OS sets up a local owner, who signs in" "setup HTTP $setup"
else
    result FAIL "UniFi OS sets up a local owner, who signs in" "setup HTTP $setup; $(printf '%s\n' "$login" | head -n 1)"
fi
asked=$("$ENGINE" exec "$NAME" curl -sk -m 60 -b /tmp/unifios-test.jar -o /dev/null -w '%{http_code}' \
    -H "X-CSRF-Token: $csrf" -H 'Content-Type: application/json' --data '{}' https://127.0.0.1/api/system/reboot 2>&1)
waited=0
while [ "$waited" -lt 180 ] && [ "$("$ENGINE" inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null)" = true ]; do
    sleep 5
    waited=$((waited + 5))
done
if [ "$("$ENGINE" inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null)" != true ]; then
    result PASS "a restart from UniFi OS ends the container through the manager" "HTTP $asked, ended after about $waited s"
    "$ENGINE" start "$NAME" >/dev/null 2>&1
else
    result FAIL "a restart from UniFi OS ends the container through the manager" "HTTP $asked, still running after $waited s"
    "$ENGINE" restart -t 120 "$NAME" >/dev/null 2>&1
fi
if wait_log 'is already unpacked' 300; then result PASS "a restart does not unpack again" "marker kept"; else result FAIL "a restart does not unpack again" "no 'already unpacked' line"; fi
wait_systemd 900 || echo "INFO systemd after the restart: '$state' after $waited s"
"$ENGINE" exec "$NAME" sh -c 'ls -la --time-style=full-iso /var/log/journal/*/; journalctl --list-boots --no-pager;
    journalctl -b -o short-precise --no-pager -u systemd-journald -u systemd-journal-flush' 2>&1 | sed 's/^/INFO journal after the restart: /'

remove_container
# A hard core limit below infinity, as Unraid's Docker gives a container run
# without --ulimit core=-1, has systemd warn at start.
CORE_LIMIT=0:0
start || { result FAIL "recreated container starts" "$ENGINE run failed"; exit 1; }
CORE_LIMIT=
if wait_log 'starting UniFi OS Server' 1800 && "$ENGINE" logs "$NAME" 2>&1 | grep -q 'using the cached installer'; then
    result PASS "a recreated container reuses the cached installer" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'unpacked:' | tail -n 1)"
else
    result FAIL "a recreated container reuses the cached installer" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi
wait_systemd 900 || result FAIL "systemd settles in a final state after a recreate" "'$state' after $waited s"
case $("$ENGINE" logs "$NAME" 2>&1) in
    *'Failed to set RLIMIT_CORE'*) result PASS "under a hard core limit of 0, systemd warns at start" "the log has 'Failed to set RLIMIT_CORE'" ;;
    *) result FAIL "under a hard core limit of 0, systemd warns at start" "no 'Failed to set RLIMIT_CORE' line in the log" ;;
esac
if marker_kept; then
    result PASS "the persistent journal keeps what was logged before a recreate" "the first boot's marker line is there"
else
    result FAIL "the persistent journal keeps what was logged before a recreate" "the first boot's marker line is gone"
    "$ENGINE" exec "$NAME" sh -c 'findmnt -n /var/log/journal; ls -laR /var/log/journal; journalctl --disk-usage;
        systemctl is-active systemd-journal-flush.service; journalctl --header -q 2>&1 | grep -E "^(File path|Machine ID|State)"' \
        2>&1 | sed 's/^/INFO journal: /'
fi
if [ -n "$first_id" ] && [ "$(machine_id)" = "$first_id" ]; then
    result PASS "a recreate keeps the machine ID" "$first_id"
else
    result FAIL "a recreate keeps the machine ID" "'$(machine_id)' after '$first_id'"
fi
# Ubiquiti's image has one snakeoil key for every install, so two unpacks
# have different keys only when each made its own.
second_key=$(snakeoil_key)
if [ "${first_renewed:-0}" -gt 0 ] && "$ENGINE" logs "$NAME" 2>&1 | grep -q 'made this install its own snakeoil key' \
    && [ -n "$first_key" ] && [ -n "$second_key" ] && [ "$first_key" != "$second_key" ]; then
    result PASS "each unpack makes the install its own snakeoil key" "$first_key, then $second_key"
else
    result FAIL "each unpack makes the install its own snakeoil key" \
        "first '${first_key:-none}', after the recreate '${second_key:-none}'; $("$ENGINE" logs "$NAME" 2>&1 | grep -E 'snakeoil' | tail -n 1)"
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

remove_container
cached=$(as_owner sh -c "ls $WORK/appdata/cache/installers/unifi-os-server-*" 2>/dev/null | head -n 1)
as_owner sh -c "printf 'tampered' | dd of='$cached' bs=1 seek=4096 conv=notrunc 2>/dev/null"
deb=$(as_owner sh -c "ls $WORK/appdata/cache/debian/*.deb" 2>/dev/null | head -n 1)
deb_sha=$(as_owner sha256sum "$deb" 2>/dev/null | cut -d ' ' -f 1)
[ -n "$deb" ] && as_owner sh -c "printf 'tampered' | dd of='$deb' bs=1 seek=100 conv=notrunc 2>/dev/null"
start || { result FAIL "container starts after tampering" "$ENGINE run failed"; exit 1; }
if wait_log 'starting UniFi OS Server' 1800 && "$ENGINE" logs "$NAME" 2>&1 | grep -q 'does not match; downloading it again'; then
    result PASS "a tampered cached installer is refused and downloaded again" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'installer verified' | tail -n 1)"
else
    result FAIL "a tampered cached installer is refused and downloaded again" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi
if [ -z "$expected" ]; then
    echo "INFO the build takes no tested Debian updates, so no cached package was tampered with"
elif [ -n "$deb" ] && [ "$(as_owner sha256sum "$deb" 2>/dev/null | cut -d ' ' -f 1)" = "$deb_sha" ] \
    && "$ENGINE" logs "$NAME" 2>&1 | grep -q 'installed [0-9]* tested Debian updates'; then
    result PASS "a tampered cached Debian package is refused and fetched again" "$(basename "$deb")"
else
    result FAIL "a tampered cached Debian package is refused and fetched again" \
        "${deb:-no package in cache/debian}; $("$ENGINE" logs "$NAME" 2>&1 | grep -E 'Debian updates' | tail -n 1)"
fi

remove_container
as_owner sh -c "printf '{\"version\": \"99.0.0\"}' >'$WORK/appdata/last-run.json'"
start || { result FAIL "container starts with an older version" "$ENGINE run failed"; exit 1; }
waited=0
while [ "$waited" -lt 300 ] && [ "$("$ENGINE" inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null)" = true ]; do
    sleep 5
    waited=$((waited + 5))
done
refusal=$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'UNIFIOS_ALLOW_DOWNGRADE=true' | tail -n 1)
last_run=$(as_owner cat "$WORK/appdata/last-run.json" 2>/dev/null | tr -d ' \n')
if [ -n "$refusal" ] && ! "$ENGINE" logs "$NAME" 2>&1 | grep -q 'removing the previous unpack' \
    && [ "$last_run" = '{"version":"99.0.0"}' ]; then
    result PASS "an older build on newer data is refused before anything changes" "$last_run kept; ${refusal#unifios: }"
else
    result FAIL "an older build on newer data is refused before anything changes" "last-run '$last_run'; $("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi

remove_container
ALLOW_DOWNGRADE=true
BLOCK_DEBIAN=true
start || { result FAIL "container starts with an older version allowed" "$ENGINE run failed"; exit 1; }
if wait_log 'starting UniFi OS Server' 1800 && "$ENGINE" logs "$NAME" 2>&1 | grep -q 'last ran on, because UNIFIOS_ALLOW_DOWNGRADE is true'; then
    result PASS "UNIFIOS_ALLOW_DOWNGRADE=true installs the older build" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'UNIFIOS_ALLOW_DOWNGRADE is true' | tail -n 1)"
else
    result FAIL "UNIFIOS_ALLOW_DOWNGRADE=true installs the older build" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi
if [ -z "$expected" ]; then
    echo "INFO the build takes no tested Debian updates, so blocked Debian mirrors change nothing"
elif "$ENGINE" logs "$NAME" 2>&1 | grep -q 'warning: none of the [0-9]* tested Debian updates is installed'; then
    result PASS "blocked Debian mirrors leave Ubiquiti's packages and UniFi OS starts" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -oE 'none of the [0-9]+ tested Debian updates is installed, because [0-9]+ could not be had' | tail -n 1)"
else
    result FAIL "blocked Debian mirrors leave Ubiquiti's packages and UniFi OS starts" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'Debian updates' | tail -n 1)"
fi
wait_systemd 900 || result FAIL "systemd settles in a final state after the version change" "'$state' after $waited s"
if [ -n "$first_id" ] && [ "$(machine_id)" = "$first_id" ]; then
    result PASS "a version change keeps the machine ID" "$first_id"
else
    result FAIL "a version change keeps the machine ID" "'$(machine_id)' after '$first_id'"
fi
# A start over data a newer build wrote may begin a fresh journal: Ubiquiti's
# clean-corrupted.conf removes the file journald sets aside. An upgrade keeps
# it, which migrate.sh checks, so this is reported, not judged.
if marker_kept; then
    echo "INFO the journal after the downgrade still has the first boot's marker line"
else
    echo "INFO the journal after the downgrade starts afresh: $("$ENGINE" exec "$NAME" journalctl --no-pager -q -o short-iso 2>/dev/null | head -n 1)"
fi

remove_container
BLOCK_DEBIAN=""
DEBIAN_UPDATES=none
ALLOW_8443=true
start || { result FAIL "container starts with UNIFIOS_DEBIAN_UPDATES=none" "$ENGINE run failed"; exit 1; }
if wait_log 'starting UniFi OS Server' 1800 && ! "$ENGINE" logs "$NAME" 2>&1 | grep -q -E 'tested Debian updates|^unifios: dpkg: '; then
    result PASS "UNIFIOS_DEBIAN_UPDATES=none starts UniFi OS on Ubiquiti's packages" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'unpacked:' | tail -n 1)"
else
    result FAIL "UNIFIOS_DEBIAN_UPDATES=none starts UniFi OS on Ubiquiti's packages" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'Debian|^unifios: error' | tail -n 2 | tr '\n' ' ')"
fi
wait_systemd 900 || result FAIL "systemd settles in a final state with UNIFIOS_DEBIAN_UPDATES=none" "'$state' after $waited s"
# This start sets UNIFIOS_ALLOW_8443=true; the first boot's check covers 8443
# dropped by default.
address=$("$ENGINE" inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$NAME")
waited=0
while [ "$waited" -lt 600 ] && ! "$ENGINE" exec "$NAME" ss -H -ltn 2>/dev/null | awk '{print $4}' | grep -q -E ':8443$'; do
    sleep 15
    waited=$((waited + 15))
done
if "$ENGINE" logs "$NAME" 2>&1 | grep -q -E 'firewall: inbound tcp .*\b8443\b.* and udp' && probe "$address" 8443; then
    result PASS "UNIFIOS_ALLOW_8443=true opens tcp 8443" "it is open to another container"
else
    result FAIL "UNIFIOS_ALLOW_8443=true opens tcp 8443" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'firewall' | tail -n 1); listening after $waited s: $("$ENGINE" exec "$NAME" ss -H -ltn 2>/dev/null | grep -c ':8443 ')"
fi

remove_container
ALLOW_8443=""
DEBIAN_UPDATES=latest
start || { result FAIL "container starts with UNIFIOS_DEBIAN_UPDATES=latest" "$ENGINE run failed"; exit 1; }
if wait_log 'starting UniFi OS Server' 1800 \
    && "$ENGINE" logs "$NAME" 2>&1 | grep -q "installed Debian's newest fixes, as UNIFIOS_DEBIAN_UPDATES is latest"; then
    result PASS "UNIFIOS_DEBIAN_UPDATES=latest installs Debian's newest fixes" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'cleared the setuid' | tail -n 1 | cut -c1-200)"
else
    result FAIL "UNIFIOS_DEBIAN_UPDATES=latest installs Debian's newest fixes" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'Debian|^unifios: error' | tail -n 2 | tr '\n' ' ')"
fi
wait_systemd 900 || result FAIL "systemd settles in a final state with UNIFIOS_DEBIAN_UPDATES=latest" "'$state' after $waited s"
setid=$("$ENGINE" exec "$NAME" find / -xdev -type f -perm /6000 2>/dev/null | sort | tr '\n' ' ')
case $setid in
    "/usr/bin/sudo /usr/lib/dbus-1.0/dbus-daemon-launch-helper ")
        result PASS "after Debian's newest fixes, only sudo and D-Bus's helper keep setuid or setgid bits" "$setid" ;;
    *) result FAIL "after Debian's newest fixes, only sudo and D-Bus's helper keep setuid or setgid bits" "${setid:-no output}" ;;
esac

# A forced kill, as when a stop runs past its timeout: systemd and UniFi OS
# get no shutdown. The next start must bring UniFi OS back on the same data,
# with the owner set up before; what the journal kept of the killed run is
# reported, not judged.
"$ENGINE" exec "$NAME" logger -t unifios-test "forced kill marker $$" >/dev/null 2>&1
"$ENGINE" kill -s KILL "$NAME" >/dev/null 2>&1
killed=$("$ENGINE" inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null)
"$ENGINE" start "$NAME" >/dev/null 2>&1
ping=""
if wait_systemd 900; then
    waited=0
    while [ "$waited" -lt 900 ]; do
        ping=$("$ENGINE" exec "$NAME" curl -sk -o /dev/null -w '%{http_code}' https://127.0.0.1/api/ping 2>/dev/null)
        case $ping in 2??) break ;; esac
        sleep 15
        waited=$((waited + 15))
    done
fi
signed_in=$("$ENGINE" exec "$NAME" curl -sk -m 60 -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' \
    --data "{\"username\":\"tester\",\"password\":\"$owner_password\"}" https://127.0.0.1/api/auth/login 2>&1)
case "$killed $ping $signed_in" in
    "false 2"??" 200") result PASS "after a forced kill, UniFi OS starts again on its data and the owner signs in" \
        "systemd $state; ping HTTP $ping; sign-in HTTP $signed_in" ;;
    *) result FAIL "after a forced kill, UniFi OS starts again on its data and the owner signs in" \
        "running after the kill: $killed; systemd '$state'; ping HTTP ${ping:-none}; sign-in HTTP $signed_in" ;;
esac
echo "INFO the journal after the forced kill has $("$ENGINE" exec "$NAME" journalctl -t unifios-test --no-pager -q 2>/dev/null | grep -c "forced kill marker $$") of the 1 line written before it, and $("$ENGINE" exec "$NAME" sh -c 'ls /var/log/journal/*/ 2>/dev/null' | grep -c '~$') journal files set aside"

# A reset asked for in UniFi OS: UniFi Core passes it to the manager, which
# records it and ends the container; the next start moves UniFi OS's data
# into appdata/reset-<stamp>/, and UniFi OS starts without the owner set up
# before.
login=$("$ENGINE" exec "$NAME" curl -sk -m 60 -c /tmp/unifios-test.jar -D - -o /dev/null -H 'Content-Type: application/json' \
    --data "{\"username\":\"tester\",\"password\":\"$owner_password\"}" https://127.0.0.1/api/auth/login 2>&1)
csrf=$(printf '%s\n' "$login" | tr -d '\r' | sed -n 's/^[Xx]-[Cc][Ss][Rr][Ff]-[Tt][Oo][Kk][Ee][Nn]: *//p' | tail -n 1)
asked=$("$ENGINE" exec "$NAME" curl -sk -m 60 -b /tmp/unifios-test.jar -o /dev/null -w '%{http_code}' \
    -H "X-CSRF-Token: $csrf" -H 'Content-Type: application/json' --data '{}' https://127.0.0.1/api/system/reset 2>&1)
waited=0
while [ "$waited" -lt 180 ] && [ "$("$ENGINE" inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null)" = true ]; do
    sleep 5
    waited=$((waited + 5))
done
if [ "$("$ENGINE" inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null)" != true ] \
    && as_owner test -s "$WORK/appdata/reset-requested.json"; then
    result PASS "a reset from UniFi OS ends the container through the manager, which records it" \
        "HTTP $asked, ended after about $waited s"
else
    result FAIL "a reset from UniFi OS ends the container through the manager, which records it" \
        "HTTP $asked, signed in: ${csrf:+yes}; $("$ENGINE" exec "$NAME" journalctl -u unifios-manager --no-pager -q 2>&1 | tail -n 2 | tr '\n' ' ')"
fi
"$ENGINE" start "$NAME" >/dev/null 2>&1
if wait_log 'reset as requested in UniFi OS: moved [1-9][0-9]* folders and files to /unifios/reset-' 600 \
    && ! as_owner test -e "$WORK/appdata/reset-requested.json"; then
    moved=$(as_owner find "$WORK/appdata" -mindepth 2 -maxdepth 2 -path "$WORK/appdata/reset-*" 2>/dev/null | wc -l)
    result PASS "the next start moves UniFi OS's data aside into appdata/reset-<stamp>" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep 'reset as requested in UniFi OS' | tail -n 1); $moved entries kept there"
else
    result FAIL "the next start moves UniFi OS's data aside into appdata/reset-<stamp>" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi
ping="" waited=0
while [ "$waited" -lt 900 ]; do
    ping=$("$ENGINE" exec "$NAME" curl -sk -o /dev/null -w '%{http_code}' https://127.0.0.1/api/ping 2>/dev/null)
    case $ping in 2??) break ;; esac
    sleep 15
    waited=$((waited + 15))
done
old_owner=$("$ENGINE" exec "$NAME" curl -sk -m 60 -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' \
    --data "{\"username\":\"tester\",\"password\":\"$owner_password\"}" https://127.0.0.1/api/auth/login 2>&1)
case "$ping $old_owner" in
    2??\ 4??) result PASS "UniFi OS starts fresh after the reset" "ping HTTP $ping; the owner set up before is refused with HTTP $old_owner" ;;
    *) result FAIL "UniFi OS starts fresh after the reset" "ping HTTP ${ping:-none} after $waited s; the owner set up before gets HTTP $old_owner" ;;
esac

# The firewall on an ipvlan interface. A helper container on the test network
# makes ipv0, an ipvlan interface on its eth0, and the image starts in the
# helper's network namespace. With OCCUPY set, the helper first puts a clsact
# qdisc and a matchall filter on ipv0's ingress where the start puts its own,
# so tc's ct action cannot be added and the start writes the stateless reply
# rules instead.
# start_on_ipvlan [OCCUPY]: starts the helper and the container; fails when the
# helper cannot make the interface. The helper is tried three times, since
# rootless podman 4.9 can fail to set up its network namespace ("failed to
# mount runtime directory for rootless netns").
start_on_ipvlan() {
    "$ENGINE" rm -f "$NAME" >/dev/null 2>&1
    "$ENGINE" rm -f "$NAME-ipvlan" >/dev/null 2>&1
    tries=1
    # The helper's own shell expands $OCCUPY.
    # shellcheck disable=SC2016
    until "$ENGINE" run -d --name "$NAME-ipvlan" --network "$NET" --cap-add NET_ADMIN -e OCCUPY="${1:-}" "$PROBE" sh -c '
        apk add --no-cache iproute2 iproute2-tc >/dev/null 2>&1 || { echo "no iproute2"; exit 1; }
        { ip link add ipv0 link eth0 type ipvlan mode l2 && ip link set ipv0 up; } || { echo "no ipvlan"; exit 1; }
        if [ -n "$OCCUPY" ]; then
            tc qdisc add dev ipv0 clsact && tc filter add dev ipv0 ingress protocol all prio 1 matchall action ok \
                || { echo "no tc"; exit 1; }
        fi
        echo ready
        exec sleep 7200' >/dev/null; do
        [ "$tries" -lt 3 ] || return 1
        tries=$((tries + 1))
        "$ENGINE" rm -f "$NAME-ipvlan" >/dev/null 2>&1
        sleep 15
    done
    waited=0
    until "$ENGINE" logs "$NAME-ipvlan" 2>&1 | grep -q -E '^(ready|no )' || [ "$waited" -ge 300 ]; do
        sleep 5
        waited=$((waited + 5))
    done
    "$ENGINE" logs "$NAME-ipvlan" 2>&1 | grep -q '^ready' || return 1
    case ${CGROUP_MODE:-podman} in
        podman) set -- --systemd=always -v "$WORK/journal:/var/log/journal" ;;
        docker) set -- --cgroupns=private --cap-add SYS_ADMIN --tmpfs /run:exec --tmpfs /run/lock --tmpfs /tmp:exec ;;
    esac
    "$ENGINE" run -d --name "$NAME" --network "container:$NAME-ipvlan" "$@" --cap-add NET_ADMIN --cap-add NET_RAW \
        --ulimit core=-1 -v "$WORK/appdata:/unifios" -e UOS_VERSION="$VERSION" -e UNIFIOS_ALLOW_DOWNGRADE="${ALLOW_DOWNGRADE:-}" \
        -e UNIFIOS_DEBIAN_UPDATES=none -e UNIFIOS_COLOR="${COLOR:-never}" "$TAG" >/dev/null
}

# A container that stays on the test network through both ipvlan starts keeps
# rootless podman's network namespace in place between them.
"$ENGINE" run -d --name "$NAME-keeper" --network "$NET" "$PROBE" sleep 7200 >/dev/null
remove_container
COLOR=always
if start_on_ipvlan && wait_log 'starting UniFi OS Server' 1800 \
    && "$ENGINE" logs "$NAME" 2>&1 | grep -q 'ipv0 (ipvlan) can already be tracked .* so tc.s ct action tracks them again' \
    && "$ENGINE" exec "$NAME-ipvlan" tc filter show dev ipv0 ingress 2>/dev/null | grep -q 'ct zone 0 pipe'; then
    result PASS "on an ipvlan interface, the start adds tc's ct action to its ingress" \
        "$("$ENGINE" exec "$NAME-ipvlan" tc filter show dev ipv0 ingress 2>/dev/null | grep -E 'matchall|action order' | tr '\n' ' ')"
else
    result FAIL "on an ipvlan interface, the start adds tc's ct action to its ingress" \
        "$("$ENGINE" logs "$NAME-ipvlan" 2>&1 | tail -n 1); $("$ENGINE" logs "$NAME" 2>&1 | grep -E 'firewall|unifios: error' | tail -n 2 | tr '\n' ' ')"
fi

escape=$(printf '\033')
if "$ENGINE" logs "$NAME" 2>&1 | grep -q 'docker-unifios ' \
    && "$ENGINE" logs "$NAME" 2>&1 | grep -q -F '| |_| || | | |' \
    && "$ENGINE" logs "$NAME" 2>&1 | grep -q "${escape}\[32munifios: firewall: inbound"; then
    result PASS "with UNIFIOS_COLOR=always, the start writes the banner and colors its lines" "the wordmark, the name, and the firewall line in green"
else
    result FAIL "with UNIFIOS_COLOR=always, the start writes the banner and colors its lines" \
        "$("$ENGINE" logs "$NAME" 2>&1 | head -n 8 | tr '\n' ' ' | cut -c1-300)"
fi

# color_probe [run options]: starts the image with UNIFIOS_COLOR=auto and a
# version below the floor, which stops the start right after the banner, and
# prints what it wrote.
color_probe() {
    "$ENGINE" rm -f -v "$NAME-color" >/dev/null 2>&1
    "$ENGINE" run -d "$@" --name "$NAME-color" --network none -e UOS_VERSION=1.2.3 -e UNIFIOS_COLOR=auto "$TAG" >/dev/null || return 1
    "$ENGINE" wait "$NAME-color" >/dev/null 2>&1
    "$ENGINE" logs "$NAME-color" 2>&1
}
with_tty=$(color_probe -t)
without_tty=$(color_probe)
"$ENGINE" rm -f -v "$NAME-color" >/dev/null 2>&1
if printf '%s\n' "$with_tty" | grep -q "${escape}\[31munifios: error: " \
    && printf '%s\n' "$without_tty" | grep -q '^unifios: error: ' \
    && ! printf '%s\n' "$without_tty" | grep -q "$escape"; then
    result PASS "with UNIFIOS_COLOR=auto, the start colors its lines only on a terminal" "the error in red with -t, plain without"
else
    result FAIL "with UNIFIOS_COLOR=auto, the start colors its lines only on a terminal" \
        "with -t: $(printf '%s\n' "$with_tty" | grep 'error' | head -n 1 | cat -v | cut -c1-160); without: $(printf '%s\n' "$without_tty" | grep 'error' | head -n 1 | cat -v | cut -c1-160)"
fi

remove_container
COLOR=""
if start_on_ipvlan occupy && wait_log 'starting UniFi OS Server' 1800 \
    && "$ENGINE" logs "$NAME" 2>&1 | grep -q 'ipv0 (ipvlan) can already be tracked .* could not be added (ipv0: .*), so replies pass by rule'; then
    result PASS "where tc's ct action cannot be added, the start writes the stateless reply rules" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -oE 'replies pass by rule: .*' | tail -n 1)"
else
    result FAIL "where tc's ct action cannot be added, the start writes the stateless reply rules" \
        "$("$ENGINE" logs "$NAME-ipvlan" 2>&1 | tail -n 1); $("$ENGINE" logs "$NAME" 2>&1 | grep -E 'firewall|^unifios: error' | tail -n 2 | tr '\n' ' ')"
fi
wait_systemd 900 || result FAIL "systemd settles in a final state with the stateless reply rules" "'$state' after $waited s"
reply=$("$ENGINE" exec "$NAME" curl -s -m 30 -o /dev/null -w '%{http_code}' https://fw-download.ubnt.com/ 2>/dev/null)
case $reply in
    [1-5][0-9][0-9]) result PASS "with the stateless reply rules, UniFi OS gets replies from outside" "HTTP $reply from fw-download.ubnt.com" ;;
    *) result FAIL "with the stateless reply rules, UniFi OS gets replies from outside" "curl returned '${reply:-nothing}'" ;;
esac
waited=0
while [ "$waited" -lt 600 ]; do
    case $("$ENGINE" exec "$NAME" curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1/api/ping 2>/dev/null) in 2??) break ;; esac
    sleep 15
    waited=$((waited + 15))
done
firewall=$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios: firewall: inbound' | tail -n 1)
allowed_tcp=$(printf '%s\n' "$firewall" | sed -n 's/.*inbound tcp \(.*\) and udp .*/\1/p' | tr -d ',')
closed=""
for port in $("$ENGINE" exec "$NAME" ss -H -ltn 2>/dev/null | awk '{print $4}' \
    | grep -v -E '^(127\.|\[::1\]|\[::ffff:127\.)' | sed 's/.*://' | sort -un); do
    case " $allowed_tcp " in *" $port "*) ;; *) closed=$port; break ;; esac
done
address=$("$ENGINE" inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$NAME-ipvlan")
if [ -n "$closed" ] && probe "$address" 443 && ! probe "$address" "$closed"; then
    result PASS "with the stateless reply rules, a new connection still opens only on a published port" "443 is open; $closed dropped"
else
    result FAIL "with the stateless reply rules, a new connection still opens only on a published port" \
        "unpublished port '${closed:-none found}'; 443 $(probe "$address" 443 && echo open || echo silent)"
fi
"$ENGINE" rm -f "$NAME" >/dev/null 2>&1
"$ENGINE" rm -f "$NAME-ipvlan" >/dev/null 2>&1
"$ENGINE" rm -f "$NAME-keeper" >/dev/null 2>&1

# UOS_VERSION=live. With Ubiquiti's community site blocked, the start logs
# three warnings and installs the catalog's newest; with the site open, it
# names the newest release Ubiquiti's posts list.
VERSION=live
BLOCK_COMMUNITY=true
start || { result FAIL "container starts with UOS_VERSION=live" "$ENGINE run failed"; exit 1; }
warned=0
if wait_log 'starting UniFi OS Server' 1800; then
    warned=$("$ENGINE" logs "$NAME" 2>&1 | grep -c -E "^unifios: warning: (UOS_VERSION is live, but Ubiquiti's release posts could not be read|installing UniFi OS Server .*, the newest this image's catalog lists|the next start looks the release posts up again)")
fi
if [ "$warned" -eq 3 ]; then
    result PASS "with Ubiquiti's release posts blocked, UOS_VERSION=live warns and installs the catalog's newest" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios: (warning: installing|starting UniFi OS Server)' | tr '\n' ' ' | cut -c1-300)"
else
    result FAIL "with Ubiquiti's release posts blocked, UOS_VERSION=live warns and installs the catalog's newest" \
        "$warned of 3 warning lines; $("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi
remove_container
BLOCK_COMMUNITY=""
start || { result FAIL "container starts with UOS_VERSION=live and the site open" "$ENGINE run failed"; exit 1; }
if wait_log 'starting UniFi OS Server' 1800 \
    && "$ENGINE" logs "$NAME" 2>&1 | grep -q "^unifios: UOS_VERSION is live: Ubiquiti's release posts name UniFi OS Server"; then
    result PASS "UOS_VERSION=live reads Ubiquiti's release posts at the start" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E "UOS_VERSION is live|starting UniFi OS Server" | tr '\n' ' ' | cut -c1-300)"
else
    result FAIL "UOS_VERSION=live reads Ubiquiti's release posts at the start" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | grep -E 'live|warning|error' | tail -n 3 | tr '\n' ' ')"
fi
remove_container

echo "RESULT $FAILED failed"
[ "$FAILED" -eq 0 ]
