#!/bin/sh
# Classic controller import test of the docker-unifios image: run UniFi
# Network Application 7.2.92 on its own (jacobalberty's image, pinned by
# digest) with no network, set up its admin through its own setup commands,
# add a network through its api and a USG to its database, and have it make a
# backup. Then start UniFi OS Server TO (default 6.0.24) and restore that
# backup by ROUTE (default import):
#   import    the backup waits in appdata/import; checks that the start reads
#             the USG from it, that setup is offered the backup, that the
#             manager puts it where UniFi Core restores it from and lets
#             appdata/import's copy go, and restores it as setup's Finish does;
#   upload    the backup is uploaded during setup and restored as setup's
#             Restore Backup screen restores it;
#   settings  setup finishes without a backup, and its owner signs in, uploads
#             the backup and restores it as UniFi OS's backup settings do.
# Each route checks that the restore brings back the network and the USG and
# that the manager then records the USG. The owner's sign-in after a restore
# during setup is reported in an INFO line, since setup's restore signs its
# owner in through a UI account.
# Prints PASS, FAIL and INFO lines; the containers, the test network, the
# image and the work folder are removed on every exit path.
# A wait that passes its bound is a FAIL: 600 s for the classic controller,
# 1800 s for an unpack, 900 s for UniFi OS and for the restore, and 1800 s
# for the owner's sign-in after setup on the settings route.
#
# usage: sh classic-import.sh SOURCE.tar.gz [TO] [ROUTE]
# ENGINE is podman (default) or docker; WORK_BASE is the folder the work
# folder is made in (default /data); CGROUP_MODE is podman (default) or
# docker, as in first-boot.sh.
set -u
TARBALL=${1:?usage: sh classic-import.sh SOURCE.tar.gz [TO] [ROUTE]}
TO=${2:-6.0.24}
ROUTE=${3:-import}
ENGINE=${ENGINE:-podman}
WORK_BASE=${WORK_BASE:-/data}
WORK=$WORK_BASE/unifios-classic-$$
NAME=unifios-classic-$$
TAG=localhost/unifios:classic-$$
NET=unifios-classic-net-$$
CLASSIC=docker.io/jacobalberty/unifi:v7.2.92@sha256:536d2e8ad89d367b4ba825e64772a5de497eb8dde72279c9bb8c379a9db43915
FAILED=0

case $ENGINE in podman | docker) ;; *) echo "ENGINE is podman or docker" >&2; exit 2 ;; esac
case $ROUTE in import | upload | settings) ;; *) echo "ROUTE is import, upload or settings" >&2; exit 2 ;; esac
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
# Podman's network is made without aardvark-dns, whose instance left from an
# earlier network leaves a new network's containers with no DNS server. No
# container is looked up by name; each uses the host's resolvers.
if [ "$ENGINE" = podman ]; then set -- --disable-dns; else set --; fi
"$ENGINE" network create "$@" "$NET" >/dev/null || { result FAIL "test network is created" "$ENGINE network create failed"; exit 1; }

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
"$ENGINE" cp "$NAME-classic:/tmp/classic.unf" "$WORK/controller.unf" >/dev/null 2>&1
if ok "$added" && [ "$fetched" = 200 ] && [ -s "$WORK/controller.unf" ]; then
    result PASS "UniFi Network 7.2.92 on its own makes a backup holding a network and a USG" \
        "$url, $(wc -c <"$WORK/controller.unf") bytes"
else
    result FAIL "UniFi Network 7.2.92 on its own makes a backup holding a network and a USG" \
        "network '$(printf '%s' "$added" | cut -c1-200)'; backup '$(printf '%s' "$backup" | cut -c1-200)'; HTTP '$fetched'"
fi
"$ENGINE" rm -f -v "$NAME-classic" >/dev/null 2>&1
if [ "$ROUTE" = import ]; then
    cp "$WORK/controller.unf" "$WORK/appdata/import/controller.unf" \
        || { result FAIL "the 7.2.92 backup is put in appdata/import" "cp failed"; exit 1; }
fi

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
    [ "$tries" -lt 3 ] || { result FAIL "UniFi OS Server $TO starts" "$ENGINE run failed $tries times"; exit 1; }
    tries=$((tries + 1))
    "$ENGINE" rm -f "$NAME" >/dev/null 2>&1
    sleep 15
done
owner_password="Aa1-$(openssl rand -hex 16)"
# login NAME PASSWORD: prints the answer to a sign-in, then its HTTP status.
login() {
    "$ENGINE" exec "$NAME" curl -sk -m 60 -w ' HTTP %{http_code}' -H 'Content-Type: application/json' \
        --data "{\"username\":\"$1\",\"password\":\"$2\"}" https://127.0.0.1/api/auth/login 2>&1 | tr '\n' ' ' | cut -c1-200
}
# uos PATH [CURL ARGUMENT...]: calls UniFi OS at PATH from inside its
# container, keeping its session in the container's /tmp/uos.jar and the
# answer's headers in /tmp/uos.headers; prints the answer's body, then its
# HTTP status on a line of its own.
uos() {
    path=$1
    shift
    "$ENGINE" exec "$NAME" curl -sk -m 300 -b /tmp/uos.jar -c /tmp/uos.jar -D /tmp/uos.headers \
        -w '\nHTTP %{http_code}' "$@" "https://127.0.0.1$path" 2>&1
}
# status TEXT: the HTTP status at the end of what uos printed.
status() {
    printf '%s\n' "$1" | tail -n 1 | cut -d ' ' -f 2
}
# field TEXT NAME: the top-level string NAME of the JSON object in what uos
# printed.
field() {
    printf '%s\n' "$1" | sed '$d' | python3 -I -c 'import json, sys; print(json.load(sys.stdin).get(sys.argv[1], ""))' "$2"
}
# flat TEXT: what uos printed, on one line, for a result's detail.
flat() {
    printf '%s' "$1" | tr '\n' ' ' | cut -c1-400
}
# upload [CURL ARGUMENT...]: uploads the 7.2.92 backup to UniFi OS under the
# name UniFi Network gives a download; prints uos's answer.
upload() {
    unf="network_backup_$(LC_ALL=C date -u +%m.%d.%Y_%I-%M-%p)_v7.2.92.unf"
    "$ENGINE" cp "$WORK/controller.unf" "$NAME:/tmp/$unf" >/dev/null 2>&1
    uos /api/backup/upload "$@" -F "backup=@/tmp/$unf"
}
# took TEXT LABEL: reports whether the upload uos printed gives the backup an
# id and takes it as UniFi Network's; sets id, empty when it does not.
took() {
    id=$(field "$1" id)
    case $(status "$1") in 2??) ;; *) id="" ;; esac
    if [ -n "$id" ] && [ "$(field "$1" backupTarget)" = network ]; then
        result PASS "$2 takes the 7.2.92 backup as UniFi Network's" "$(flat "$1")"
    else
        result FAIL "$2 takes the 7.2.92 backup as UniFi Network's" "'$(flat "$1")'"
        id=""
    fi
}

# Each route restores the backup and leaves the restore's HTTP status in
# restored, empty when no restore was sent.
restore_by_import() {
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
    restored=$("$ENGINE" exec "$NAME" curl -sk -m 120 -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' \
        --data "{\"restoreSettings\":true,\"migrateLocalAdmins\":true,\"setupData\":{\"name\":\"unifios-test\",\"username\":\"owner\",\"password\":\"$owner_password\",\"timezone\":\"UTC\"}}" \
        https://127.0.0.1/api/backup/setup/restore/legacy-net-migration 2>&1)
}

# The restore is sent with the body setup's Restore Backup screen sends for an
# application's backup, with a local owner in place of a UI account.
restore_by_upload() {
    id=""
    if wait_log "starting UniFi OS Server $TO" 1800 && wait_ping 900; then
        took "$(upload)" "setup's upload"
    else
        result FAIL "setup's upload takes the 7.2.92 backup as UniFi Network's" \
            "UniFi OS did not answer after $waited s; $("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
    fi
    [ -n "$id" ] || return 0
    restored=$(status "$(uos "/api/backup/setup/restore/$id" -H 'Content-Type: application/json' \
        --data "{\"restoreSettings\":false,\"setupData\":{\"name\":\"unifios-test\",\"username\":\"owner\",\"password\":\"$owner_password\",\"timezone\":\"UTC\",\"optimizeNetwork\":false,\"sendDiagnostics\":false}}")")
}

# Setup finishes with a local owner and nothing restored, with the body
# first-boot.sh sets its owner up with. The owner's sign-in is tried at once
# and then every 120 s; once signed in, the backup is uploaded and restored
# whole, with the body UniFi OS's backup settings send when every part is
# chosen.
restore_by_settings() {
    id="" setup="" signed_in="" waited=0
    if wait_log "starting UniFi OS Server $TO" 1800 && wait_ping 900; then
        setup=$(uos /api/setup -H 'Content-Type: application/json' \
            --data "{\"name\":\"unifios-test\",\"username\":\"owner\",\"password\":\"$owner_password\",\"timezone\":\"UTC\",\"updateFirmware\":false}")
        waited=0
        while :; do
            # Each sign-in starts from an empty jar, as first-boot.sh's does.
            "$ENGINE" exec "$NAME" rm -f /tmp/uos.jar >/dev/null 2>&1
            signed_in=$(uos /api/auth/login -H 'Content-Type: application/json' \
                --data "{\"username\":\"owner\",\"password\":\"$owner_password\"}")
            if [ "$(status "$signed_in")" = 200 ] || [ "$waited" -ge 1800 ]; then
                break
            fi
            sleep 120
            waited=$((waited + 120))
        done
    fi
    if [ "$(status "$signed_in")" != 200 ]; then
        result FAIL "setup finishes without a backup and its owner signs in" \
            "setup '$(flat "$setup")'; sign-in '$(flat "$signed_in")' after $waited s; $("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
        return 0
    fi
    result PASS "setup finishes without a backup and its owner signs in" \
        "setup HTTP $(status "$setup"); signed in after about $waited s"
    csrf=$("$ENGINE" exec "$NAME" grep -i '^x-csrf-token:' /tmp/uos.headers 2>/dev/null | tail -n 1 | cut -d : -f 2 | tr -d ' \r')
    took "$(upload -H "X-CSRF-Token: $csrf")" "UniFi OS's backup settings"
    [ -n "$id" ] || return 0
    restored=$(status "$(uos "/api/backup/settings/restore/$id" -H "X-CSRF-Token: $csrf" \
        -H 'Content-Type: application/json' --data '{"options":{}}')")
}

restored=""
case $ROUTE in
    import) restore="setup's restore"; restore_by_import ;;
    upload) restore="setup's upload restore"; restore_by_upload ;;
    settings) restore="the restore in UniFi OS's backup settings"; restore_by_settings ;;
esac
networks="" gateways="" waited=0
while [ -n "$restored" ] && [ "$waited" -lt 900 ]; do
    networks=$(count networkconf '{name: "classic-test"}')
    gateways=$(count device '{model: "UGW3", name: "classic-test-gateway"}')
    [ "$networks" = 1 ] && [ "$gateways" = 1 ] && break
    sleep 15
    waited=$((waited + 15))
done
case $restored in 2??) sent=true ;; *) sent=false ;; esac
if [ "$sent" = true ] && [ "$networks" = 1 ] && [ "$gateways" = 1 ]; then
    result PASS "$restore brings back the 7.2.92 network and USG" "restore HTTP $restored; both after about $waited s"
else
    result FAIL "$restore brings back the 7.2.92 network and USG" \
        "restore HTTP '$restored', networks '$networks', gateways '$gateways' after $waited s; $("$ENGINE" exec "$NAME" journalctl -u unifi-core --no-pager 2>/dev/null | grep -i -E 'restore|import' | tail -n 3 | tr '\n' ' ' | cut -c1-400)"
fi
if [ -z "$restored" ]; then
    echo "INFO no restore was sent, so no sign-in is tried"
elif [ "$ROUTE" = settings ]; then
    echo "INFO after the restore, the sign-in of the owner answers: $(login owner "$owner_password")"
    echo "INFO after the restore, the sign-in of the backup's own admin answers: $(login tester "$classic_password")"
else
    # Sign-in after a restore during setup is reported, not judged: setup's
    # new owner and the backup's own admin are each tried after 600 s and
    # again after 1200 s.
    owner_answer="" admin_answer="" waited=0
    while [ "$waited" -lt 1200 ]; do
        sleep 600
        waited=$((waited + 600))
        owner_answer=$(login owner "$owner_password")
        admin_answer=$(login tester "$classic_password")
        case "$owner_answer $admin_answer" in *"HTTP 200"*) break ;; esac
    done
    echo "INFO after $waited s, the sign-in of setup's new owner answers: $owner_answer"
    echo "INFO after $waited s, the sign-in of the backup's own admin answers: $admin_answer"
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
