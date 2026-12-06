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

- that the unpack ends within 1800 s and systemd starts within 900 s;
- systemd's bounding set;
- that Debian's daily apt timers are masked;
- that only sudo and D-Bus's helper keep setuid or setgid bits, while UniFi Network's account can still use sudo;
- the install's machine ID and UniFi OS's health;
- from a second container, that every listening tcp port the firewall allows answers and every other one is dropped;
- a restart, which must not unpack again;
- a recreate, which must reuse the cached installer and keep the machine ID;
- a record naming another build, which must clean the container's root;
- a tampered cached installer, which must be refused and downloaded again;
- a recreate asking for the older 6.0.21, which must be refused before anything changes, and another with `UNIFIOS_ALLOW_DOWNGRADE=true`, which must install it and keep the machine ID.

Each check prints a `PASS`, `FAIL` or `INFO` line.

| Setting | Default | Does |
|---|---|---|
| second argument | `latest` | the `UOS_VERSION` the test installs |
| `ENGINE` | `podman` | `podman` or `docker` |
| `CGROUP_MODE` | `podman` | `podman` lets Podman give systemd a writable cgroup tree, as Ubiquiti's own launcher does, and maps a folder to `/var/log/journal`; `docker` starts the container in Docker's private cgroup namespace with SYS_ADMIN for the bootstrapper and tmpfs mounts for `/run` and `/tmp` |
| `WORK_BASE` | `/data` | the folder the work folder is made in |

## Static checks

```bash
sh tools/security/static.sh source.tar.gz
```

hadolint reads the Dockerfile, shellcheck every shell script and semgrep the whole source. Each runs from an image pinned by digest, and the script prints every finding.
