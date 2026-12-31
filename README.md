<div align="center">

<img src="https://raw.githubusercontent.com/MarkusMcNugen/docker-unifios/main/.github/logo.png" alt="UniFi logo" width="200"/>

# UniFi OS Server

**Ubiquiti's UniFi OS Server in one container, installed on its first start from Ubiquiti's own installer and checked against Ubiquiti's SHA-256.**

[![Release](https://img.shields.io/github/actions/workflow/status/MarkusMcNugen/docker-unifios/release.yml?label=release&style=flat-square)](https://github.com/MarkusMcNugen/docker-unifios/actions/workflows/release.yml)
[![Docker pulls](https://img.shields.io/docker/pulls/markusmcnugen/unifios?style=flat-square)](https://hub.docker.com/r/markusmcnugen/unifios)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue.svg?style=flat-square)](https://github.com/MarkusMcNugen/docker-unifios/blob/main/LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-amd64%20%7C%20arm64-informational?style=flat-square)](#platforms)

**[Documentation](https://wiki.variablyconstant.com/docker-unifios/)** | [Run On Unraid](https://wiki.variablyconstant.com/docker-unifios/how-to/run-on-unraid/) | [Environment variables](https://wiki.variablyconstant.com/docker-unifios/reference/environment-variables/) | [Changelog](https://github.com/MarkusMcNugen/docker-unifios/blob/main/CHANGELOG.md)

The image contains no Ubiquiti code. UniFi OS runs under systemd with SYS_ADMIN dropped, and a firewall inside the container lets in only the ports Ubiquiti publishes.

</div>

## Features

- The newest UniFi OS Server build by default, the newest official one, or an exact version ([How To Choose A Version](https://wiki.variablyconstant.com/docker-unifios/how-to/choose-a-version/)).
- No build below 6.0.27, the first fixed against every flaw Ubiquiti's security bulletins list for UniFi OS Server.
- Ubiquiti's installer is checked against Ubiquiti's SHA-256 before anything in it is unpacked ([Security Model](https://wiki.variablyconstant.com/docker-unifios/explanation/security-model/)).
- A firewall inside the container opens the ports Ubiquiti's installer publishes, the web interface and device discovery, and drops the rest ([Ports](https://wiki.variablyconstant.com/docker-unifios/reference/ports/)).
- UniFi OS runs without SYS_ADMIN, which the start uses once and then drops.
- The Debian security updates tested with each build are installed before UniFi OS starts.
- While a USG is adopted, UniFi Network stays below 11, which no longer supports it ([Keep a USG supported](https://wiki.variablyconstant.com/docker-unifios/how-to/choose-a-version/#keep-a-usg-supported)).
- A backup from the classic controller is restored during UniFi OS's setup or after it ([How To Move From The Classic Controller](https://wiki.variablyconstant.com/docker-unifios/how-to/move-from-the-classic-controller/)).
- A 5.x install is upgraded to a 6.x build over its own data.
- All data is in one appdata folder, and an older build is refused over data a newer one has run on ([The Appdata Volume](https://wiki.variablyconstant.com/docker-unifios/reference/appdata-volume/)).

## Quick start

```bash
docker run -d --name unifios --restart unless-stopped --stop-timeout 120 --ulimit core=-1 \
  --cgroupns=private --cap-add=SYS_ADMIN --cap-add=NET_ADMIN --cap-add=NET_RAW \
  --tmpfs /run:exec --tmpfs /run/lock --tmpfs /tmp:exec \
  -p 11443:443 -p 8080:8080 -p 3478:3478/udp -p 10001:10002/udp \
  -v /srv/unifios:/unifios \
  -e UOS_SYSTEM_IP=192.168.1.10 \
  markusmcnugen/unifios
docker logs -f unifios
```

The first start downloads UniFi OS Server, about 760 MB, checks it and unpacks it, which takes a few minutes; the log shows when UniFi OS starts. Then open `https://<host>:11443/` and set it up. `UOS_SYSTEM_IP` is the address devices inform at: this host's, since devices cannot connect to the container's own address on Docker's bridge.

With `--stop-timeout 120`, UniFi OS's databases have time to close cleanly when the container stops. Without `--ulimit core=-1`, systemd logs a warning as it starts; UniFi OS's services write no core dumps either way. On a Docker host with AppArmor, such as Ubuntu, add `--security-opt apparmor=unconfined`: Docker's AppArmor profile refuses the remount the start makes for systemd.

## Why this image

Ubiquiti ships UniFi OS Server as an installer that runs the system under Podman on a Linux host. This image runs the same system in Docker, unpacked from that installer rather than rebuilt, so a Docker host such as Unraid can run it as a container. Images of the older standalone UniFi Network application run Network alone; this one runs UniFi OS around it.

Two other UniFi OS Server images are in Unraid's Community Apps. Their own repositories show how each differs from this one:

| | This image | [kronflux/docker-unifi-os-server](https://github.com/kronflux/docker-unifi-os-server) | [Gill-Bates/unifi-os-server](https://github.com/Gill-Bates/unifi-os-server) |
|---|---|---|---|
| Ubiquiti's software | Downloaded from Ubiquiti on the first start; the image has none of it. | Built into the image from Ubiquiti's installer. | Built into the image from Ubiquiti's installer. |
| Release candidates | Offered: `latest` includes them, and `stable` takes official releases only. | Official releases only, from Ubiquiti's firmware API. | Stable releases only, from Ubiquiti's download API. |
| Installer check | Ubiquiti's SHA-256, at every download. | Ubiquiti's SHA-256, when the image is built. | No hash check in its build scripts. |
| The cgroup namespace | Its own, private to the container. | The host's, with the host's cgroup tree writable. | The host's, with `/sys/fs/cgroup` mounted read-write. |
| Firewall in the container | Opens only the ports Ubiquiti publishes. | None. | None. |
| A UniFi OS update from its web interface | Installed by the next start. | Not possible in a container; a new image brings it. | A new image tag brings it; `latest` follows Ubiquiti's newest release. |
| Moving from the classic controller | Setup offers the `.unf` put in `import`, or it is restored after setup; both are tested with a backup from UniFi Network 7.2.92. | Not covered in its README. | Restored after setup, on UniFi OS's Backups tab. |
| An adopted USG | UniFi Network stays below 11, which no longer supports it, and Auto Update for Network is turned off. | Its current images have UniFi Network 11. | Not covered in its docs. |
| 5.x data on a 6.x build | Moved to where 6.x stores it, as Ubiquiti's installer does. | Linked in place; nothing is moved. | Refused; a backup is restored into new volumes. |
| Debian security updates | Each build's tested updates, installed before UniFi OS starts. | Ubiquiti's packages as shipped. | Ubiquiti's packages; fixes come with Ubiquiti's releases. |
| Architectures | Both `linux/amd64` and `linux/arm64`. | Only `linux/amd64`. | Both `linux/amd64` and `linux/arm64`. |

## Versions

| `UOS_VERSION` | Installs |
|---|---|
| `latest` (default) | The newest build in the catalog, release candidates included. |
| `stable` | The newest official build. |
| An exact version, such as `6.0.27` | That build, if it is in the catalog and not below 6.0.27. |

[catalog/uos.json](https://github.com/MarkusMcNugen/docker-unifios/blob/main/catalog/uos.json) lists every build the image can install, with its address on Ubiquiti's servers, size, SHA-256 and the UniFi Network version it bundles. A changed `UOS_VERSION` takes effect when the container is recreated, and each installer stays cached in appdata.

## Settings

`/unifios` is the volume: UniFi OS's data, UniFi Network's database and the installer cache, each in a folder of its own. The variables most setups use:

| Variable | Default | Effect |
|---|---|---|
| `UOS_VERSION` | `latest` | The build to install: `latest`, `stable`, an exact version, or `live` to look Ubiquiti's newest release up at each start. |
| `UOS_SYSTEM_IP` | | The address devices inform at. On Docker's bridge, set it to the host's address. |
| `UNIFIOS_ALLOW_8443` | `false` | Set to `true` to open TCP 8443, UniFi Network's own web port. |
| `UNIFIOS_DEBIAN_UPDATES` | `tested` | Which Debian security updates are installed: `tested`, the ones tested with each build; `none`, Ubiquiti's packages as shipped; `latest`, Debian's newest fixes at each start. |

[Environment Variables](https://wiki.variablyconstant.com/docker-unifios/reference/environment-variables/) lists every variable.

## Ports

On Docker's bridge, publish the ports your devices and features use, with device discovery as `-p 10001:10002/udp`. On a macvlan or ipvlan network such as Unraid's br0, the container has its own address, and every port the firewall opens is available there without publishing.

[Ports](https://wiki.variablyconstant.com/docker-unifios/reference/ports/) lists every port, what uses it, and the firewall's rules.

## Security

The image contains one static Rust program and nothing from Ubiquiti. UniFi OS comes from Ubiquiti's own servers, over HTTPS only. The firewall is in the container's own network namespace and never changes the host's.

[Security Model](https://wiki.variablyconstant.com/docker-unifios/explanation/security-model/) explains what is checked before UniFi OS runs, its privileges, the firewall and the oldest build it installs.

## Repository layout

| Path | Role |
|---|---|
| `Dockerfile` | The build stage, Rust 1.100.0 on Alpine, and the `FROM scratch` image. |
| `src/` | The bootstrapper: the catalog, the download, the installer and image checks, the unpack, the appdata layout, the cgroup tree and the firewall. |
| `catalog/uos.json` | The builds the image may install. |
| `scripts/uos-releases.py` | Reads Ubiquiti's release posts into the catalog. |
| `scripts/check-crate-age.py`, `crate-age-exceptions.toml`, `deny.toml` | The crate policy and cargo-deny's checks. |
| `tools/tests/` | The build, first-boot, upgrade and classic controller tests. |
| `tools/security/` | The static checks, the security assessment, and the judge of scanners' findings against `accepted.tsv`. |
| `tools/build/` | The rustc wrapper that lets the build stage load libclang. |
| `wiki/` | The wiki: tutorial, how-to, explanation and reference pages for Hugo with the Hextra theme. |

## Building and testing

```bash
git archive --format=tar.gz HEAD > source.tar.gz
sh tools/tests/build-test.sh source.tar.gz
sh tools/tests/first-boot.sh source.tar.gz                                # Podman
ENGINE=docker CGROUP_MODE=docker sh tools/tests/first-boot.sh source.tar.gz
sh tools/security/static.sh source.tar.gz
```

The build test runs the crate-age check, rustfmt, clippy with warnings as errors, the unit tests and the static musl build. The first-boot test builds the image and starts it against Ubiquiti's real installer: the unpack, systemd, the bounding set, the setuid list, the firewall seen from a second container, restarts and recreates, a tampered installer, and the downgrade guard.

## Platforms

- **Images:** `linux/amd64` and `linux/arm64`.
- **Hosts:** each release is tested on amd64 and arm64 under rootless Podman. The first-boot test also runs on amd64 under Docker on Unraid.

## Wiki

The documentation is at **[wiki.variablyconstant.com/docker-unifios](https://wiki.variablyconstant.com/docker-unifios/)**, built from the pages in [`wiki/`](https://github.com/MarkusMcNugen/docker-unifios/tree/main/wiki):

- One tutorial: your first system, from an empty folder to UniFi Network.
- Five how-to guides: choosing a version, building and testing, fixing a failure, running on Unraid, and moving from the classic controller.
- Two explanations: how the container works, and the security model.
- Five reference pages: environment variables, the appdata volume, ports, log messages, and versions and the catalog.

## Credits and influences

- **UniFi OS Server**, **UniFi Core** and **UniFi Network** are Ubiquiti's; the image downloads Ubiquiti's installer and contains none of their files.
- **[rustls](https://github.com/rustls/rustls)** with aws-lc-rs encrypts every download; **[rustables](https://gitlab.com/rustwall/rustables)** writes the firewall.

## Use of AI tools

The author used Claude (Anthropic) via the Claude Code CLI for code development assistance, documentation drafting, and test scripting during the preparation of this repository. All design decisions and the final content were determined by the author. The bootstrapper and the tests were verified by the build test, clippy, cargo-deny, shellcheck, hadolint and semgrep, and by first boots of Ubiquiti's real installer under Podman and Docker.

## License

GPL-3.0, see [LICENSE](https://github.com/MarkusMcNugen/docker-unifios/blob/main/LICENSE).

## Contributing

Issues and pull requests are welcome at [github.com/MarkusMcNugen/docker-unifios](https://github.com/MarkusMcNugen/docker-unifios). A change to the bootstrapper comes with a unit test or a check in `tools/tests/first-boot.sh` that fails without it.
