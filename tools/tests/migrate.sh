#!/bin/sh
# Migration test of the docker-unifios image: install UniFi OS Server FROM
# (default 5.1.42, a bullseye build), set up a local owner and add a network
# to UniFi Network, then recreate the container set to TO (default
# 6.0.27, a trixie build) over the same appdata, and check that the build
# starts, that systemd has no failed unit, that the journal still has a
# line written on FROM, that the owner still signs in and that UniFi Network
# replies with the network kept. INFO lines report the
# trixie migration's traces: the image entrypoint's lines, whether
# /persistent/.migrated60 is written, the dpkg cache folders, UniFi
# Network's version before and after, and what a restart afterwards repeats.
# On TO it then checks the adopted-device record: that the UOS Server Manager
# writes it from UniFi Network's database, that a gateway model added to the
# database is recorded as the container stops, and that a start reads the
# adopted devices from a backup UniFi Network makes, both waiting in
# appdata/import and as the newest automatic backup. Last, a fresh install
# with that backup in appdata/import, its installers kept, goes through
# setup's legacy import: setup must be offered the backup, the manager must
# put it where UniFi Core restores it from and let appdata/import's copy go,
# and the restore must bring back the backup's gateway, which the manager then
# records; the local owner's sign-in after it is reported in an INFO line,
# since setup's import signs its owner in through a UI account.
# Prints PASS, FAIL and INFO lines; the container, the test network, the
# image and the work folder are removed on every exit path.
# A wait that passes its bound is a FAIL: 1800 s for an unpack, 900 s for
# systemd, 900 s for UniFi OS and UniFi Network to reply and for setup's
# restore.
#
# usage: sh migrate.sh SOURCE.tar.gz [FROM] [TO]
# FROM_URL is the address of FROM's installer on Ubiquiti's servers, needed
# for a FROM the catalog does not list; the default is 5.1.42's for x64.
# IMAGE is as in first-boot.sh.
# ENGINE is podman (default) or docker; WORK_BASE is the folder the work
# folder is made in (default /data); CGROUP_MODE is podman (default) or
# docker, as in first-boot.sh.
set -u
TARBALL=${1:?usage: sh migrate.sh SOURCE.tar.gz [FROM] [TO]}
FROM=${2:-5.1.42}
TO=${3:-6.0.27}
FROM_URL=${FROM_URL:-}
if [ "$FROM" = 5.1.42 ] && [ -z "$FROM_URL" ]; then
    FROM_URL=https://fw-download.ubnt.com/data/unifi-os-server/5172-linux-x64-5.1.42-12e9e3cf-8f8b-4e54-928c-76b80a10c8a4.42-x64
fi
ENGINE=${ENGINE:-podman}
WORK_BASE=${WORK_BASE:-/data}
WORK=$WORK_BASE/unifios-migrate-$$
NAME=unifios-migrate-$$
TAG=${IMAGE:-localhost/unifios:migrate-$$}
NET=unifios-migrate-net-$$
FAILED=0

case $ENGINE in podman | docker) ;; *) echo "ENGINE is podman or docker" >&2; exit 2 ;; esac
[ -d "$WORK_BASE" ] || { echo "WORK_BASE $WORK_BASE is not a folder" >&2; exit 2; }

cleanup() {
    "$ENGINE" rm -f "$NAME" >/dev/null 2>&1
    "$ENGINE" network rm "$NET" >/dev/null 2>&1
    [ -n "${IMAGE:-}" ] || "$ENGINE" rmi -f "$TAG" >/dev/null 2>&1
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

# wait_ping SECONDS: waits for UniFi OS to reply to /api/ping with a 2xx.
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

# start VERSION: starts the container with UOS_VERSION set to VERSION, FROM's
# installer taken from FROM_URL if that is set, and the cgroup tree as
# CGROUP_MODE sets it up.
start() {
    version=$1
    case ${CGROUP_MODE:-podman} in
        podman) set -- --systemd=always -v "$WORK/journal:/var/log/journal" ;;
        docker) set -- --cgroupns=private --cap-add SYS_ADMIN --tmpfs /run:exec --tmpfs /run/lock --tmpfs /tmp:exec ;;
        *) echo "CGROUP_MODE is podman or docker" >&2; return 1 ;;
    esac
    if [ "$version" = "$FROM" ] && [ -n "$FROM_URL" ]; then
        set -- "$@" -e UOS_INSTALLER_URL="$FROM_URL"
    fi
    # Tried three times, since rootless podman 4.9 can fail to set up its
    # network namespace ("failed to mount runtime directory for rootless netns").
    tries=1
    until "$ENGINE" run -d --name "$NAME" --hostname unifios-test --network "$NET" "$@" --cap-add NET_ADMIN --cap-add NET_RAW \
        -v "$WORK/appdata:/unifios" -e UOS_VERSION="$version" -e UNIFIOS_COLOR=never "$TAG" >/dev/null; do
        [ "$tries" -lt 3 ] || return 1
        tries=$((tries + 1))
        "$ENGINE" rm -f "$NAME" >/dev/null 2>&1
        sleep 15
    done
}

# remove_container: stops the container as Docker and Unraid stop one,
# giving systemd 120 s to close UniFi OS, then removes it.
remove_container() {
    "$ENGINE" stop -t 120 "$NAME" >/dev/null 2>&1
    "$ENGINE" rm -f "$NAME" >/dev/null 2>&1
}

# sign_in: signs the owner in, keeping the session in the container's
# /tmp/migrate.jar and the CSRF token in $csrf; fails without a token.
sign_in() {
    login=$("$ENGINE" exec "$NAME" curl -sk -m 60 -c /tmp/migrate.jar -D - -o /dev/null -H 'Content-Type: application/json' \
        --data "{\"username\":\"tester\",\"password\":\"$owner_password\"}" https://127.0.0.1/api/auth/login 2>&1)
    csrf=$(printf '%s\n' "$login" | tr -d '\r' | sed -n 's/^[Xx]-[Cc][Ss][Rr][Ff]-[Tt][Oo][Kk][Ee][Nn]: *//p' | tail -n 1)
    [ -n "$csrf" ]
}

# network METHOD PATH [CURL ARGUMENT...]: calls UniFi Network at PATH as the
# signed-in owner; prints the reply's body, then its HTTP status on a line
# of its own.
network() {
    method=$1
    path=$2
    shift 2
    "$ENGINE" exec "$NAME" curl -sk -m 60 -b /tmp/migrate.jar -X "$method" -H "X-CSRF-Token: $csrf" \
        -H 'Content-Type: application/json' -w '\n%{http_code}' "$@" "https://127.0.0.1/proxy/network$path" 2>&1
}

# wait_network SECONDS: waits for UniFi Network to list its sites.
wait_network() {
    waited=0
    while [ "$waited" -lt "$1" ]; do
        [ "$(network GET /api/self/sites | tail -n 1)" = 200 ] && return 0
        sleep 15
        waited=$((waited + 15))
    done
    return 1
}

# marker_kept: whether the container's journal still has the line this run
# wrote on FROM.
marker_kept() {
    [ "$("$ENGINE" exec "$NAME" journalctl -t unifios-test --no-pager -q 2>/dev/null | grep -c "journal marker $$")" -gt 0 ]
}

# traces LABEL: prints the trixie migration's traces as INFO lines.
traces() {
    "$ENGINE" logs "$NAME" 2>&1 | grep -E 'Trixie migration|starting UniFi OS Server' | sed "s/^/INFO $1 log: /"
    # dpkg-query's format field, expanded by dpkg-query.
    # shellcheck disable=SC2016
    "$ENGINE" exec "$NAME" sh -c 'echo "unifi $(dpkg-query -W -f "\${Version}" unifi 2>&1)";
        echo "/persistent/.config/version: $(cat /persistent/.config/version 2>&1)";
        ls -la /persistent/.migrated60 /persistent/migrate60 2>&1; ls -la /persistent/dpkg /persistent/dpkg/* 2>&1;
        systemctl --failed --no-legend --plain 2>&1' 2>&1 | sed "s/^/INFO $1: /"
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

start "$FROM" || { result FAIL "container starts with $FROM" "$ENGINE run failed"; exit 1; }
if wait_log "starting UniFi OS Server $FROM" 1800; then
    result PASS "UniFi OS Server $FROM unpacks and starts" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'unpacked:' | tail -n 1)"
else
    result FAIL "UniFi OS Server $FROM unpacks and starts" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
    exit 1
fi
wait_systemd 900 || result FAIL "systemd settles in a final state on $FROM" "'$state' after $waited s"
if ! wait_ping 900; then
    result FAIL "UniFi OS $FROM replies to /api/ping" "HTTP ${ping:-none} after $waited s"
    exit 1
fi
owner_password="Aa1-$(openssl rand -hex 16)"
setup=$("$ENGINE" exec "$NAME" curl -sk -m 300 -w '\n%{http_code}' -H 'Content-Type: application/json' \
    --data "{\"name\":\"unifios-test\",\"username\":\"tester\",\"password\":\"$owner_password\",\"timezone\":\"UTC\",\"updateFirmware\":false}" \
    https://127.0.0.1/api/setup 2>&1)
if [ "$(printf '%s\n' "$setup" | tail -n 1)" = 200 ] && sign_in; then
    result PASS "UniFi OS $FROM sets up a local owner, who signs in" "setup HTTP 200"
else
    result FAIL "UniFi OS $FROM sets up a local owner, who signs in" "$(printf '%s\n' "$setup" | tail -n 3 | tr '\n' ' ')"
    exit 1
fi
if ! wait_network 900; then
    result FAIL "UniFi Network replies on $FROM" "no 200 from /proxy/network/api/self/sites after $waited s"
    exit 1
fi
added=$(network POST /api/s/default/rest/networkconf \
    --data '{"name":"migrate-test","purpose":"vlan-only","vlan_enabled":true,"vlan":"77"}')
if [ "$(printf '%s\n' "$added" | tail -n 1)" = 200 ]; then
    result PASS "UniFi Network on $FROM takes a network the test adds" "migrate-test, VLAN 77"
else
    result FAIL "UniFi Network on $FROM takes a network the test adds" "$(printf '%s\n' "$added" | tr '\n' ' ' | cut -c1-300)"
fi
echo "INFO on $FROM, the manager's device reads: $("$ENGINE" exec "$NAME" journalctl -u unifios-manager --no-pager 2>/dev/null | grep -E 'adopted' | tail -n 2 | tr '\n' ' ')"
echo "unifios-test journal marker $$" | "$ENGINE" exec -i "$NAME" systemd-cat -t unifios-test
traces "on $FROM"

remove_container
start "$TO" || { result FAIL "container starts with $TO" "$ENGINE run failed"; exit 1; }
if wait_log "starting UniFi OS Server $TO" 1800; then
    result PASS "a recreate asking for $TO unpacks and starts over $FROM's data" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'unpacked:' | tail -n 1)"
else
    result FAIL "a recreate asking for $TO unpacks and starts over $FROM's data" "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
    exit 1
fi
wait_systemd 900
if [ "$state" = running ]; then
    result PASS "systemd on $TO runs with no failed unit" "running after about $waited s"
else
    result FAIL "systemd on $TO runs with no failed unit" \
        "'$state' after $waited s; $("$ENGINE" exec "$NAME" systemctl --failed --no-legend --plain 2>&1 | tr '\n' ' ')"
fi
if marker_kept; then
    result PASS "the persistent journal keeps what was logged on $FROM" "the marker line written on $FROM is there"
else
    result FAIL "the persistent journal keeps what was logged on $FROM" \
        "the marker line is gone; $("$ENGINE" exec "$NAME" journalctl --no-pager -q -o short-iso 2>/dev/null | head -n 1)"
fi
if wait_ping 900 && sign_in; then
    result PASS "the owner set up on $FROM signs in on $TO" "ping HTTP $ping"
else
    result FAIL "the owner set up on $FROM signs in on $TO" "ping HTTP ${ping:-none}; $(printf '%s\n' "${login:-}" | head -n 1)"
fi
if wait_network 900; then
    result PASS "UniFi Network replies on $TO" "sites HTTP 200 after about $waited s"
    if network GET /api/s/default/rest/networkconf | grep -q '"name" *: *"migrate-test"'; then
        result PASS "the network added on $FROM is kept on $TO" "migrate-test"
    else
        result FAIL "the network added on $FROM is kept on $TO" "$(network GET /api/s/default/rest/networkconf | tr '\n' ' ' | cut -c1-300)"
    fi
else
    result FAIL "UniFi Network replies on $TO" "no 200 from /proxy/network/api/self/sites after $waited s"
fi
traces "on $TO"

"$ENGINE" restart -t 120 "$NAME" >/dev/null 2>&1
wait_systemd 900 || echo "INFO systemd after a restart on $TO: '$state' after $waited s"
traces "after a restart on $TO"

# as_owner COMMAND: runs a host command on files the container's root owns,
# which under rootless podman belong to a mapped user.
as_owner() {
    if [ "$ENGINE" = podman ] && [ "$(id -u)" -ne 0 ]; then podman unshare "$@"; else "$@"; fi
}

# record: prints appdata's adopted-device record without its spacing.
record() {
    as_owner cat "$WORK/appdata/adopted-devices.json" 2>/dev/null | tr -d ' \n'
}

waited=0
while [ "$waited" -lt 300 ] && [ -z "$(record)" ]; do
    sleep 10
    waited=$((waited + 10))
done
case $(record) in
    *'"adopted":[]'*)
        result PASS "the UOS Server Manager records UniFi Network's adopted devices" "$(record)" ;;
    *)
        result FAIL "the UOS Server Manager records UniFi Network's adopted devices" \
            "'$(record)' after $waited s; $("$ENGINE" exec "$NAME" journalctl -u unifios-manager --no-pager 2>/dev/null | grep -E 'adopted' | tail -n 2 | tr '\n' ' ')" ;;
esac

"$ENGINE" exec "$NAME" /usr/bin/mongo --quiet --port 27117 ace \
    --eval 'db.device.insert({mac: "02:00:00:00:00:01", model: "UGW3", type: "ugw", name: "unifios-test-gateway", adopted: true})' >/dev/null 2>&1
"$ENGINE" stop -t 120 "$NAME" >/dev/null 2>&1
case $(record) in
    *'"UGW3"'*)
        result PASS "a gateway added to UniFi Network's database is recorded as the container stops" "$(record)" ;;
    *)
        result FAIL "a gateway added to UniFi Network's database is recorded as the container stops" "'$(record)'" ;;
esac
"$ENGINE" start "$NAME" >/dev/null 2>&1
wait_systemd 900 || result FAIL "systemd settles in a final state after the gateway is added" "'$state' after $waited s"

backup="" url="" fetched=""
if wait_ping 900 && sign_in && wait_network 900; then
    backup=$(network POST /api/s/default/cmd/backup --data '{"cmd":"backup","days":0}')
    url=$(printf '%s\n' "$backup" | sed -n 's/.*"url" *: *"\([^"]*\)".*/\1/p' | head -n 1)
    [ -n "$url" ] && fetched=$("$ENGINE" exec "$NAME" curl -sk -m 300 -b /tmp/migrate.jar --create-dirs \
        -o /unifios/import/test.unf -w '%{http_code}' "https://127.0.0.1/proxy/network$url" 2>&1)
fi
if [ -n "$url" ] && [ "$fetched" = 200 ]; then
    result PASS "UniFi Network makes a backup into appdata/import" "$url"
else
    result FAIL "UniFi Network makes a backup into appdata/import" \
        "url '$url', HTTP '$fetched'; $(printf '%s\n' "$backup" | tr '\n' ' ' | cut -c1-200)"
fi

remove_container
start "$TO" || { result FAIL "container starts with a backup waiting" "$ENGINE run failed"; exit 1; }
if wait_log 'waiting to be imported, .*, lists adopted UGW3' 600; then
    result PASS "a start reads the devices in the backup waiting in appdata/import" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'waiting to be imported' | tail -n 1)"
else
    result FAIL "a start reads the devices in the backup waiting in appdata/import" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi

remove_container
as_owner sh -c "mkdir -p '$WORK/appdata/data/unifi/data/backup/autobackup' \
    && mv '$WORK/appdata/import/test.unf' '$WORK/appdata/data/unifi/data/backup/autobackup/autobackup_test.unf' \
    && rm -f '$WORK/appdata/adopted-devices.json'"
start "$TO" || { result FAIL "container starts with only an automatic backup" "$ENGINE run failed"; exit 1; }
if wait_log 'no device record yet; the newest automatic backup, .*, lists adopted UGW3' 600; then
    result PASS "with no record, a start reads the devices in the newest automatic backup" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E 'newest automatic backup' | tail -n 1)"
else
    result FAIL "with no record, a start reads the devices in the newest automatic backup" \
        "$("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
fi

# The fresh install: appdata moves aside with its installers kept, and the
# backup waits in the new appdata/import.
remove_container
as_owner sh -c "mkdir -p '$WORK/fresh/import' && mv '$WORK/appdata/cache' '$WORK/fresh/cache' \
    && cp '$WORK/appdata/data/unifi/data/backup/autobackup/autobackup_test.unf' '$WORK/fresh/import/controller.unf' \
    && mv '$WORK/appdata' '$WORK/migrated' && mv '$WORK/fresh' '$WORK/appdata'"
start "$TO" || { result FAIL "a fresh container starts with a backup waiting" "$ENGINE run failed"; exit 1; }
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
    *'"hasLegacyNet":true'*) result PASS "setup is offered the backup waiting in appdata/import" "$offered" ;;
    *) result FAIL "setup is offered the backup waiting in appdata/import" "'$offered' after $waited s" ;;
esac
stage=/data/unifi-core/uploads/extracted-backup-legacy-net-migration/backup
if printf '%s\n' "$staged" | grep -q '"backupCreated":true' \
    && "$ENGINE" exec "$NAME" test -s "$stage/network/network_backup.unf" \
    && "$ENGINE" exec "$NAME" grep -q -E '"network": *"[0-9]+\.[0-9]+\.[0-9]+"' "$stage/package-versions.json" \
    && ! as_owner test -e "$WORK/appdata/import/controller.unf"; then
    result PASS "the manager puts the backup where UniFi Core restores it from and lets appdata/import's copy go" \
        "$("$ENGINE" exec "$NAME" cat "$stage/package-versions.json" "$stage/metadata.json" 2>&1 | tr -d ' \n')"
else
    result FAIL "the manager puts the backup where UniFi Core restores it from and lets appdata/import's copy go" \
        "'$staged'; $("$ENGINE" exec "$NAME" journalctl -u unifios-manager --no-pager 2>/dev/null | grep -E 'legacy|import' | tail -n 2 | tr '\n' ' ')"
fi
# The body setup's Finish sends, with a local owner in place of a UI account.
restored=$("$ENGINE" exec "$NAME" curl -sk -m 120 -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' \
    --data "{\"restoreSettings\":true,\"migrateLocalAdmins\":true,\"setupData\":{\"name\":\"unifios-test\",\"username\":\"tester\",\"password\":\"$owner_password\",\"timezone\":\"UTC\"}}" \
    https://127.0.0.1/api/backup/setup/restore/legacy-net-migration 2>&1)
gateways="" waited=0
while [ "$waited" -lt 900 ]; do
    gateways=$("$ENGINE" exec "$NAME" /usr/bin/mongo --quiet --port 27117 ace \
        --eval 'print(db.device.count({model: "UGW3", name: "unifios-test-gateway"}))' 2>/dev/null)
    [ "$gateways" = 1 ] && break
    sleep 15
    waited=$((waited + 15))
done
if [ "$restored" = 202 ] && [ "$gateways" = 1 ]; then
    result PASS "setup's restore brings back the backup's gateway" "restore HTTP $restored; the gateway after about $waited s"
else
    result FAIL "setup's restore brings back the backup's gateway" \
        "restore HTTP '$restored', gateways '$gateways' after $waited s, running $("$ENGINE" inspect -f '{{.State.Running}}' "$NAME" 2>&1); $("$ENGINE" exec "$NAME" journalctl -u unifi-core --no-pager 2>/dev/null | grep -i -E 'restore|import' | tail -n 3 | tr '\n' ' ' | cut -c1-400)"
fi
# Setup's import signs its owner in through a UI account, which this test
# does not have, so the local owner's sign-in after it is reported, not judged.
echo "INFO the local owner's sign-in after setup's import: $("$ENGINE" exec "$NAME" curl -sk -m 60 -w ' HTTP %{http_code}' \
    -H 'Content-Type: application/json' --data "{\"username\":\"tester\",\"password\":\"$owner_password\"}" \
    https://127.0.0.1/api/auth/login 2>&1 | tr '\n' ' ' | cut -c1-240)"
waited=0
while [ "$waited" -lt 300 ] && ! record | grep -q '"UGW3"'; do
    sleep 10
    waited=$((waited + 10))
done
if record | grep -q '"UGW3"'; then
    result PASS "the manager records the restored gateway" "$(record)"
else
    result FAIL "the manager records the restored gateway" "'$(record)' after $waited s"
fi

echo "RESULT $FAILED failed"
[ "$FAILED" -eq 0 ]
