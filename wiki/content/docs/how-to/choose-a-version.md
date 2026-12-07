---
title: How To Choose A Version
weight: 1
---

`UOS_VERSION` picks the UniFi OS Server build the container installs.

| `UOS_VERSION` | Installs |
|---|---|
| `latest` (default) | the newest build in the catalog, release candidates included |
| `stable` | the newest official build in the catalog |
| an exact version, such as `5.1.42` | that build, when the catalog lists it |

The catalog is the list of builds the image knows, [catalog/uos.json](https://github.com/MarkusMcNugen/docker-unifios/blob/main/catalog/uos.json). Each entry holds the installer's address on Ubiquiti's servers, its size and SHA-256, whether the build is official, and the UniFi Network version it bundles. The catalog is part of the image, so a newer image moves `latest` and `stable` on to newer builds.

No build below 5.0.8 is offered. 5.0.8 is the first fixed against CVE-2026-34908, CVE-2026-34909 and CVE-2026-34910, the login bypass to remote command execution in Ubiquiti's Security Advisory Bulletin 064, and an exact `UOS_VERSION` below it stops the container with that reason.

## Change the build

1. Set `UOS_VERSION` in the container's settings.
2. Recreate the container. Docker applies a changed variable only to a new container.

The new container's first start takes the installer from `cache/installers` when an earlier start downloaded it, or else downloads it, checks it and unpacks it. The appdata volume keeps UniFi OS's data through the change.

## Move from a 5.x build to a 6.x build

5.x builds keep UniFi Network's data in `/var/lib/unifi`, and 6.x builds in `/data/unifi/data`. When the data last ran a 5.x build and the container is recreated with a 6.x one, the start moves Network's data to the new folder and puts Ubiquiti's own updater where UniFi OS finishes its migration, as Ubiquiti's installer does; the log names both steps. A network made in UniFi Network on 5.1.42 is there on 6.0.24.

## Install a build the catalog does not list

`UOS_INSTALLER_URL` names an installer on Ubiquiti's download servers, such as one from a release post on Ubiquiti's community site:

```bash
-e UOS_INSTALLER_URL=https://fw-download.ubnt.com/data/unifi-os-server/<installer> \
-e UOS_INSTALLER_SHA256=<the SHA-256 from the release post>
```

Without `UOS_INSTALLER_SHA256`, the installer must match the hash Ubiquiti serves beside it, at the same address followed by `.sha256sum`. `UOS_INSTALLER_SIZE`, in bytes, is checked as well when it is given. The build's version is read from the installer's file name, such as 6.0.21 in `37c2-linux-x64-6.0.21-<id>.21-x64`, unless an exact `UOS_VERSION` gives it; a file name with no version needs one. A build below 5.0.8 named this way is installed, with a warning in the log.

## Go back to an older build

Each start records the build it runs in `last-run.json`, in the appdata volume. A start asked for a build older than the one recorded stops before it installs anything:

```text
unifios: error: UniFi OS Server 6.0.24 last ran on this data and 6.0.21 is older, so its databases may not read what 6.0.24 wrote; restore a backup made by 6.0.21 or earlier, or set UNIFIOS_ALLOW_DOWNGRADE=true to install it anyway
```

An older UniFi OS may not read databases a newer one has changed, so the way back the message names first is a backup made by the older build. To install the older build over the data anyway, set `UNIFIOS_ALLOW_DOWNGRADE=true` and recreate the container. The start installs it with a warning in the log and records it as the build that last ran, so the variable can go back to `false` afterwards.
