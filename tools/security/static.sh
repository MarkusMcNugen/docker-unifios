#!/bin/sh
# Static checks of the docker-unifios source in SOURCE.tar.gz, each scanner
# run from an image pinned by digest: hadolint on the Dockerfile, shellcheck
# on every shell script, actionlint on the GitHub workflows, and semgrep's
# Rust, secrets and security-audit rules on the whole tree, whose findings
# judge.py holds against accepted.tsv.
# Each check prints `CHECK <name> ok` or `CHECK <name> FAILED` with the
# scanner's own lines, and the closing `RESULT rc=0` means every check
# passed. The work folder is removed on every exit path.
#
# usage: sh static.sh SOURCE.tar.gz
# ENGINE is podman (default) or docker; WORK_BASE is the folder the work
# folder is made in (default /data).
set -u
TARBALL=${1:?usage: sh static.sh SOURCE.tar.gz}
ENGINE=${ENGINE:-podman}
WORK=${WORK_BASE:-/data}/unifios-static-$$
HADOLINT=docker.io/hadolint/hadolint:v2.15.1@sha256:32dac94127fd60b7b7e3fbfc65e1383b9b5e25c9bfd7b8536de7a539fe68a12d
SHELLCHECK=docker.io/koalaman/shellcheck:v0.11.0@sha256:61862eba1fcf09a484ebcc6feea46f1782532571a34ed51fedf90dd25f925a8d
SEMGREP=docker.io/semgrep/semgrep:1.187.0@sha256:0c8dfa7aa1ca8c50233ec9110e8cd88d139dedd603d56507493f74c6f4b3e062
ACTIONLINT=docker.io/rhysd/actionlint:1.7.12@sha256:b1934ee5f1c509618f2508e6eb47ee0d3520686341fec936f3b79331f9315667

case $ENGINE in podman | docker) ;; *) echo "ENGINE is podman or docker" >&2; exit 2 ;; esac

cleanup() {
    rm -rf "$WORK" 2>/dev/null
    echo "cleanup done"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

mkdir -p "$WORK/src" && tar -xzf "$TARBALL" -C "$WORK/src" || exit 1
echo "INFO source $(sha256sum "$TARBALL")"
failed=0

# check NAME COMMAND...: runs COMMAND, printing its result and, when it
# fails, every line it wrote.
check() {
    name=$1
    shift
    if "$@" >"$WORK/$name.log" 2>&1; then
        echo "CHECK $name ok"
    else
        echo "CHECK $name FAILED"
        sed 's/^/  /' "$WORK/$name.log"
        failed=1
    fi
}

for image in "$HADOLINT" "$SHELLCHECK" "$SEMGREP" "$ACTIONLINT"; do
    "$ENGINE" pull -q "$image" >/dev/null || { echo "CHECK pull FAILED: $image"; exit 1; }
done

check hadolint "$ENGINE" run --rm -v "$WORK/src:/src:ro" -w /src "$HADOLINT" hadolint Dockerfile

set --
while IFS= read -r script; do
    if [ -n "$script" ]; then set -- "$@" "$script"; fi
done <<EOF
$(cd "$WORK/src" && find . -name '*.sh' -type f | sort)
EOF
echo "INFO shell scripts: $*"
check shellcheck "$ENGINE" run --rm -v "$WORK/src:/src:ro" -w /src "$SHELLCHECK" "$@"

# The tarball holds no .git, so actionlint is given its configuration and
# each workflow file instead of finding the repository itself.
set --
for workflow in "$WORK"/src/.github/workflows/*.yml; do
    if [ -f "$workflow" ]; then set -- "$@" ".github/workflows/${workflow##*/}"; fi
done
echo "INFO workflows: $*"
check actionlint "$ENGINE" run --rm -v "$WORK/src:/repo:ro" -w /repo "$ACTIONLINT" \
    -config-file .github/actionlint.yaml "$@"

mkdir -p "$WORK/reports"
if "$ENGINE" run --rm -v "$WORK/src:/src:ro" -w /src "$SEMGREP" \
    semgrep scan --metrics=off --json --config p/rust --config p/secrets --config p/security-audit /src \
    >"$WORK/reports/semgrep.json" 2>"$WORK/semgrep-run.log"; then
    check semgrep python3 -I "$WORK/src/tools/security/judge.py" "$WORK/reports" \
        "$WORK/src/tools/security/accepted.tsv" semgrep
else
    echo "CHECK semgrep FAILED: semgrep did not finish"
    sed 's/^/  /' "$WORK/semgrep-run.log"
    failed=1
fi

echo "RESULT rc=$failed"
[ "$failed" -eq 0 ]
