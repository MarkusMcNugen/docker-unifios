---
title: The Appdata Volume
weight: 2
---

`/unifios` is the container's one volume. Every path where UniFi OS keeps data is a link into a folder of its own here, made at the first start, so the data stays through restarts, recreates and changes of build. A folder is filled with the image's files only while it is empty; after that, what UniFi OS keeps there is left as it is.

| In `/unifios` | Path in the container | Contents |
|---|---|---|
| `data` | `/data` | UniFi OS's own data and databases, and the install's `uos_uuid` |
| `persistent` | `/persistent` | what UniFi OS keeps in `/persistent` |
| `var_lib_unifi` | `/var/lib/unifi` | UniFi Network's data |
| `var_lib_mongodb` | `/var/lib/mongodb` | UniFi Network's MongoDB database |
| `etc_rabbitmq_ssl` | `/etc/rabbitmq/ssl` | the message broker's certificates |
| `var_log_journal` | `/var/log/journal` | the systemd journal |
| `cache/installers` | | the installers downloaded from Ubiquiti, one file per build, named `unifi-os-server-<version>-<platform>` |
| `cache/unpack` | | the image from an installer while it is checked and unpacked; removed when the unpack ends |
| `cache/debian` | | the tested Debian updates, one file per package, kept for the next unpack and checked at every use |
| `last-run.json` | | the build that last ran on this data, which a later start compares with the build it is set to install ([How To Choose A Version](../../how-to/choose-a-version/#go-back-to-an-older-build)) |
| `uos-systemState.json` | | the latest system state UniFi OS reported to the UOS Server Manager, with the time it came |
| `uos-runnableStateChanged.json` | | the latest change to an application's state UniFi OS reported to the UOS Server Manager, with the time it came |
| `requested-build.json` | | the build an update asked for in UniFi OS's interface, which the next start installs when it is newer than the build `UOS_VERSION` chooses and keeps the adopted devices |
| `reset-requested.json` | | a reset asked for in UniFi OS's interface, which the next start completes |
| `reset-<date>-<time>` | | everything a reset moved aside, but `cache`, `import` and earlier resets; nothing in it is deleted |
| `adopted-devices.json` | | the models of the devices UniFi Network has adopted, as the UOS Server Manager last read them, which a start compares with the build it is set to install ([How To Choose A Version](../../how-to/choose-a-version/#keep-a-usg-supported)) |
| `import` | | A UniFi Network backup (`.unf`) to be restored, whose adopted devices each start reads and which UniFi OS's setup, signed in to a UI account, offers to restore; removed once setup has its copy or has finished without it ([How To Move From The Classic Controller](../../how-to/move-from-the-classic-controller/)). |

The folders come from Ubiquiti's installer: `/data` and `/persistent`, which Ubiquiti's own launcher always keeps, and each path the installer's `mounts.json` lists, in a folder named after its key there. A build that lists another path gets another folder. `var_log_journal` is the image's own.

## A volume for one path

A path mapped to a volume of its own, such as `-v /srv/unifios-db:/var/lib/mongodb`, uses that volume instead of a folder in `/unifios`, and an empty one is filled with the image's files. Without a volume at `/unifios`, every path needs one of its own, or the start stops and says which; the build that last ran is recorded in `/data/.unifios-last-run.json`, and the adopted devices in `/data/.unifios-adopted-devices.json`.

## Installers

An installer stays in `cache/installers` after it is unpacked, so a recreated container, or a return to a build used before, unpacks without downloading again. A cached installer is checked against its SHA-256 at every use and downloaded again when it no longer matches. Installers of builds no longer used can be deleted; one is downloaded again when a start needs it.
