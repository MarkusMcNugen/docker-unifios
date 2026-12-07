#!/bin/sh
# Classic controller import test of the docker-unifios image: run UniFi
# Network Application 7.2.92 on its own (jacobalberty's image, pinned by
# digest) with no network, set up its admin through its own setup commands,
# add a network through its api and a USG to its database, and have it make a
# backup. Then start UniFi OS Server TO (default 6.0.24) with that backup in
# appdata/import and check that the start reads the USG from it, that setup is
# offered the backup, that the manager puts it where UniFi Core restores it
# from and lets appdata/import's copy go, and that setup's restore, sent as
# setup's Finish sends it, brings back the network and the USG with the owner
# setup names, which the manager then records.
# Prints PASS, FAIL and INFO lines; the containers, the test network, the
# image and the work folder are removed on every exit path.
# A wait that passes its bound is a FAIL: 600 s for the classic controller,
# 1800 s for an unpack, 900 s for UniFi OS and for the restore, 600 s for the
# owner's sign-in after it.
#
# usage: sh classic-import.sh SOURCE.tar.gz [TO]
# ENGINE is podman (default) or docker; WORK_BASE is the folder the work
# folder is made in (default /data); CGROUP_MODE is podman (default) or
# docker, as in first-boot.sh.
set -u
TARBALL=${1:?usage: sh classic-import.sh SOURCE.tar.gz [TO]}
TO=${2:-6.0.24}
ENGINE=${ENGINE:-podman}
WORK_BASE=${WORK_BASE:-/data}
WORK=$WORK_BASE/unifios-classic-$$
NAME=unifios-classic-$$
TAG=localhost/unifios:classic-$$
NET=unifios-classic-net-$$
CLASSIC=docker.io/jacobalberty/unifi:v7.2.92@sha256:536d2e8ad89d367b4ba825e64772a5de497eb8dde72279c9bb8c379a9db43915
FAILED=0

case $ENGINE in podman | docker) ;; *) echo "ENGINE is podman or docker" >&2; exit 2 ;; esac
[ -d "$WORK_BASE" ] || { echo "WORK_BASE $WORK_BASE is not a folder" >&2; exit 2; }

cleanup() {
    # One name per call: podman removes nothing when any name it is given is
    # unknown.
    for name in "$NAME" "$NAME-classic"; do
        "$ENGINE" rm -f -v "$name" >/dev/null 2>&1
    done
    "$ENGINE" network rm "$NET" >/dev/null 2>&1
    "$ENGINE" rmi -f "$TAG" >/dev/null 2>&1
    [ "$ENGINE" = podman ] && podman unshare rm -rf "$WORK" 2>/dev/null
    rm -rf "$WORK" 2>/dev/null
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

# wait_ping SECONDS: waits for UniFi OS to answer /api/ping with a 2xx.
wait_ping() {
    waited=0
    while [ "$waited" -lt "$1" ]; do
        ping=$("$ENGINE" exec "$NAME" curl -sk -m 10 -o /dev/null -w '%{http_code}' https://127.0.0.1/api/ping 2>/dev/null)
        case $ping in 2??) return 0 ;; esac
        sleep 15
        waited=$((waited + 15))
    done
    return 1
}

# classic PATH [CURL ARGUMENT...]: calls the classic controller at PATH from
# inside its container, keeping its session in the container's
# /tmp/classic.jar; prints the answer's body.
classic() {
    path=$1
    shift
    "$ENGINE" exec "$NAME-classic" curl -sk -m 60 -b /tmp/classic.jar -c /tmp/classic.jar \
        -H 'Content-Type: application/json' "$@" "https://127.0.0.1:8443$path" 2>&1
}

# ok TEXT: whether a classic controller answer reports success.
ok() {
    printf '%s\n' "$1" | grep -q -E '"rc" *: *"ok"'
}

# as_owner COMMAND: runs a host command on files the container's root owns,
# which under rootless podman belong to a mapped user.
as_owner() {
    if [ "$ENGINE" = podman ]; then podman unshare "$@"; else "$@"; fi
}

# record: prints appdata's adopted-device record without its spacing.
record() {
    as_owner cat "$WORK/appdata/adopted-devices.json" 2>/dev/null | tr -d ' \n'
}

# count COLLECTION QUERY: how many documents in UniFi Network's database match.
count() {
    "$ENGINE" exec "$NAME" /usr/bin/mongo --quiet --port 27117 ace \
        --eval "print(db.$1.count($2))" 2>/dev/null
}

mkdir -p "$WORK/src" "$WORK/appdata/import" "$WORK/journal" && tar -xzf "$TARBALL" -C "$WORK/src" || exit 1
echo "INFO source $(sha256sum "$TARBALL")"
if [ "$ENGINE" = podman ]; then set -- --format docker; else set --; fi
if "$ENGINE" build "$@" -q -t "$TAG" "$WORK/src" >/dev/null 2>"$WORK/build.err"; then
    result PASS "image builds" "$("$ENGINE" image inspect -f '{{.Size}}' "$TAG") bytes"
else
    result FAIL "image builds" "$(tail -n 5 "$WORK/build.err" | tr '\n' ' ')"
    exit 1
fi
"$ENGINE" network create "$NET" >/dev/null || { result FAIL "test network is created" "$ENGINE network create failed"; exit 1; }

"$ENGINE" run -d --name "$NAME-classic" --network none "$CLASSIC" >/dev/null \
    || { result FAIL "UniFi Network 7.2.92 on its own starts" "$ENGINE run failed"; exit 1; }
up="" waited=0
while [ "$waited" -lt 600 ]; do
    up=$(classic /status)
    case $up in *'"up":true'*) break ;; esac
    sleep 10
    waited=$((waited + 10))
done
classic_password="Aa1-$(openssl rand -hex 16)"
made=$(classic /api/cmd/sitemgr \
    --data "{\"cmd\":\"add-default-admin\",\"name\":\"tester\",\"email\":\"tester@example.invalid\",\"x_password\":\"$classic_password\"}")
installed=$(classic /api/cmd/system --data '{"cmd":"set-installed"}')
login=$(classic /api/login --data "{\"username\":\"tester\",\"password\":\"$classic_password\"}")
if ok "$made" && ok "$installed" && ok "$login"; then
    result PASS "UniFi Network 7.2.92 on its own sets up its admin through its setup commands" "up after about $waited s"
else
    result FAIL "UniFi Network 7.2.92 on its own sets up its admin through its setup commands" \
        "status '$up'; add-default-admin '$made'; set-installed '$installed'; login '$login'"
fi
# awk reads $6 and $7 itself.
# shellcheck disable=SC2016
csrf=$("$ENGINE" exec "$NAME-classic" awk '$6 == "csrf_token" {print $7}' /tmp/classic.jar 2>/dev/null)
added=$(classic /api/s/default/rest/networkconf -H "X-Csrf-Token: $csrf" \
    --data '{"name":"classic-test","purpose":"vlan-only","vlan_enabled":true,"vlan":"78"}')
"$ENGINE" exec "$NAME-classic" mongo --quiet --port 27117 ace \
    --eval 'db.device.insert({mac: "02:00:00:00:00:02", model: "UGW3", type: "ugw", name: "classic-test-gateway", adopted: true})' >/dev/null 2>&1
backup=$(classic /api/s/default/cmd/backup -H "X-Csrf-Token: $csrf" --data '{"cmd":"backup","days":0}')
url=$(printf '%s\n' "$backup" | sed -n 's/.*"url" *: *"\([^"]*\)".*/\1/p' | head -n 1)
fetched=""
if [ -n "$url" ]; then
    fetched=$("$ENGINE" exec "$NAME-classic" curl -sk -m 300 -b /tmp/classic.jar -o /tmp/classic.unf -w '%{http_code}' \
        "https://127.0.0.1:8443$url" 2>&1)
fi
"$ENGINE" cp "$NAME-classic:/tmp/classic.unf" "$WORK/appdata/import/controller.unf" >/dev/null 2>&1
if ok "$added" && [ "$fetched" = 200 ] && [ -s "$WORK/appdata/import/controller.unf" ]; then
    result PASS "UniFi Network 7.2.92 on its own makes a backup holding a network and a USG" \
        "$url, $(wc -c <"$WORK/appdata/import/controller.unf") bytes"
else
    result FAIL "UniFi Network 7.2.92 on its own makes a backup holding a network and a USG" \
        "network '$(printf '%s' "$added" | cut -c1-200)'; backup '$(printf '%s' "$backup" | cut -c1-200)'; HTTP '$fetched'"
fi
"$ENGINE" rm -f -v "$NAME-classic" >/dev/null 2>&1

case ${CGROUP_MODE:-podman} in
    podman) set -- --systemd=always -v "$WORK/journal:/var/log/journal" ;;
    docker) set -- --cgroupns=private --cap-add SYS_ADMIN --tmpfs /run:exec --tmpfs /run/lock --tmpfs /tmp:exec ;;
    *) echo "CGROUP_MODE is podman or docker" >&2; exit 2 ;;
esac
# Tried three times, since rootless podman 4.9 can fail to set up its network
# namespace ("failed to mount runtime directory for rootless netns").
tries=1
until "$ENGINE" run -d --name "$NAME" --hostname unifios-test --network "$NET" "$@" --cap-add NET_ADMIN --cap-add NET_RAW \
    -v "$WORK/appdata:/unifios" -e UOS_VERSION="$TO" -e UNIFIOS_COLOR=never "$TAG" >/dev/null; do
    [ "$tries" -lt 3 ] || { result FAIL "UniFi OS Server $TO starts with the backup waiting" "$ENGINE run failed $tries times"; exit 1; }
    tries=$((tries + 1))
    "$ENGINE" rm -f "$NAME" >/dev/null 2>&1
    sleep 15
done
if wait_log 'waiting to be imported, .*, lists adopted UGW3' 600; then
    result PASS "a start reads the USG in the 7.2.92 backup waiting in appdata/import" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'waiting to be imported' | tail -n 1)"
else
    result FAIL "a start reads the USG in the 7.2.92 backup waiting in appdata/import" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi

offered="" staged="" waited=0
if wait_log "starting UniFi OS Server $TO" 1800 && wait_ping 900; then
    waited=0
    while [ "$waited" -lt 600 ]; do
        offered=$("$ENGINE" exec "$NAME" curl -sk -m 60 https://127.0.0.1/api/backup/setup/has-legacy-net 2>&1)
        case $offered in *hasLegacyNet*) break ;; esac
        sleep 15
        waited=$((waited + 15))
    done
    staged=$("$ENGINE" exec "$NAME" curl -sk -m 700 -X POST -H 'Content-Type: application/json' --data '{}' \
        https://127.0.0.1/api/backup/setup/legacy-net-backup 2>&1)
fi
case $offered in
    *'"hasLegacyNet":true'*) result PASS "setup is offered the 7.2.92 backup" "$offered" ;;
    *) result FAIL "setup is offered the 7.2.92 backup" "'$offered' after $waited s" ;;
esac
stage=/data/unifi-core/uploads/extracted-backup-legacy-net-migration/backup
if printf '%s\n' "$staged" | grep -q '"backupCreated":true' \
    && "$ENGINE" exec "$NAME" grep -q -E '"network": *"7\.2\.92"' "$stage/package-versions.json" \
    && ! as_owner test -e "$WORK/appdata/import/controller.unf"; then
    result PASS "the manager puts the 7.2.92 backup where UniFi Core restores it from and lets appdata/import's copy go" \
        "$("$ENGINE" exec "$NAME" cat "$stage/package-versions.json" "$stage/metadata.json" 2>&1 | tr -d ' \n')"
else
    result FAIL "the manager puts the 7.2.92 backup where UniFi Core restores it from and lets appdata/import's copy go" \
        "'$staged'; $("$ENGINE" exec "$NAME" journalctl -u unifios-manager --no-pager 2>/dev/null | grep -E 'legacy|import' | tail -n 2 | tr '\n' ' ')"
fi

# The body setup's Finish sends, with a local owner in place of a UI account.
owner_password="Aa1-$(openssl rand -hex 16)"
restored=$("$ENGINE" exec "$NAME" curl -sk -m 120 -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' \
    --data "{\"restoreSettings\":true,\"migrateLocalAdmins\":true,\"setupData\":{\"name\":\"unifios-test\",\"username\":\"owner\",\"password\":\"$owner_password\",\"timezone\":\"UTC\"}}" \
    https://127.0.0.1/api/backup/setup/restore/legacy-net-migration 2>&1)
networks="" gateways="" waited=0
while [ "$waited" -lt 900 ]; do
    networks=$(count networkconf '{name: "classic-test"}')
    gateways=$(count device '{model: "UGW3", name: "classic-test-gateway"}')
    [ "$networks" = 1 ] && [ "$gateways" = 1 ] && break
    sleep 15
    waited=$((waited + 15))
done
if [ "$restored" = 202 ] && [ "$networks" = 1 ] && [ "$gateways" = 1 ]; then
    result PASS "setup's restore brings back the 7.2.92 network and USG" "restore HTTP $restored; both after about $waited s"
else
    result FAIL "setup's restore brings back the 7.2.92 network and USG" \
        "restore HTTP '$restored', networks '$networks', gateways '$gateways' after $waited s; $("$ENGINE" exec "$NAME" journalctl -u unifi-core --no-pager 2>/dev/null | grep -i -E 'restore|import' | tail -n 3 | tr '\n' ' ' | cut -c1-400)"
fi
# Sign-in is tried once a minute until it works or 600 s pass.
signed="" waited=0
while [ "$waited" -lt 600 ]; do
    signed=$("$ENGINE" exec "$NAME" curl -sk -m 60 -w '\n%{http_code}' -H 'Content-Type: application/json' \
        --data "{\"username\":\"owner\",\"password\":\"$owner_password\"}" https://127.0.0.1/api/auth/login 2>&1)
    [ "$(printf '%s\n' "$signed" | tail -n 1)" = 200 ] && break
    sleep 60
    waited=$((waited + 60))
done
if [ "$(printf '%s\n' "$signed" | tail -n 1)" = 200 ]; then
    result PASS "the owner setup names signs in after the restore" "after about $waited s"
else
    result FAIL "the owner setup names signs in after the restore" \
        "after $waited s: '$(printf '%s' "$signed" | tr '\n' ' ' | cut -c1-200)'; progress $("$ENGINE" exec "$NAME" curl -sk -m 30 https://127.0.0.1/api/backup/setup/restore/progress 2>&1 | tr '\n' ' ' | cut -c1-400); system $("$ENGINE" exec "$NAME" curl -sk -m 30 https://127.0.0.1/api/system 2>&1 | tr '\n' ' ' | cut -c1-200)"
fi
waited=0
while [ "$waited" -lt 300 ] && ! record | grep -q '"UGW3"'; do
    sleep 10
    waited=$((waited + 10))
done
if record | grep -q '"UGW3"'; then
    result PASS "the manager records the restored USG" "$(record)"
else
    result FAIL "the manager records the restored USG" "'$(record)' after $waited s"
fi

echo "RESULT $FAILED failed"
[ "$FAILED" -eq 0 ]
