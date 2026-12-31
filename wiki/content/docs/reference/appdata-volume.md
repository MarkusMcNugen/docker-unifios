---
title: The Appdata Volume
weight: 2
---

`/unifios` is the container's one volume. Every path where UniFi OS saves data is a link to a folder of its own here, made at the first start, so the data stays through restarts, recreates and changes of build. A folder is filled with the image's files only while it is empty; after that, its contents are left as they are.

| In `/unifios` | Path in the container | Contents |
|---|---|---|
| `data` | `/data` | UniFi OS's own data and databases, and the install's `uos_uuid`. |
| `persistent` | `/persistent` | What UniFi OS saves in `/persistent`. |
| `var_lib_unifi` | `/var/lib/unifi` | UniFi Network's data. |
| `var_lib_mongodb` | `/var/lib/mongodb` | UniFi Network's MongoDB database. |
| `etc_rabbitmq_ssl` | `/etc/rabbitmq/ssl` | The message broker's certificates. |
| `var_log_journal` | `/var/log/journal` | The systemd journal. |
| `cache/installers` | | The installers downloaded from Ubiquiti, one file per build, each named `unifi-os-server-<version>-<platform>`. |
| `cache/unpack` | | The image from an installer while it is checked and unpacked. It is removed when the unpack ends. |
| `cache/debian` | | The tested Debian updates, one file per package, saved for the next unpack and checked at every use. |
| `last-run.json` | | The build that last ran on this data. A later start compares it with the build it is set to install ([How To Choose A Version](../../how-to/choose-a-version/#go-back-to-an-older-build)). |
| `uos-systemState.json` | | The latest system state UniFi OS reported to the UOS Server Manager, with the time it came. |
| `uos-runnableStateChanged.json` | | The latest change to an application's state that UniFi OS reported to the UOS Server Manager, with the time it came. |
| `requested-build.json` | | The build of an update requested in UniFi OS's interface. The next start installs it when it is newer than the build `UOS_VERSION` chooses and still supports the adopted devices. |
| `reset-requested.json` | | A reset requested in UniFi OS's interface, which the next start completes. |
| `reset-<date>-<time>` | | Everything a reset moved aside, except `cache`, `import` and earlier resets. Nothing in it is deleted. |
| `adopted-devices.json` | | The models of the devices UniFi Network has adopted, as the UOS Server Manager last read them. A start compares them with the build it is set to install ([How To Choose A Version](../../how-to/choose-a-version/#keep-a-usg-supported)). |
| `import` | | A UniFi Network backup (`.unf`) to be restored, whose adopted devices each start reads and which UniFi OS's setup, signed in to a UI account, offers to restore. It is removed once setup has its copy or has finished without it ([How To Move From The Classic Controller](../../how-to/move-from-the-classic-controller/)). |

The folders come from Ubiquiti's installer: `/data` and `/persistent`, which Ubiquiti's own launcher always maps, and each path the installer's `mounts.json` lists, in a folder named after its key there. A build that lists another path gets another folder. `var_log_journal` is the image's own.

## A volume for one path

A path mapped to a volume of its own, such as `-v /srv/unifios-db:/var/lib/mongodb`, uses that volume instead of a folder in `/unifios`, and an empty one is filled with the image's files. Without a volume at `/unifios`, every path needs one of its own, or the start stops with an error that shows the path; the build that last ran is recorded in `/data/.unifios-last-run.json`, and the adopted devices in `/data/.unifios-adopted-devices.json`.

## Installers

An installer stays in `cache/installers` after it is unpacked, so a recreated container, or a return to a build used before, unpacks without downloading again. A cached installer is checked against its SHA-256 at every use and downloaded again when it no longer matches. Installers of builds no longer used can be deleted; one is downloaded again when a start needs it.
