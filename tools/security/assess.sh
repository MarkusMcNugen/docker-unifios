#!/bin/bash
# The security assessment before a release, of IMAGE as the network sees
# it. A container of IMAGE installs and runs UniFi OS on a network of its own
# at a fixed address. Signed out, before UniFi OS is set up, nuclei and nikto
# scan every web port the firewall lets in that replies, and ZAP spiders and
# actively scans the web interface, kept away from the setup requests so the
# install stays unset. UniFi OS is then set up through its own setup request
# with a local owner, the owner signs in, and ZAP spiders and actively scans
# the web interface as the owner from the owner's address. Both ZAP scans are
# seeded with the GET routes of UniFi Core's own router, and the signed-in
# scan is kept away from the requests that sign out, change the owner,
# reboot, power off, reset, update, restore or erase, so a scan cannot end its
# own session or its server. judge.py checks each scanner's findings against
# accepted.tsv.
#
# tools/security/assess.sh IMAGE
#
# CONTAINER_ENGINE chooses podman or docker, podman when it is installed, and
# CGROUP_MODE podman (default) or docker starts the container as
# tools/tests/first-boot.sh does. UOS_VERSION is the build to install, latest
# by default. Every report goes to SECURITY_REPORTS, security-assessment in
# the working directory by default; the work folder, with the container's
# appdata, is made in WORK_BASE, /data by default. Prints a line per step and
# per check; the status is 1 when a check fails or a finding is not accepted.
set -uo pipefail

TOOLS=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
readonly TOOLS
readonly ZAP=ghcr.io/zaproxy/zaproxy:2.17.1@sha256:d0fa70b1d435b883ed66ab97f8b50a5406dc75e9fbaeef80a8884293c8f9437c
readonly NUCLEI=docker.io/projectdiscovery/nuclei:v3.11.1@sha256:582d5546902e67052097cb2d07296c642d50a1afc5e44623cb038845df9a32eb
readonly NIKTO=ghcr.io/sullo/nikto:2.6.1@sha256:2ea1d2107af52638445807059f8ae2877b9fb8aed7792771dd1dc1d31c5016dd
readonly CURL=docker.io/curlimages/curl:8.23.0@sha256:3fb7e13e5d179a845c97d78204f3f1064d1907037f26a3ebf91710571151fd93
# The threads of ZAP's active scan. Its rule for scripts that write a request
# into their page opens a browser of about 300 MB for each, and ZAP's default
# of two threads a processor fills the memory of a host with many processors.
readonly ZAP_THREADS=8
# A private range other than docker-openconnect's assessment's 10.89.78.0/24.
# UniFi OS, the signed-out scan and the owner have fixed addresses; nuclei
# and nikto take addresses from the start of the range.
readonly SUBNET=10.89.79.0/24
readonly TARGET=10.89.79.10
readonly SCAN_IP=10.89.79.40
readonly OWNER_IP=10.89.79.50
readonly OWNER=assessor
# The tcp ports the firewall can open that may speak HTTP or HTTPS.
readonly -a WEB_PORTS=(443 80 8080 8444 8880 8881 8882 9543)
# Paths the signed-out scan leaves alone: the setup requests.
readonly -a SIGNED_OUT_EXCLUDED=('/api/setup.*')
# Paths the signed-in scan leaves alone, from UniFi Core's router: signing
# out, setup and reset, power, updates, restores, the owner, storage and the
# cloud.
readonly -a SIGNED_IN_EXCLUDED=(
    '/api/auth/logout.*' '/api/auth/application/logout.*' '/api/authToken.*'
    '/api/setup.*'
    '/api/system/(poweroff|reboot|reset|ssh/setpassword|updates/all).*'
    '/api/consoleGroups/.*'
    '/api/(applications|controllers|services)/[^/]+/update.*' '/api/applications/update.*'
    '/api/controllers/checkUpdates.*' '/api/firmware/.*'
    '/api/backup/.*restore.*' '/api/packages/.*/restore.*' '/api/cloud/.*' '/api/sso/.*'
    '/api/users/owner/transfer.*' '/api/users/[^/]+'
    '/api/(storage|stackable|ustorage)/.*' '/api/ups/.*' '/api/autoUpdates/.*'
)

IMAGE=${1:-}
if [[ -z $IMAGE ]]; then
    printf 'usage: %s IMAGE\n' "$0" >&2
    exit 2
fi
readonly IMAGE
if [[ -n ${CONTAINER_ENGINE:-} ]]; then
    ENGINE=$CONTAINER_ENGINE
elif command -v podman >/dev/null 2>&1; then
    ENGINE=podman
else
    ENGINE=docker
fi
readonly ENGINE
case ${CGROUP_MODE:-podman} in
    podman) MODE=(--systemd=always) ;;
    docker) MODE=(--cgroupns=private --cap-add SYS_ADMIN --tmpfs /run:exec --tmpfs /run/lock --tmpfs /tmp:exec) ;;
    *)
        printf 'CGROUP_MODE is podman or docker\n' >&2
        exit 2
        ;;
esac
REPORTS=${SECURITY_REPORTS:-$PWD/security-assessment}
readonly REPORTS
readonly NAME=unifios-assess-$$
readonly NET=unifios-assess-$$
WORK=$(mktemp -d "${WORK_BASE:-/data}/unifios-assess-XXXXXX") || exit 1
readonly WORK
PASSED=0
FAILED=0

step() { printf '%s step %s\n' "$(date -u +%H:%M:%S)" "$*"; }

# result <PASS|FAIL> <check> <detail>
result() {
    if [[ $1 == PASS ]]; then
        PASSED=$((PASSED + 1))
    else
        FAILED=$((FAILED + 1))
    fi
    printf '%s %s: %s\n' "$1" "$2" "$3"
}

# as_owner <command>: runs a command as the owner of the files the container
# wrote, which under rootless podman are a mapped id's.
as_owner() {
    if [[ $ENGINE == podman ]]; then podman unshare "$@"; else "$@"; fi
}

# Runs every step whatever the steps before it returned.
cleanup() {
    step "cleanup"
    "$ENGINE" rm -f "$NAME" >/dev/null 2>&1
    "$ENGINE" network rm "$NET" >/dev/null 2>&1
    [[ -d $WORK ]] && as_owner rm -rf -- "$WORK" >/dev/null 2>&1
    [[ -d $WORK ]] && rm -rf -- "$WORK"
    # Scanners running as their own users leave files owned by mapped ids.
    [[ $ENGINE == podman ]] && podman unshare chown -R 0:0 "$REPORTS" >/dev/null 2>&1
    step "cleanup done; reports in $REPORTS"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

mkdir -p "$WORK/appdata" "$WORK/journal" "$REPORTS" || exit 1
chmod 0777 "$REPORTS" || exit 1
step "assessing $IMAGE with $ENGINE, reports in $REPORTS"
for image in "$ZAP" "$NUCLEI" "$NIKTO" "$CURL"; do
    "$ENGINE" pull --quiet "$image" >/dev/null || { step "pull FAIL $image"; exit 1; }
done

# web <from> <curl arguments>: curl from a container at address <from>.
web() {
    local from=$1
    shift
    "$ENGINE" run --rm --network "$NET" --ip "$from" "$CURL" -sk -m 60 "$@" 2>&1 </dev/null
}
# scanner <image> <arguments>: a scanner at an address the network gives it.
scanner() { "$ENGINE" run --rm --network "$NET" -v "$REPORTS:/out" "$@"; }
# status <headers>: the response's status code.
status() { printf '%s\n' "$1" | tr -d '\r' | grep -E '^HTTP/' | tail -n 1 | awk '{print $2}'; }
# header <headers> <name>: the value of the last header of that name.
header() { printf '%s\n' "$1" | tr -d '\r' | grep -i "^$2:" | tail -n 1 | sed "s/^$2: *//I"; }
# cookies <headers>: the cookies a response sets, as a Cookie header's value.
cookies() {
    printf '%s\n' "$1" | tr -d '\r' | grep -i '^set-cookie:' | sed 's/^set-cookie: *//I; s/;.*//' \
        | grep -v '=$' | paste -sd ';' | sed 's/;/; /g'
}
# uos_ping: the HTTP status UniFi OS's /api/ping gives inside the container,
# requested over https, since once set up UniFi OS sends http to https.
uos_ping() { "$ENGINE" exec "$NAME" curl -sk -o /dev/null -w '%{http_code}' https://127.0.0.1/api/ping 2>/dev/null; }

step "start"
if [[ ${CGROUP_MODE:-podman} == podman ]]; then MODE+=(-v "$WORK/journal:/var/log/journal"); fi
# Podman's network is made without aardvark-dns, whose instance left from an
# earlier network leaves a new network's containers with no DNS server. No
# container is looked up by name; each uses the host's resolvers.
NETWORK=(--subnet "$SUBNET")
if [[ $ENGINE == podman ]]; then NETWORK+=(--disable-dns); fi
"$ENGINE" network create "${NETWORK[@]}" "$NET" >/dev/null || exit 1
"$ENGINE" run -d --name "$NAME" --hostname unifios-assess --network "$NET" --ip "$TARGET" "${MODE[@]}" \
    --cap-add NET_ADMIN --cap-add NET_RAW -v "$WORK/appdata:/unifios" -e "UOS_VERSION=${UOS_VERSION:-latest}" \
    -e "UOS_SYSTEM_IP=$TARGET" "$IMAGE" >/dev/null || { step "start FAIL"; exit 1; }
waited=0
until [[ $("$ENGINE" logs "$NAME" 2>&1) == *'starting UniFi OS Server'* ]]; do
    if ((waited >= 1800)) || [[ $("$ENGINE" inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null) != true ]]; then
        "$ENGINE" logs "$NAME" 2>&1 | grep -E '^unifios:' | tail -n 20
        result FAIL "the container installs UniFi OS" "after $waited s"
        exit 1
    fi
    sleep 10
    waited=$((waited + 10))
done
answer=$(uos_ping)
waited=0
until [[ $answer == 2?? ]] || ((waited >= 900)); do
    sleep 15
    waited=$((waited + 15))
    answer=$(uos_ping)
done
result "$([[ $answer == 2?? ]] && echo PASS || echo FAIL)" "UniFi OS replies to /api/ping" "HTTP ${answer:-none}"
[[ $answer == 2?? ]] || exit 1

step "routes"
"$ENGINE" exec "$NAME" grep -oE '\.get\("/[A-Za-z0-9/_.-]*"' /usr/share/unifi-core/app/service.js 2>/dev/null \
    | sed -E 's/^\.get\("//; s/"$//' | sort -u | sed "s|^|https://$TARGET/api|" >"$WORK/routes"
excluded=$(printf '%s|' "${SIGNED_IN_EXCLUDED[@]}")
grep -vE "^https://$TARGET(${excluded%|})$" "$WORK/routes" >"$WORK/seeds"
result "$([[ -s $WORK/seeds ]] && echo PASS || echo FAIL)" "UniFi Core's router gives GET routes to seed ZAP" \
    "$(grep -c . "$WORK/seeds") of $(grep -c . "$WORK/routes") routes"

step "web ports"
SCANNED=()
for port in "${WEB_PORTS[@]}"; do
    if [[ $(web "$SCAN_IP" -o /dev/null -w '%{http_code}' "https://$TARGET:$port/") != 000 ]]; then
        SCANNED+=("https://$TARGET:$port")
    elif [[ $(web "$SCAN_IP" -o /dev/null -w '%{http_code}' "http://$TARGET:$port/") != 000 ]]; then
        SCANNED+=("http://$TARGET:$port")
    fi
done
result "$([[ ${#SCANNED[@]} -gt 0 ]] && echo PASS || echo FAIL)" "web ports reply" "${SCANNED[*]:-none}"

for url in "${SCANNED[@]}"; do
    port=${url##*:}
    step "nuclei $url"
    if scanner "$NUCLEI" -u "$url" -silent -jsonl -o "/out/nuclei-$port.jsonl" >"$REPORTS/nuclei-$port.log" 2>&1; then
        # nuclei writes no file when it finds nothing.
        [[ -f $REPORTS/nuclei-$port.jsonl ]] || : >"$REPORTS/nuclei-$port.jsonl"
        result PASS "nuclei scans $url" "$(grep -c . "$REPORTS/nuclei-$port.jsonl") findings"
    else
        result FAIL "nuclei scans $url" "$(tail -n 3 "$REPORTS/nuclei-$port.log" | tr '\n' ' ')"
    fi
    step "nikto $url"
    scanner "$NIKTO" -h "$url/" -nointeractive -Format json -output "/out/nikto-$port.json" \
        >"$REPORTS/nikto-$port.log" 2>&1
    result "$([[ -s $REPORTS/nikto-$port.json ]] && echo PASS || echo FAIL)" "nikto scans $url" \
        "$(grep -oE '[0-9]+ requests: [0-9]+ error[^ ]* and [0-9]+ item[^ ]*' "$REPORTS/nikto-$port.log")"
done

# zap <label> <from> <cookie> <csrf> <excluded path regex>...: ZAP's spider
# and active scan of the web interface from <from>, after a request to each
# seeded route; with a cookie, every request sends it and the CSRF token.
zap() {
    local label=$1 from=$2 cookie=$3 csrf=$4 path url
    shift 4
    {
        printf 'env:\n  contexts:\n    - name: %s\n' "$label"
        printf '      urls: ["https://%s/"]\n' "$TARGET"
        printf '      includePaths: ["https://%s/.*"]\n' "$TARGET"
        printf '      excludePaths:\n'
        for path in "$@"; do printf '        - "https://%s%s"\n' "$TARGET" "$path"; done
        printf '  parameters:\n    failOnError: false\n    failOnWarning: false\n    progressToStdout: true\n'
        printf 'jobs:\n'
        if [[ -n $cookie ]]; then
            printf '  - type: replacer\n    parameters:\n      deleteAllRules: true\n    rules:\n'
            printf '      - description: session\n        matchType: req_header\n        matchString: Cookie\n'
            printf '        matchRegex: false\n        replacementString: "%s"\n' "$cookie"
            printf '      - description: csrf\n        matchType: req_header\n        matchString: X-CSRF-Token\n'
            printf '        matchRegex: false\n        replacementString: "%s"\n' "$csrf"
        fi
        printf '  - type: requestor\n    requests:\n'
        while read -r url; do printf '      - url: "%s"\n        method: GET\n' "$url"; done <"$WORK/seeds"
        printf '  - type: spider\n    parameters:\n      context: %s\n      url: "https://%s/"\n' "$label" "$TARGET"
        printf '  - type: passiveScan-wait\n'
        printf '  - type: activeScan\n    parameters:\n      context: %s\n      threadPerHost: %s\n' "$label" "$ZAP_THREADS"
        printf '  - type: passiveScan-wait\n'
        printf '  - type: report\n    parameters:\n      template: traditional-json\n      reportDir: /zap/wrk\n      reportFile: zap-%s.json\n' "$label"
        printf '  - type: report\n    parameters:\n      template: traditional-html\n      reportDir: /zap/wrk\n      reportFile: zap-%s.html\n' "$label"
    } >"$REPORTS/zap-$label.yaml"
    chmod 0644 "$REPORTS/zap-$label.yaml"
    "$ENGINE" run --rm --network "$NET" --ip "$from" -v "$REPORTS:/zap/wrk:rw" "$ZAP" \
        zap.sh -cmd -autorun "/zap/wrk/zap-$label.yaml" >"$REPORTS/zap-$label.log" 2>&1
    if [[ -n $cookie ]]; then
        sed -e "s/$cookie/<session>/g" -e "s/$csrf/<csrf>/g" "$REPORTS/zap-$label.yaml" >"$REPORTS/zap-$label.plan.txt"
    else
        cp "$REPORTS/zap-$label.yaml" "$REPORTS/zap-$label.plan.txt"
    fi
    rm -f "$REPORTS/zap-$label.yaml"
    result "$([[ -f $REPORTS/zap-$label.json ]] && echo PASS || echo FAIL)" "ZAP's $label scan writes its report" \
        "the spider $(grep -oE 'found [0-9]+ URLs' "$REPORTS/zap-$label.log" | head -n 1)"
}

step "ZAP signed out"
zap signed-out "$SCAN_IP" "" "" "${SIGNED_OUT_EXCLUDED[@]}"
answer=$(web "$OWNER_IP" -o /dev/null -w '%{http_code}' "https://$TARGET/api/users/self")
result "$([[ $answer == 401 || $answer == 403 ]] && echo PASS || echo FAIL)" \
    "the owner's page refuses a request without a session" "$answer"

step "set up a local owner"
OWNER_PASSWORD="Aa1-$(openssl rand -hex 16)"
readonly OWNER_PASSWORD
answer=$(web "$OWNER_IP" -m 300 -D - -o /dev/null -H 'Content-Type: application/json' \
    --data "{\"name\":\"unifios-assess\",\"username\":\"$OWNER\",\"password\":\"$OWNER_PASSWORD\",\"timezone\":\"UTC\",\"updateFirmware\":false}" \
    "https://$TARGET/api/setup")
result "$([[ $(status "$answer") == 200 ]] && echo PASS || echo FAIL)" "UniFi OS is set up with a local owner" \
    "$(status "$answer")"
answer=$(web "$OWNER_IP" -D - -o /dev/null -H 'Content-Type: application/json' \
    --data "{\"username\":\"$OWNER\",\"password\":\"$OWNER_PASSWORD\",\"rememberMe\":false}" "https://$TARGET/api/auth/login")
printf '%s\n' "$answer" | grep -iE '^(HTTP/|set-cookie|x-csrf-token)' \
    | sed -E 's/=[^;]*;/=<value>;/; s/^(x-csrf-token:).*/\1 <value>/I' >"$REPORTS/signin.txt"
OWNER_COOKIE=$(cookies "$answer")
CSRF=$(header "$answer" x-csrf-token)
result "$([[ $(status "$answer") == 200 && -n $OWNER_COOKIE && -n $CSRF ]] && echo PASS || echo FAIL)" \
    "the owner signs in" "$(status "$answer")${OWNER_COOKIE:+, a session cookie}${CSRF:+ and a CSRF token}"
answer=$(web "$OWNER_IP" -o /dev/null -w '%{http_code}' -H "Cookie: $OWNER_COOKIE" "https://$TARGET/api/users/self")
result "$([[ $answer == 200 ]] && echo PASS || echo FAIL)" "the owner's session opens the owner's page" "$answer"
answer=$(web "$OWNER_IP" -o /dev/null -w '%{http_code} %{redirect_url}' "http://$TARGET/api/users/self")
result "$([[ $answer == "301 https://$TARGET/api/users/self" ]] && echo PASS || echo FAIL)" \
    "once set up, UniFi OS redirects HTTP to HTTPS" "$answer"

step "ZAP signed in"
zap signed-in "$OWNER_IP" "$OWNER_COOKIE" "$CSRF" "${SIGNED_IN_EXCLUDED[@]}"
answer=$(web "$OWNER_IP" -o /dev/null -w '%{http_code}' -H "Cookie: $OWNER_COOKIE" "https://$TARGET/api/users/self")
result "$([[ $answer == 200 ]] && echo PASS || echo FAIL)" "the owner's session lasts the scans" "$answer"
answer=$(uos_ping)
result "$([[ $answer == 2?? ]] && echo PASS || echo FAIL)" "UniFi OS still replies after the scans" "HTTP ${answer:-none}"

step "findings"
"$ENGINE" logs "$NAME" >"$REPORTS/container.log" 2>&1
if python3 -u -I "$TOOLS/judge.py" "$REPORTS" "$TOOLS/accepted.tsv" zap nuclei nikto; then
    result PASS "every scanner finding is fixed or accepted" "judge.py"
else
    result FAIL "every scanner finding is fixed or accepted" "judge.py lists the others above"
fi
printf '%s %s passed, %s failed\n' "$(date -u +%H:%M:%S)" "$PASSED" "$FAILED"
((FAILED == 0))
