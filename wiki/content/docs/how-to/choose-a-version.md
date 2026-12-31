---
title: How To Choose A Version
weight: 1
---

`UOS_VERSION` picks the UniFi OS Server build the container installs.

| `UOS_VERSION` | Installs |
|---|---|
| `latest` (default) | The newest build in the catalog, release candidates included. |
| `live` | The newest release on Ubiquiti's release posts, looked up at each start, when it is newer than the catalog's; the catalog's newest otherwise. |
| `stable` | The newest official build in the catalog. |
| An exact version, such as `6.0.27` | That build, when the catalog lists it. |

The catalog is the list of builds the image can install, [catalog/uos.json](https://github.com/MarkusMcNugen/docker-unifios/blob/main/catalog/uos.json). Each entry has the installer's address on Ubiquiti's servers, its size and SHA-256, whether the build is official, and the UniFi Network version it bundles. The catalog is part of the image, so a newer image moves `latest` and `stable` on to newer builds.

No build below 6.0.27 is offered. 6.0.27 is the first fixed against every flaw Ubiquiti's Security Advisory Bulletins 064, 066, 067 and 075 list for UniFi OS Server, among them a login bypass to remote command execution and three authentication bypasses, and an exact `UOS_VERSION` below it stops the container with that reason. No 5.x build is fixed against 075, so data from a 5.x build moves to 6.0.27 as below.

## Change the build

1. Set `UOS_VERSION` in the container's settings.
2. Recreate the container. Docker applies a changed variable only to a new container.

The new container's first start takes the installer from `cache/installers` when an earlier start downloaded it, or else downloads it, checks it and unpacks it. UniFi OS's data stays in the appdata volume through the change.

## Move from a 5.x build to a 6.x build

5.x builds store UniFi Network's data in `/var/lib/unifi`, and 6.x builds in `/data/unifi/data`. When the data last ran a 5.x build and the container is recreated with a 6.x one, the start moves Network's data to the new folder and puts Ubiquiti's own updater where UniFi OS finishes its migration, as Ubiquiti's installer does; the log lists both steps. A network made in UniFi Network on 5.1.42 is there on 6.0.24.

## Keep a USG supported

UniFi Core, UniFi OS's own service, lists four gateways as legacy: the models UGW3 (the USG), UGW4, UGW8 and UGWXG. While one is adopted, it refuses updates to UniFi Network 11.0.0 or later. A Network that has run version 11 cannot go back, so the image also stops Network 11 from arriving:

- With `latest`, `live` or `stable`, a start installs the newest build of that choice whose UniFi Network still supports an adopted gateway, and the log shows that build and the gateway.
- An exact `UOS_VERSION` whose UniFi Network drops an adopted gateway stops the start before anything is installed, with an error that shows the newest build that still supports it.
- While UniFi Network sees or has adopted one of the four, UniFi OS's Auto Update for UniFi Network is turned off. UniFi Core's refusal counts only adopted gateways, so a USG restored after setup could otherwise be lost to Network's weekly update first.
- Setting `UNIFIOS_ALLOW_DEVICE_LOSS=true` installs such a build anyway, with a warning in the log, and leaves Auto Update as it is set in UniFi OS.

The UOS Server Manager reads the adopted devices from UniFi Network's database each time Network reports a change and as the container stops, and with each report the devices UniFi Core lists from Network's reports, adopted or not. It saves their models in `adopted-devices.json` in the appdata volume. A start without that file, such as the first one after an older image, reads the newest of Network's automatic backups; with neither, UniFi Network stays below 11 until the manager has read the devices. A gateway Network sees but has not adopted does not stop a build that drops it; the start logs a warning with the newest build that still supports it.

Auto Update is turned off before each start of UniFi Core. While UniFi OS runs, the manager restarts UniFi Core to turn it off whenever it finds it on, once setup has finished and no application is installing or updating. The other applications still update on UniFi OS's schedule, as UniFi OS's Updates page leaves them when Network's Auto Update is turned off there.

To restore a backup into a new container, such as one from a UniFi Network Application installed on its own, put the `.unf` in the appdata volume's `import` folder, or set `UNIFIOS_IMPORT_FILE` to its path, before the first start. The start reads the devices the backup lists and installs a build that still supports them. Signed in to a UI account, UniFi OS Server 6.0.24's setup then offers the backup on its Import Your Existing UniFi Network step, whose Finish restores the backup's UniFi Network data; Continue Without Importing leaves it out. After Finish, signing in with the owner named in setup can be refused for some minutes while UniFi OS finishes the import; in tests it worked within 20 minutes.

A backup in `import` is removed once setup has its copy, or once setup has finished without it, since it contains the network's Wi-Fi keys and admin password hashes; a file set in `UNIFIOS_IMPORT_FILE` is never removed. After setup, UniFi OS's own restore, on the Backups tab of its Control Plane, takes a backup at any time ([How To Move From The Classic Controller](../move-from-the-classic-controller/)).

## Follow Ubiquiti's newest release

`UOS_VERSION=live` reads UniFi OS Server's release posts on Ubiquiti's community site at each start, through the API the site's own pages use, and installs the newest release of any stage when it is newer than the catalog's newest. Its installer is checked against the SHA-256 Ubiquiti serves beside it. When the posts cannot be read, the start installs the catalog's newest and logs warnings about it, and the next start looks again. While a legacy gateway is adopted, the start installs the catalog's choice instead of a newer release, since the catalog does not record which UniFi Network that release bundles; `UNIFIOS_ALLOW_DEVICE_LOSS=true` installs it anyway.

## Install a build the catalog does not list

`UOS_INSTALLER_URL` is the address of an installer on Ubiquiti's download servers, such as one from a release post on Ubiquiti's community site:

```bash
-e UOS_INSTALLER_URL=https://fw-download.ubnt.com/data/unifi-os-server/<installer> \
-e UOS_INSTALLER_SHA256=<the SHA-256 from the release post>
```

Without `UOS_INSTALLER_SHA256`, the installer must match the hash Ubiquiti serves beside it, at the same address followed by `.sha256sum`. `UOS_INSTALLER_SIZE`, in bytes, is checked as well when it is set. The build's version is read from the installer's file name, such as 6.0.21 in `37c2-linux-x64-6.0.21-<id>.21-x64`, unless `UOS_VERSION` is an exact version; a file name with no version needs one. A build below 6.0.27 set this way is installed, with a warning in the log.

## Go back to an older build

Each start records the build it runs in `last-run.json`, in the appdata volume. A start set to a build older than the one recorded stops before it installs anything:

```text
unifios: error: UniFi OS Server 6.0.24 last ran on this data and 6.0.21 is older, so its databases may not read what 6.0.24 wrote; restore a backup made by 6.0.21 or earlier, or set UNIFIOS_ALLOW_DOWNGRADE=true to install it anyway
```

An older UniFi OS may not read databases a newer one has changed, so the first way back in the message is a backup made by the older build. To install the older build over the data anyway, set `UNIFIOS_ALLOW_DOWNGRADE=true` and recreate the container. The start installs it with a warning in the log and records it as the build that last ran, so the variable can go back to `false` afterwards. After a downgrade, the systemd journal in the appdata volume may start afresh; after an upgrade it goes on.
