<div align="center">

# UniFi OS Server

**Ubiquiti's UniFi OS Server in one container, installed on its first start from Ubiquiti's own installer and checked against Ubiquiti's SHA-256.**

[Changelog](https://github.com/MarkusMcNugen/docker-unifios/blob/main/CHANGELOG.md) | [License](https://github.com/MarkusMcNugen/docker-unifios/blob/main/LICENSE)

The image holds no Ubiquiti code. UniFi OS runs under systemd with SYS_ADMIN dropped, and a firewall inside the container lets in only the ports Ubiquiti publishes.

</div>

## Features

- The newest UniFi OS Server by default, release candidates included. `UOS_VERSION=stable` keeps to Ubiquiti's newest official release, and an exact version pins one.
- No build below 5.0.8, the first fixed against CVE-2026-34908, CVE-2026-34909 and CVE-2026-34910, the login bypass to remote command execution in Ubiquiti's Security Advisory Bulletin 064.
- Ubiquiti's installer is downloaded once, checked against the SHA-256 Ubiquiti publishes beside it, then unpacked with every ZIP entry's CRC and every image layer's digest checked. A cached installer that no longer matches is downloaded again.
- An nftables firewall inside the container lets in the ports Ubiquiti's installer publishes, the web interface and device discovery, and drops the rest. Host networking, which UniFi OS cannot run on, is refused at start.
- A 5.x install asked for a 6.x build has UniFi Network's data moved to where 6.x keeps it, as Ubiquiti's installer does.
- While a USG or another gateway UniFi Network 11 no longer supports is adopted, UniFi Network stays below 11; an exact build that would drop it is refused unless `UNIFIOS_ALLOW_DEVICE_LOSS=true`.
- A UniFi Network backup put in the appdata volume's `import` folder before the first start is offered to UniFi OS setup signed in to a UI account, which restores it; with a local account, UniFi OS's backups restore it after setup.
- systemd runs without SYS_ADMIN, which the start uses once to make the container's cgroup tree writable. Only sudo and D-Bus's helper keep setuid bits, and Debian's daily apt timers are masked.
- One appdata folder holds UniFi OS's data and the installer cache, across restarts, recreates and updates. Each install has a machine ID of its own.
- An older build is refused over data a newer one has run on, unless `UNIFIOS_ALLOW_DOWNGRADE=true`.
- Each build's tested Debian security updates are downloaded from Debian, checked against the SHA-256 the image pins, and installed before UniFi OS starts. When one cannot be had, none is installed and UniFi OS starts on Ubiquiti's packages.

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

The first start downloads UniFi OS Server, about 760 MB, checks it and unpacks it, which takes a few minutes; the log says when it starts UniFi OS. Then open `https://<host>:11443/` and set it up. `UOS_SYSTEM_IP` is the address devices inform at: this host's, since devices cannot reach the container's own address on Docker's bridge.

`--stop-timeout 120` gives UniFi OS's databases time to close cleanly when the container stops. `--ulimit core=-1` lets systemd raise its core-dump limit as it starts, which it otherwise reports with a warning; the image keeps UniFi OS's services from writing core dumps. On a Docker host with AppArmor, such as Ubuntu, add `--security-opt apparmor=unconfined`: Docker's AppArmor profile refuses the remount the start makes for systemd.

## Why this image

Ubiquiti ships UniFi OS Server as an installer that runs the system under Podman on a Linux host. This image runs the same system in Docker, unpacked from that installer rather than rebuilt, so a Docker host such as Unraid can run it as a container. Images of the older standalone UniFi Network application run Network alone; this one runs UniFi OS around it.

## Versions

| `UOS_VERSION` | Installs |
|---|---|
| `latest` (default) | the newest build in the catalog, release candidates included |
| `stable` | the newest official build |
| an exact version, such as `5.1.42` | that build, if it is in the catalog and not below 5.0.8 |

[catalog/uos.json](https://github.com/MarkusMcNugen/docker-unifios/blob/main/catalog/uos.json) lists every build the image knows, with its address on Ubiquiti's servers, size, SHA-256 and the UniFi Network version it bundles. A changed `UOS_VERSION` takes effect when the container is recreated, and each installer stays cached in appdata.

## Settings

`/unifios` is the volume: UniFi OS's data, UniFi Network's database and the installer cache, each in a folder of its own.

| Variable | Default | Does |
|---|---|---|
| `UOS_VERSION` | `latest` | the build to install: `latest`, `stable`, an exact version, or `live` to look Ubiquiti's newest release up at each start |
| `UOS_SYSTEM_IP` | | the address devices inform at, given to UniFi Network |
| `UNIFIOS_ALLOW_8443` | `false` | `true` opens tcp 8443, UniFi Network's own web port |
| `UNIFIOS_FIREWALL` | `true` | `false` starts UniFi OS without the firewall |
| `UNIFIOS_ALLOW_DOWNGRADE` | `false` | `true` installs an older build over data a newer one has run on |
| `UNIFIOS_ALLOW_DEVICE_LOSS` | `false` | `true` installs a build whose UniFi Network no longer supports an adopted device, such as a USG |
| `UNIFIOS_IMPORT_FILE` | | A UniFi Network backup elsewhere than `/unifios/import`, which each start reads and setup signed in to a UI account offers to restore. |
| `UNIFIOS_MANAGER` | `true` | `false` leaves out the UOS Server Manager, which carries out updates, resets and restarts asked for in UniFi OS, offers setup the backup, keeps the adopted-device record and adds the image's state to support files |
| `UNIFIOS_DEBIAN_UPDATES` | `tested` | `none` keeps Ubiquiti's packages; `latest` installs Debian's newest fixes at each start |
| `UNIFIOS_COLOR` | `always` | the start's banner and log lines in color; `auto` only with a terminal, `never` plain, as `NO_COLOR` also asks |
| `UOS_INSTALLER_URL` | | an installer on Ubiquiti's servers that is not in the catalog, with `UOS_INSTALLER_SHA256` and `UOS_INSTALLER_SIZE` |
| `UOS_UUID` | | the install's version 5 UUID, kept in appdata after the first start |

## Ports

The firewall opens these and drops everything else that arrives. tcp 80 and 443 and udp 10001 and 10002 are the image's own; the rest are the ports Ubiquiti's installer lists.

| Port | Use |
|---|---|
| tcp 443, tcp 80 | the web interface |
| tcp 8080 | device inform |
| udp 3478 | STUN |
| udp 10001 | device discovery |
| udp 10002 | the image's discovery relay, which passes each datagram on to udp 10001 inside the container |
| udp 10003 | UniFi OS |
| udp 5514 | remote syslog from devices |
| tcp 6789 | speed test |
| tcp 8444, tcp 8880 to 8882 | the hotspot portal |
| tcp 5671, tcp 28082 | UniFi Network |
| tcp 9543 | Identity Hub |

On Docker's bridge, publish the ports your devices and features use, with host udp 10001 going to the container's udp 10002: Docker passes each discovery broadcast in as a datagram one socket receives, and the relay sends it on to both of UniFi OS's listeners on udp 10001. On a macvlan or ipvlan network such as Unraid's br0, the container has its own address and every port above answers there.

## Security

- The image holds the bootstrapper alone: a static Rust program in a `FROM scratch` image. UniFi OS comes from Ubiquiti's own servers, over HTTPS only, and nothing is unpacked before every check has passed.
- The start needs SYS_ADMIN once, to make the container's private cgroup tree writable for systemd, then drops it from every capability set; UniFi OS runs without it.
- The firewall is one nftables table in the container's own network namespace, written before UniFi OS starts. A namespace that shows the host's devices or another program's sockets is left without rules, so host networking never has the host's firewall touched. On an ipvlan or macvlan network such as Unraid's br0, where packets can arrive carrying the host's connection tracking, tc's ct action tracks them again in the container, or, on a kernel without it, replies pass by their shape.
- Setuid and setgid bits stay only on sudo, which UniFi OS's services use, and on D-Bus's activation helper.
- Builds before 5.0.8 are refused unless an installer address names one, and then with a warning.

## Repository layout

| Path | Role |
|---|---|
| `Dockerfile` | the build stage, Rust 1.100.0 on Alpine, and the `FROM scratch` image |
| `src/` | the bootstrapper: the catalog, the download, the installer and image checks, the unpack, the appdata layout, the cgroup tree and the firewall |
| `catalog/uos.json` | the builds the image may install |
| `scripts/uos-releases.py` | reads Ubiquiti's release posts into the catalog |
| `scripts/check-crate-age.py`, `crate-age-exceptions.toml`, `deny.toml` | the crate policy and cargo-deny's checks |
| `tools/zen3/` | the build test and the first-boot test |
| `tools/security/` | the static checks and the judge of scanners' findings against `accepted.tsv` |
| `tools/build/` | the rustc wrapper that lets the build stage load libclang |
| `wiki/` | the wiki: how-to, explanation and reference pages for Hugo with the Hextra theme |

## Building and testing

```bash
git archive --format=tar.gz HEAD > source.tar.gz
sh tools/zen3/build-test.sh source.tar.gz
sh tools/zen3/first-boot.sh source.tar.gz                                # Podman
ENGINE=docker CGROUP_MODE=docker sh tools/zen3/first-boot.sh source.tar.gz
sh tools/security/static.sh source.tar.gz
```

The build test runs the crate-age check, rustfmt, clippy with warnings as errors, the unit tests and the static musl build. The first-boot test builds the image and starts it against Ubiquiti's real installer: the unpack, systemd, the bounding set, the setuid list, the firewall seen from a second container, restarts and recreates, a tampered installer, and the downgrade guard.

## Platforms

- **Images:** `linux/amd64`; the Dockerfile also builds `linux/arm64`, for which Ubiquiti publishes an installer too.
- **Hosts:** the first-boot test runs on amd64 under rootless Podman and under Docker on Unraid.

## Credits and influences

- **UniFi OS Server**, **UniFi Core** and **UniFi Network** are Ubiquiti's; the image downloads Ubiquiti's installer and carries none of their files.
- **[rustls](https://github.com/rustls/rustls)** with aws-lc-rs carries every download; **[rustables](https://gitlab.com/rustwall/rustables)** writes the firewall.

## Use of AI tools

The author used Claude (Anthropic) via the Claude Code CLI for code development assistance, documentation drafting, and test scripting during the preparation of this repository. All design decisions and the final content were determined by the author. The bootstrapper and the tests were verified by the build test, clippy, cargo-deny, shellcheck, hadolint and semgrep, and by first boots of Ubiquiti's real installer under Podman and Docker.

## License

GPL-3.0, see [LICENSE](https://github.com/MarkusMcNugen/docker-unifios/blob/main/LICENSE).

## Contributing

Issues and pull requests are welcome at [github.com/MarkusMcNugen/docker-unifios](https://github.com/MarkusMcNugen/docker-unifios). A change to the bootstrapper comes with a unit test or a check in `tools/zen3/first-boot.sh` that fails without it.
