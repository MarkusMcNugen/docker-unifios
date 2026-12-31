#!/bin/sh
# Classic controller import test of the docker-unifios image: run UniFi
# Network Application 7.2.92 on its own (jacobalberty's image, pinned by
# digest) with no network, set up its admin through its own setup commands,
# add a network through its api and a USG to its database, and have it make a
# backup. Then start UniFi OS Server TO (default 6.0.27) and restore that
# backup by ROUTE (default import):
#   import    the backup waits in appdata/import; checks that the start reads
#             the USG from it, that setup is offered the backup, that the
#             manager puts it where UniFi Core restores it from and lets
#             appdata/import's copy go, and restores it as setup's Finish does;
#   upload    the UI account in UI_ACCOUNT_FILE signs in as setup signs one
#             in, its UniFi Verify push approved within 600 s; the backup is
#             uploaded during setup and restored as setup's Restore Backup
#             screen restores it, setting up a console named unifios-test
#             that stays in the account until it is removed there;
#   settings  setup finishes without a backup, and its owner signs in, uploads
#             the backup and restores it as UniFi OS's backup settings do.
# Each route checks that the restore brings back the network and the USG,
# that the manager then records the USG and has Auto Update for UniFi
# Network off, and, with Auto Update turned on again in UniFi Core's
# firmware.yaml, that the manager restarts UniFi Core to turn it off while
# UniFi Network keeps running. The owner's sign-in after a restore
# during setup is reported in an INFO line, since setup's restore signs its
# owner in through a UI account.
# Prints PASS, FAIL and INFO lines; the containers, the test network, the
# image and the work folder are removed on every exit path.
# A wait that passes its bound is a FAIL: 600 s for the classic controller,
# 1800 s for an unpack, 900 s for UniFi OS and for the restore, 1800 s for
# the owner's sign-in after setup on the settings route, and 600 s each time
# the manager is to turn Auto Update off.
#
# usage: sh classic-import.sh SOURCE.tar.gz [TO] [ROUTE]
# IMAGE is as in first-boot.sh.
# ENGINE is podman (default) or docker; WORK_BASE is the folder the work
# folder is made in (default /data); CGROUP_MODE is podman (default) or
# docker, as in first-boot.sh. UI_ACCOUNT_FILE, which ROUTE upload needs, is
# a JSON object with the UI account's username and password; it is read by
# path, never printed, and left for the caller to remove.
set -u
TARBALL=${1:?usage: sh classic-import.sh SOURCE.tar.gz [TO] [ROUTE]}
TO=${2:-6.0.27}
ROUTE=${3:-import}
ENGINE=${ENGINE:-podman}
WORK_BASE=${WORK_BASE:-/data}
WORK=$WORK_BASE/unifios-classic-$$
NAME=unifios-classic-$$
TAG=${IMAGE:-localhost/unifios:classic-$$}
NET=unifios-classic-net-$$
CLASSIC=docker.io/jacobalberty/unifi:v7.2.92@sha256:e7f0eedbd4825a77c2552fe6b9de6ff70f40893e8ccb1ce265a5832d2e60e168
FAILED=0

case $ENGINE in podman | docker) ;; *) echo "ENGINE is podman or docker" >&2; exit 2 ;; esac
case $ROUTE in import | upload | settings) ;; *) echo "ROUTE is import, upload or settings" >&2; exit 2 ;; esac
if [ "$ROUTE" = upload ] && [ ! -r "${UI_ACCOUNT_FILE:-}" ]; then
    echo "ROUTE upload needs UI_ACCOUNT_FILE, a readable JSON file with the UI account's username and password" >&2
    exit 2
fi
[ -d "$WORK_BASE" ] || { echo "WORK_BASE $WORK_BASE is not a folder" >&2; exit 2; }

cleanup() {
    # One name per call: podman removes nothing when any name it is given is
    # unknown.
    for name in "$NAME" "$NAME-classic"; do
        "$ENGINE" rm -f -v "$name" >/dev/null 2>&1
    done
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

# classic PATH [CURL ARGUMENT...]: calls the classic controller at PATH from
# inside its container, keeping its session in the container's
# /tmp/classic.jar; prints the reply's body.
classic() {
    path=$1
    shift
    "$ENGINE" exec "$NAME-classic" curl -sk -m 60 -b /tmp/classic.jar -c /tmp/classic.jar \
        -H 'Content-Type: application/json' "$@" "https://127.0.0.1:8443$path" 2>&1
}

# ok TEXT: whether a classic controller reply reports success.
ok() {
    printf '%s\n' "$1" | grep -q -E '"rc" *: *"ok"'
}

# as_owner COMMAND: runs a host command on files the container's root owns,
# which under rootless podman belong to a mapped user.
as_owner() {
    if [ "$ENGINE" = podman ] && [ "$(id -u)" -ne 0 ]; then podman unshare "$@"; else "$@"; fi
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
    result PASS "UniFi Network 7.2.92 on its own makes a backup with a network and a USG" \
        "$url, $(wc -c <"$WORK/controller.unf") bytes"
else
    result FAIL "UniFi Network 7.2.92 on its own makes a backup with a network and a USG" \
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
# login NAME PASSWORD: prints the reply to a sign-in, then its HTTP status.
login() {
    "$ENGINE" exec "$NAME" curl -sk -m 60 -w ' HTTP %{http_code}' -H 'Content-Type: application/json' \
        --data "{\"username\":\"$1\",\"password\":\"$2\"}" https://127.0.0.1/api/auth/login 2>&1 | tr '\n' ' ' | cut -c1-200
}
# uos PATH [CURL ARGUMENT...]: calls UniFi OS at PATH from inside its
# container, keeping its session in the container's /tmp/uos.jar and the
# reply's headers in /tmp/uos.headers; prints the reply's body, then its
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
# body TEXT: what uos printed, without its status line.
body() {
    printf '%s\n' "$1" | sed '$d'
}
# private FILE: writes standard input to FILE, readable by this user alone.
private() {
    (umask 077 && cat >"$1")
}
# value FILE KEYS: the value at KEYS, joined by dots, in the JSON object in
# FILE: a string as it is, anything else as JSON, nothing when it is absent.
value() {
    python3 -I -c '
import json, sys
v = json.load(open(sys.argv[1]))
for key in sys.argv[2].split("."):
    v = v.get(key) if isinstance(v, dict) else None
print("" if v is None else v if isinstance(v, str) else json.dumps(v))' "$1" "$2"
}
# uos_json PATH FILE [CURL ARGUMENT...]: posts the JSON in FILE to UniFi OS at
# PATH as uos does, through a copy in the container removed straight after,
# so nothing in FILE is on a command line; prints uos's reply.
uos_json() {
    path=$1
    json=$2
    shift 2
    "$ENGINE" cp "$json" "$NAME:/tmp/body.json" >/dev/null 2>&1
    uos "$path" "$@" -H 'Content-Type: application/json' --data @/tmp/body.json
    "$ENGINE" exec "$NAME" rm -f /tmp/body.json
}
# sign_in_ui: signs in the UI account in UI_ACCOUNT_FILE as setup's sign-in
# does, sending the account's UniFi Verify push when it requires a second
# factor and waiting up to 600 s for it to be approved, and keeps the account
# UniFi OS returns in WORK/sso-user.json. Returns 1, after a FAIL, when
# the account is not signed in.
sign_in_ui() {
    label="setup signs in the UI account"
    answer=$(uos_json /api/auth/login "$UI_ACCOUNT_FILE")
    body "$answer" | private "$WORK/sign-in.json"
    if [ "$(status "$answer")" = 200 ]; then
        mv "$WORK/sign-in.json" "$WORK/sso-user.json"
        result PASS "$label" "no second factor was required"
        return 0
    fi
    code=$(value "$WORK/sign-in.json" code)
    if [ "$code" != MFA_AUTH_REQUIRED ]; then
        result FAIL "$label" "HTTP $(status "$answer"), code '$code'"
        return 1
    fi
    methods=$(python3 -I -c 'import json, sys; print(" ".join(a.get("type", "?") for a in json.load(open(sys.argv[1]))["data"]["authenticators"]))' "$WORK/sign-in.json")
    case " $methods " in
        *" push "*) ;;
        *) result FAIL "$label" "the account offers no UniFi Verify push, only: $methods"; return 1 ;;
    esac
    python3 -I -c 'import json, sys; print(json.dumps({"method": "push", "mfaCookie": json.load(open(sys.argv[1]))["data"]["mfaCookie"]}))' \
        "$WORK/sign-in.json" | private "$WORK/push.json"
    sent=$(uos_json /api/sso/login/mfa/send "$WORK/push.json")
    case $(status "$sent") in
        2??) ;;
        *) result FAIL "$label" "the push was not sent: HTTP $(status "$sent")"; return 1 ;;
    esac
    # The reply to the push may have a new mfaCookie, which the polling uses.
    body "$sent" | private "$WORK/push-sent.json"
    python3 -I -c '
import json, sys
cookie = json.load(open(sys.argv[1]))["data"]["mfaCookie"]
text = open(sys.argv[2]).read().strip()
if text:
    cookie = json.loads(text).get("mfaCookie") or cookie
print(json.dumps({"mfaCookie": cookie}))' "$WORK/sign-in.json" "$WORK/push-sent.json" | private "$WORK/poll.json"
    echo "INFO approve the UI account's sign-in in UniFi Verify within 600 s"
    start=$(date +%s)
    while :; do
        answer=$(uos_json /api/auth/login/poll "$WORK/poll.json")
        waited=$(($(date +%s) - start))
        case $(status "$answer") in
            200) body "$answer" | private "$WORK/sso-user.json"; break ;;
            202) ;;
            *) result FAIL "$label" "the sign-in was refused or ended: HTTP $(status "$answer") after $waited s"; return 1 ;;
        esac
        if [ "$waited" -ge 600 ]; then
            result FAIL "$label" "the push was not approved within 600 s"
            return 1
        fi
        sleep 5
    done
    rm -f "$WORK/sign-in.json" "$WORK/push.json" "$WORK/push-sent.json" "$WORK/poll.json"
    result PASS "$label" "the push was approved after about $waited s"
}
# upload [CURL ARGUMENT...]: uploads the 7.2.92 backup to UniFi OS under the
# name UniFi Network gives a download; prints uos's reply.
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

# The UI account in UI_ACCOUNT_FILE signs in as setup signs one in; the backup
# is uploaded with the account's id, as setup's Restore Backup screen uploads
# it, and restored with the body that screen sends for an application's
# backup, naming the console unifios-test.
restore_by_upload() {
    id=""
    if ! wait_log "starting UniFi OS Server $TO" 1800 || ! wait_ping 900; then
        result FAIL "setup signs in the UI account" \
            "UniFi OS did not reply after $waited s; $("$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 3 | tr '\n' ' ')"
        return 0
    fi
    sign_in_ui || return 0
    csrf=$("$ENGINE" exec "$NAME" grep -i '^x-csrf-token:' /tmp/uos.headers 2>/dev/null | tail -n 1 | cut -d : -f 2 | tr -d ' \r')
    took "$(upload -F "userId=$(value "$WORK/sso-user.json" uuid)" -H "X-CSRF-Token: $csrf")" "setup's upload"
    [ -n "$id" ] || return 0
    python3 -I -c '
import json, sys
account = json.load(open(sys.argv[1]))
user = json.load(open(sys.argv[2]))
print(json.dumps({"ssoUser": user, "restoreSettings": False, "setupData": {
    "ssoUser": user, "password": account["password"], "name": "unifios-test",
    "timezone": "UTC", "optimizeNetwork": False, "sendDiagnostics": False}}))' \
        "$UI_ACCOUNT_FILE" "$WORK/sso-user.json" | private "$WORK/restore.json"
    restored=$(status "$(uos_json "/api/backup/setup/restore/$id" "$WORK/restore.json" -H "X-CSRF-Token: $csrf")")
    rm -f "$WORK/restore.json" "$WORK/sso-user.json"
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
    echo "INFO after the restore, the sign-in of the owner returns: $(login owner "$owner_password")"
    echo "INFO after the restore, the sign-in of the backup's own admin returns: $(login tester "$classic_password")"
else
    # Sign-in after a restore during setup is reported, not judged: setup's
    # new local owner, on the import route, and the backup's own admin are
    # each tried after 600 s and again after 1200 s. On the upload route
    # setup's owner is the UI account.
    owner_answer="not tried: setup's owner is the UI account" admin_answer="" waited=0
    while [ "$waited" -lt 1200 ]; do
        sleep 600
        waited=$((waited + 600))
        [ "$ROUTE" = upload ] || owner_answer=$(login owner "$owner_password")
        admin_answer=$(login tester "$classic_password")
        case "$owner_answer $admin_answer" in *"HTTP 200"*) break ;; esac
    done
    echo "INFO after $waited s, the sign-in of setup's new owner returns: $owner_answer"
    echo "INFO after $waited s, the sign-in of the backup's own admin returns: $admin_answer"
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

# Setup's restore turns UniFi Network's Auto Update on; with the USG
# recorded, the manager restarts UniFi Core, whose drop-in turns it off. Then
# Auto Update is turned on again in firmware.yaml, as UniFi OS's Updates page
# turns it on, and the manager must turn it off again while UniFi Network
# keeps running.
config=/data/unifi-core/config
# restarts: the manager's journal lines for a restart that turned it off.
restarts() {
    "$ENGINE" exec "$NAME" journalctl -u unifios-manager --no-pager 2>/dev/null | grep 'restarted UniFi Core to turn Auto Update'
}
# included: firmware.yaml's includeApplications line, empty without one.
included() {
    "$ENGINE" exec "$NAME" grep 'includeApplications' "$config/firmware.yaml" 2>/dev/null
}
waited=0
while [ "$waited" -lt 600 ] && [ "$(included)" = "  includeApplications: true" ]; do
    sleep 10
    waited=$((waited + 10))
done
if [ "$(included)" != "  includeApplications: true" ]; then
    result PASS "UniFi Network's Auto Update is off once the manager has recorded the USG" "'$(included)'; $(restarts | tail -n 1)"
else
    result FAIL "UniFi Network's Auto Update is off once the manager has recorded the USG" "'$(included)' after $waited s"
fi
before=$(restarts | wc -l)
network_pid=$("$ENGINE" exec "$NAME" systemctl show -p MainPID --value unifi.service 2>/dev/null)
"$ENGINE" exec "$NAME" cat "$config/firmware.yaml" >"$WORK/firmware.yaml" 2>/dev/null
python3 -I -c '
import sys
kept, block = [], False
for line in open(sys.argv[1]).read().splitlines():
    if block and line.startswith(" "):
        continue
    block = line.split(":")[0] == "autoUpdate"
    if not block:
        kept.append(line)
kept += ["autoUpdate:", "  schedule:", "    frequency: weekly", "    hour: 0", "    day: 0",
         "  includeApplications: true", "  preferencesPrompt: null"]
open(sys.argv[1], "w").write("\n".join(kept) + "\n")' "$WORK/firmware.yaml"
"$ENGINE" exec -i "$NAME" sh -c "cat >$config/firmware.yaml.on && mv $config/firmware.yaml.on $config/firmware.yaml" <"$WORK/firmware.yaml"
turned="" waited=0
while [ "$waited" -lt 600 ]; do
    if [ "$(restarts | wc -l)" -gt "$before" ]; then
        turned=$(restarts | tail -n 1)
        break
    fi
    sleep 10
    waited=$((waited + 10))
done
firmware=$(included)
prefs=$("$ENGINE" exec "$NAME" cat "$config/apps.userPrefs.yaml" 2>&1)
if [ -n "$turned" ] && [ "$firmware" = "  includeApplications: false" ] \
    && ! printf '%s\n' "$prefs" | grep -q '^  network:'; then
    result PASS "the manager turns UniFi Network's Auto Update off again while the USG is adopted" "$turned"
else
    result FAIL "the manager turns UniFi Network's Auto Update off again while the USG is adopted" \
        "'$turned' after $waited s; firmware '$firmware'; prefs '$(flat "$prefs")'; $("$ENGINE" exec "$NAME" journalctl -u unifi-core --no-pager 2>/dev/null | grep 'Auto Update for UniFi Network' | tail -n 1)"
fi
if [ -n "$turned" ]; then
    after_pid=$("$ENGINE" exec "$NAME" systemctl show -p MainPID --value unifi.service 2>/dev/null)
    if [ -n "$network_pid" ] && [ "$network_pid" != 0 ] && [ "$network_pid" = "$after_pid" ]; then
        result PASS "UniFi Network keeps running while UniFi Core restarts" "main pid $network_pid"
    else
        result FAIL "UniFi Network keeps running while UniFi Core restarts" "main pid '$network_pid' before, '$after_pid' after"
    fi
fi

echo "RESULT $FAILED failed"
[ "$FAILED" -eq 0 ]
