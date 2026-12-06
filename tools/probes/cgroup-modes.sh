#!/bin/sh
# Checks how systemd boots in a Docker container under each cgroup mode
# docker-unifios supports, on the Docker host it runs on. One throwaway
# container at a time, removed on every exit path; nothing else is touched.
#
#   private  Docker's private cgroup namespace and --cap-add SYS_ADMIN. PID 1
#            remounts its own cgroup subtree read-write, removes SYS_ADMIN
#            from its bounding set, then execs systemd.
#   host     The host's cgroup namespace with /sys/fs/cgroup bind-mounted
#            read-write and no SYS_ADMIN.
#
# usage: sh cgroup-modes.sh [private|host|both] [image]
# Prints one PASS or FAIL line per check, INFO lines for context, and exits 1
# when any check failed. A container that has not reached a final systemd
# state 300 s after starting is reported as a FAIL.
set -u

MODES=${1:-both}
IMAGE=${2:-docker.io/library/debian:trixie}
NAME=unifios-cgroup-probe-$$
FAILED=0
PASSED=0

cleanup() { docker rm -f "$NAME" >/dev/null 2>&1; }
trap cleanup EXIT
trap 'exit 130' INT TERM

result() {
    if [ "$1" = PASS ]; then PASSED=$((PASSED + 1)); else FAILED=$((FAILED + 1)); fi
    printf '%s %s: %s\n' "$1" "$2" "$3"
}
info() { printf 'INFO %s\n' "$*"; }

# The container's first process: install systemd, set up cgroups for the
# mode, then exec systemd as PID 1. Its expressions expand in the container.
# shellcheck disable=SC2016
BOOT='set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends systemd systemd-sysv dbus libcap2-bin procps >/dev/null
echo "cgroup mount at start: $(grep " /sys/fs/cgroup " /proc/self/mountinfo)"
if [ "$PROBE_MODE" = private ]; then
    mount -o remount,rw /sys/fs/cgroup
    echo "cgroup mount after remount: $(grep " /sys/fs/cgroup " /proc/self/mountinfo)"
    exec capsh --drop=cap_sys_admin -- -c "exec /sbin/init"
fi
exec /sbin/init'

run_mode() {
    mode=$1
    cleanup
    case $mode in
        private) set -- --cgroupns=private --cap-add SYS_ADMIN ;;
        host) set -- --cgroupns=host -v /sys/fs/cgroup:/sys/fs/cgroup:rw ;;
        *) result FAIL "$mode" "unknown mode"; return ;;
    esac
    if ! docker run -d --name "$NAME" "$@" -e PROBE_MODE="$mode" --memory 512m --pids-limit 4096 \
        --tmpfs /run:exec --tmpfs /run/lock --tmpfs /tmp:exec --stop-signal SIGRTMIN+3 \
        "$IMAGE" sh -c "$BOOT" >/dev/null; then
        result FAIL "$mode: container starts" "docker run failed"
        return
    fi
    info "$mode: image $(docker inspect -f '{{.Image}}' "$NAME" 2>/dev/null)"

    state=""
    waited=0
    while :; do
        state=$(docker exec "$NAME" systemctl is-system-running 2>/dev/null)
        case $state in running | degraded | maintenance) break ;; esac
        if [ "$(docker inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null)" != true ]; then
            state="container exited with code $(docker inspect -f '{{.State.ExitCode}}' "$NAME" 2>/dev/null)"
            break
        fi
        if [ "$waited" -ge 300 ]; then
            state="still '${state:-no answer}' after 300 s"
            break
        fi
        sleep 2
        waited=$((waited + 2))
    done
    docker logs "$NAME" 2>&1 | grep -E '^cgroup mount' | while IFS= read -r line; do info "$mode: $line"; done
    case $state in
        running | degraded) result PASS "$mode: systemd boots" "$state after about $waited s" ;;
        *)
            result FAIL "$mode: systemd boots" "$state"
            docker logs "$NAME" 2>&1 | tail -n 20 | while IFS= read -r line; do info "$mode: log: $line"; done
            return
            ;;
    esac
    failed_units=$(docker exec "$NAME" systemctl --failed --no-legend --plain 2>/dev/null | awk '{print $1}' | tr '\n' ' ')
    info "$mode: failed units: ${failed_units:-none}"

    capbnd=$(docker exec "$NAME" awk '/^CapBnd/ {print $2}' /proc/1/status 2>/dev/null)
    if [ -n "$capbnd" ] && [ $(((0x$capbnd >> 21) & 1)) -eq 0 ]; then
        result PASS "$mode: systemd's bounding set has no SYS_ADMIN" "CapBnd $capbnd"
    else
        result FAIL "$mode: systemd's bounding set has no SYS_ADMIN" "CapBnd ${capbnd:-unreadable}"
    fi

    remount=$(docker exec "$NAME" systemd-run --wait --pipe --quiet sh -c 'mount -o remount,ro /sys/fs/cgroup 2>&1; echo "rc=$?"' 2>&1 | tr '\n' ' ')
    case $remount in
        *rc=0*) result FAIL "$mode: a service cannot remount the cgroup tree" "$remount" ;;
        *rc=*) result PASS "$mode: a service cannot remount the cgroup tree" "$remount" ;;
        *) result FAIL "$mode: a service cannot remount the cgroup tree" "no answer: $remount" ;;
    esac

    own=$(docker exec "$NAME" cat /proc/1/cgroup 2>/dev/null)
    visible=$(docker exec "$NAME" sh -c 'ls /sys/fs/cgroup | grep -c -E "^(docker|system\.slice|user\.slice|init\.scope)$"' 2>/dev/null)
    host_tree=$(docker exec "$NAME" sh -c '[ -d /sys/fs/cgroup/docker ] && echo yes || echo no' 2>/dev/null)
    info "$mode: PID 1 cgroup '$own'; host's docker cgroup visible: $host_tree; top-level entries matched: $visible"
    if [ "$mode" = private ]; then
        if [ "$host_tree" = no ]; then
            result PASS "private: the container sees only its own cgroup subtree" "PID 1 in '$own'"
        else
            result FAIL "private: the container sees only its own cgroup subtree" "host's docker cgroup is visible"
        fi
    fi

    started=$(date +%s)
    docker stop -t 60 "$NAME" >/dev/null 2>&1
    took=$(($(date +%s) - started))
    code=$(docker inspect -f '{{.State.ExitCode}}' "$NAME" 2>/dev/null)
    if [ "$code" != 137 ] && [ "$took" -lt 60 ]; then
        result PASS "$mode: stops cleanly on SIGRTMIN+3" "exit code $code after $took s"
    else
        result FAIL "$mode: stops cleanly on SIGRTMIN+3" "exit code $code after $took s"
    fi
    cleanup
}

info "docker $(docker version --format '{{.Server.Version}}' 2>/dev/null), $(docker info --format 'cgroup v{{.CgroupVersion}} driver {{.CgroupDriver}}' 2>/dev/null), kernel $(uname -r)"
case $MODES in
    both) run_mode private; run_mode host ;;
    *) run_mode "$MODES" ;;
esac
printf '%s passed, %s failed\n' "$PASSED" "$FAILED"
[ "$FAILED" -eq 0 ]
