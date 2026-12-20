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
sh tools/zen3/build-test.sh source.tar.gz
```

The crate-age check runs first, on the host: every crate in `Cargo.lock` must have been released at least 14 days earlier, except the security crates `crate-age-exceptions.toml` names. Then, in the pinned Rust 1.100.0 Alpine image: rustfmt's check, clippy over every target with warnings as errors, the unit tests, and the release build for the musl target, whose binary must come out statically linked. Each step prints `STEP <name> ok` or `STEP <name> FAILED`, and the closing `RESULT rc=0` means every step passed. The work folder is made under `/data`.

## Test a first boot

```bash
sh tools/zen3/first-boot.sh source.tar.gz
ENGINE=docker CGROUP_MODE=docker sh tools/zen3/first-boot.sh source.tar.gz
```

The test builds the image and starts it against Ubiquiti's real installer, on a test network of its own. It checks:

- that an appdata folder other users cannot pass through, and a container without a virtual eth0, are each refused before anything changes;
- that the unpack ends within 1800 s and systemd starts within 900 s;
- systemd's bounding set;
- that Debian's daily apt timers are masked;
- that only sudo and D-Bus's helper keep setuid or setgid bits, while UniFi Network's account can still use sudo;
- that each of the build's tested Debian updates is installed at its version;
- the install's machine ID and UniFi OS's health;
- that the UOS Server Manager connects to UniFi Core and keeps UniFi OS's state in the appdata volume, and that the discovery relay runs;
- from a second container, that every listening tcp port the firewall allows answers and every other one is dropped;
- that UniFi OS's services have no task limit below the container's pids limit;
- that a support file built through setup's own request holds the manager's `unifios` folder with the image's state, settings and journal and no backup, and leaves no root-owned folder behind;
- that UniFi OS sets up a local owner through its own setup request, and that the owner signs in;
- a restart asked for in UniFi OS, which must end the container through the manager, and the start after it, which must not unpack again;
- a recreate, which must reuse the cached installer, keep the machine ID and what the persistent journal holds, and make the install a snakeoil key of its own;
- a record naming another build, which must clean the container's root;
- a tampered cached installer and a tampered cached Debian package, each of which must be refused and fetched again;
- a recreate asking for the older 6.0.21, which must be refused before anything changes, and another with `UNIFIOS_ALLOW_DOWNGRADE=true` while Debian's servers cannot be reached, which must install it on Ubiquiti's packages and keep the machine ID;
- `UNIFIOS_DEBIAN_UPDATES=none`, which must start UniFi OS on Ubiquiti's packages, with `UNIFIOS_ALLOW_8443=true`, which must let tcp 8443 answer from another container;
- `UNIFIOS_DEBIAN_UPDATES=latest`, which must install Debian's newest fixes and still leave setuid bits only on sudo and D-Bus's helper;
- a forced kill, as when a stop runs past its timeout, after which UniFi OS must start again on its data and the owner must still sign in;
- a reset asked for in UniFi OS, which the manager must record before ending the container, and which the next start must carry out by moving UniFi OS's data into `reset-<date>-<time>`, so that UniFi OS starts without the owner set up before;
- a start on an ipvlan interface, which must add tc's ct action to its ingress, write the banner and color its lines with `UNIFIOS_COLOR=always`, and with `auto` color them only on a terminal; and a start whose ingress is taken beforehand, which must write the stateless reply rules, get answers from outside, and still open a new connection only on a published port;
- two starts with `UOS_VERSION=live`: with Ubiquiti's community site out of reach, which must say so in three warning lines and install the catalog's newest, and with it in reach, which must name the newest release Ubiquiti's posts list.

Each check prints a `PASS`, `FAIL` or `INFO` line, and the closing `RESULT 0 failed` means every check passed.

With `SECURITY_REPORTS` set to a folder, the test also scans the running system once systemd is up and writes the reports there: trivy's of the image and of the assembled UniFi OS system, testssl.sh's of tcp 443 and 8444, and ZAP's baseline scan of the web interface. BishopFox's check for the login bypass fixed in 5.0.8 must find the web interface patched. `tools/security/judge.py` then holds every finding against `tools/security/accepted.tsv`, which names each kind of finding the image accepts and why, and any other finding fails the test.

| Setting | Default | Does |
|---|---|---|
| second argument | `latest` | the `UOS_VERSION` the test installs |
| `ENGINE` | `podman` | `podman` or `docker` |
| `SECURITY_REPORTS` | | a folder for the scanners' reports; unset, the scans are skipped |
| `CGROUP_MODE` | `podman` | `podman` lets Podman give systemd a writable cgroup tree, as Ubiquiti's own launcher does, and maps a folder to `/var/log/journal`; `docker` starts the container in Docker's private cgroup namespace with SYS_ADMIN for the bootstrapper and tmpfs mounts for `/run` and `/tmp` |
| `WORK_BASE` | `/data` | the folder the work folder is made in |

## Test a move between builds

```bash
sh tools/zen3/migrate.sh source.tar.gz [FROM] [TO]
```

The test installs `FROM` (default 5.1.42), sets up a local owner and adds a network in UniFi Network, then recreates the container with `TO` (default 6.0.24) over the same appdata. It checks that `TO` starts with no failed unit, that the journal keeps a line written on `FROM`, that the owner still signs in, and that UniFi Network still holds the network. On `TO` it checks the adopted-device record: that the UOS Server Manager writes it from UniFi Network's database, that a gateway added to the database is recorded as the container stops, and that a start reads the adopted devices from a UniFi Network backup, both waiting in `import` and as the newest automatic backup. Last, a fresh install with that backup in `import` goes through setup's import, which must restore the gateway. INFO lines report the traces of the move from bullseye to trixie.

## Test an import from a classic controller

```bash
sh tools/zen3/classic-import.sh source.tar.gz [TO] [ROUTE]
```

The test runs UniFi Network Application 7.2.92 on its own, from a community image pinned by digest, sets up its admin, adds a network and a USG, and has it make a backup. It then starts UniFi OS Server `TO` (default 6.0.24) and restores the backup by `ROUTE`:

| `ROUTE` | Restores the backup |
|---|---|
| `import` (default) | through setup's import, from `appdata/import` |
| `upload` | through setup's Restore Backup screen, uploaded, with a UI account as the owner |
| `settings` | after setup, uploaded in UniFi OS's backup settings |

Each route must bring back the network and the USG, which the manager must then record. The owner's sign-in after a restore is reported in INFO lines.

Setup's upload takes a backup only from a signed-in UI account, so `upload` needs `UI_ACCOUNT_FILE`, a JSON file with the account's `username` and `password`. The test signs the account in as setup does and sends its UniFi Verify push, which must be approved within 600 s. The console it sets up, named unifios-test, stays in the account until it is removed there.

## Static checks

```bash
sh tools/security/static.sh source.tar.gz
```

hadolint reads the Dockerfile, shellcheck every shell script, actionlint the GitHub workflows, and semgrep the whole source with its Rust, secrets and security-audit rules. Each runs from an image pinned by digest. `tools/security/judge.py` holds semgrep's findings against `tools/security/accepted.tsv`, so a finding the file does not accept fails the check. Each check prints `CHECK <name> ok` or `CHECK <name> FAILED` with the scanner's own lines, and the closing `RESULT rc=0` means every check passed.
