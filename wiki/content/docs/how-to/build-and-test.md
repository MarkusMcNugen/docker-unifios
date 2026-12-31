---
title: How To Build And Test
weight: 2
---

The tests run on a Linux host from a tarball of the source. The build test needs Podman and Python 3; the first-boot test runs under Podman or Docker. Each removes what it made on every exit path.

```bash
git archive --format=tar.gz HEAD > source.tar.gz
```

## Build the image

```bash
docker build -t unifios .
```

The build stage compiles the bootstrapper with Rust 1.100.0 on Alpine, as a static musl binary for the platform being built, `linux/amd64` or `linux/arm64`. The image is that binary in `FROM scratch`.

## Check the bootstrapper

```bash
sh tools/tests/build-test.sh source.tar.gz
```

The crate-age check runs first, on the host: every crate in `Cargo.lock` must have been released at least 14 days earlier, except the security crates `crate-age-exceptions.toml` names. Then, in the pinned Rust 1.100.0 Alpine image: rustfmt's check, clippy over every target with warnings as errors, the unit tests, and the release build for the musl target, whose binary must come out statically linked. Each step prints `STEP <name> ok` or `STEP <name> FAILED`, and the closing `RESULT rc=0` means every step passed. The work folder is made under `/data`.

## Test a first boot

```bash
sh tools/tests/first-boot.sh source.tar.gz
ENGINE=docker CGROUP_MODE=docker sh tools/tests/first-boot.sh source.tar.gz
```

The test builds the image and starts it against Ubiquiti's real installer, on a test network of its own. It checks:

- That an appdata folder other users cannot pass through, and a container without a virtual eth0, are each refused before anything changes.
- That the unpack ends within 1800 s and systemd starts within 900 s.
- The capability bounding set systemd runs with.
- That Debian's daily apt timers are masked.
- That only sudo and D-Bus's helper have setuid or setgid bits, while UniFi Network's account can still use sudo.
- That each of the build's tested Debian updates is installed at its version.
- The install's machine ID and UniFi OS's health.
- That the UOS Server Manager connects to UniFi Core and saves UniFi OS's state in the appdata volume, and that the discovery relay runs.
- From a second container, that every listening tcp port the firewall allows is open and every other one is dropped.
- That UniFi OS's services have no task limit below the container's pids limit.
- That a support file built through setup's own request has the manager's `unifios` folder with the image's state, settings and journal and no backup, and leaves no root-owned folder behind.
- That UniFi OS sets up a local owner through its own setup request, and that the owner signs in.
- A restart requested in UniFi OS, which must end the container through the manager, and the start after it, which must not unpack again.
- A recreate, which must reuse the cached installer, leave the machine ID and the persistent journal as they are, and make the install a snakeoil key of its own.
- A record naming another build, which must clean the container's root.
- A tampered cached installer and a tampered cached Debian package, each of which must be refused and fetched again.
- A recreate over data whose last-run record lists a newer build, 99.0.0, which must be refused before anything changes, and another with `UNIFIOS_ALLOW_DOWNGRADE=true` while Debian's servers are blocked, which must install the build on Ubiquiti's packages without changing the machine ID.
- A start with `UNIFIOS_DEBIAN_UPDATES=none`, which must start UniFi OS on Ubiquiti's packages, with `UNIFIOS_ALLOW_8443=true`, which must open tcp 8443 to another container.
- A start with `UNIFIOS_DEBIAN_UPDATES=latest`, which must install Debian's newest fixes and still leave setuid bits only on sudo and D-Bus's helper.
- A forced kill, as when a stop runs past its timeout, after which UniFi OS must start again on its data and the owner must still sign in.
- A reset requested in UniFi OS, which the manager must record before ending the container, and which the next start must complete by moving UniFi OS's data into `reset-<date>-<time>`, so that UniFi OS starts without the owner set up before.
- A start on an ipvlan interface, which must add tc's ct action to its ingress, write the banner and color its lines with `UNIFIOS_COLOR=always`, and with `auto` color them only on a terminal; and a start whose ingress is taken beforehand, which must write the stateless reply rules, get replies from outside, and still open a new connection only on a published port.
- Two starts with `UOS_VERSION=live`: with Ubiquiti's community site blocked, which must log three warnings and install the catalog's newest, and with it open, which must log the newest release Ubiquiti's posts list.

Each check prints a `PASS`, `FAIL` or `INFO` line, and the closing `RESULT 0 failed` means every check passed.

With `SECURITY_REPORTS` set to a folder, the test also scans the running system once systemd is up and writes the reports there: trivy's of the image and of the assembled UniFi OS system, testssl.sh's of tcp 443 and 8444, and ZAP's baseline scan of the web interface. BishopFox's check for the login bypass fixed in 5.0.8 must find the web interface patched. `tools/security/judge.py` then checks every finding against `tools/security/accepted.tsv`, which names each kind of finding the image accepts and why, and any other finding fails the test.

| Setting | Default | Effect |
|---|---|---|
| Second argument | `latest` | The `UOS_VERSION` the test installs. |
| `ENGINE` | `podman` | The container engine: `podman` or `docker`. |
| `IMAGE` | Empty | The tag of an image that several tests share ([Use one image for several tests](#use-one-image-for-several-tests)). |
| `SECURITY_REPORTS` | Empty | A folder for the scanners' reports. Without it, the scans are skipped. |
| `CGROUP_MODE` | `podman` | `podman` lets Podman give systemd a writable cgroup tree, as Ubiquiti's own launcher does, and maps a folder to `/var/log/journal`. `docker` starts the container in Docker's private cgroup namespace, with SYS_ADMIN for the bootstrapper and tmpfs mounts for `/run` and `/tmp`. |
| `WORK_BASE` | `/data` | The folder the work folder is made in. |

## Test a move between builds

```bash
sh tools/tests/migrate.sh source.tar.gz [FROM] [TO]
```

The test installs `FROM` (default 5.1.42), sets up a local owner and adds a network in UniFi Network, then recreates the container with `TO` (default 6.0.27) over the same appdata. It checks that `TO` starts with no failed unit, that the journal still has a line written on `FROM`, that the owner still signs in, and that UniFi Network still has the network. On `TO` it checks the adopted-device record: that the UOS Server Manager writes it from UniFi Network's database, that a gateway added to the database is recorded as the container stops, and that a start reads the adopted devices from a UniFi Network backup, both waiting in `import` and as the newest automatic backup. Last, a fresh install with that backup in `import` goes through setup's import, which must restore the gateway. INFO lines report the traces of the move from bullseye to trixie.

The image installs a version older than 6.0.27 only from an address, so `FROM_URL` sets the address of `FROM`'s installer on Ubiquiti's servers. For 5.1.42 the script already has it.

## Test an import from a classic controller

```bash
sh tools/tests/classic-import.sh source.tar.gz [TO] [ROUTE]
```

The test runs UniFi Network Application 7.2.92 on its own, from a community image pinned by digest, sets up its admin, adds a network and a USG, and has it make a backup. It then starts UniFi OS Server `TO` (default 6.0.27) and restores the backup by `ROUTE`:

| `ROUTE` | Restores the backup |
|---|---|
| `import` (default) | Through setup's import, from `appdata/import`. |
| `upload` | Through setup's Restore Backup screen, uploaded, with a UI account as the owner. |
| `settings` | After setup, uploaded in UniFi OS's backup settings. |

Each route must bring back the network and the USG, which the manager must then record, with Auto Update for UniFi Network off within 600 s. With Auto Update turned on again in UniFi Core's `firmware.yaml`, the manager must restart UniFi Core to turn it off within 600 s, while UniFi Network keeps running. The owner's sign-in after a restore is reported in INFO lines.

Setup's upload takes a backup only from a signed-in UI account, so `upload` needs `UI_ACCOUNT_FILE`, a JSON file with the account's `username` and `password`. The test signs the account in as setup does and sends its UniFi Verify push, which must be approved within 600 s. The console it sets up, named unifios-test, stays in the account until it is removed there.

## Use one image for several tests

Each of the three tests above builds an image of its own. To build it only once, set `IMAGE` to the same tag for each test:

```bash
IMAGE=localhost/unifios:test sh tools/tests/first-boot.sh source.tar.gz
IMAGE=localhost/unifios:test sh tools/tests/classic-import.sh source.tar.gz
```

The first test builds the image, the later ones use it, and none of them removes it. A test fails if the tag's image was built from another source. Before you run tests at the same time, build the image with `sh tools/tests/image.sh source.tar.gz localhost/unifios:test`.

## Static checks

```bash
sh tools/security/static.sh source.tar.gz
```

hadolint reads the Dockerfile, shellcheck every shell script, actionlint the GitHub workflows, and semgrep the whole source with its Rust, secrets and security-audit rules. Each runs from an image pinned by digest. `tools/security/judge.py` checks semgrep's findings against `tools/security/accepted.tsv`, so a finding the file does not accept fails the check. Each check prints `CHECK <name> ok` or `CHECK <name> FAILED` with the scanner's own lines, and the closing `RESULT rc=0` means every check passed.

## Security assessment

```bash
bash tools/security/assess.sh markusmcnugen/unifios:latest
CONTAINER_ENGINE=docker CGROUP_MODE=docker bash tools/security/assess.sh markusmcnugen/unifios:latest
```

This starts the image on a network of its own, installs UniFi OS and attacks it from other containers. nuclei and nikto scan each open web port. ZAP spiders and actively scans the web interface twice: before UniFi OS is set up, and afterwards as the signed-in owner. `tools/security/judge.py` then checks every finding against `tools/security/accepted.tsv`. Each check prints a `PASS` or `FAIL` line, and `0 failed` means every check passed.

The assessment needs about 7 GB of free memory. Its reports are in the folder `security-assessment`; to use another folder, set `SECURITY_REPORTS`. GitHub runs the assessment of `latest` every Wednesday.
