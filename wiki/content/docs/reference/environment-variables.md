---
title: Environment Variables
weight: 1
---

Every variable the container reads. All are optional. An empty value counts as unset, and spaces around a value are dropped. A value the image does not accept stops the container with a message naming the variable, before anything is changed.

| Variable | Default | Accepted values | Effect |
|---|---|---|---|
| `UOS_VERSION` | `latest` | `latest`, `live`, `stable`, or a version the catalog lists, such as `6.0.27` | The UniFi OS Server build to install ([How To Choose A Version](../../how-to/choose-a-version/)). `latest` is the newest build, release candidates included, and `stable` the newest official one. `live` looks Ubiquiti's release posts up at each start and installs a newer release than the catalog's, or the catalog's newest, with warning lines, when the posts cannot be read ([Follow Ubiquiti's newest release](../../how-to/choose-a-version/#follow-ubiquitis-newest-release)). A version below 6.0.27 is refused. |
| `UOS_SYSTEM_IP` | empty | a host name or an address: letters, digits, `.`, `-` and `:` | The address UniFi Network tells devices to inform at, written at each start as `system_ip` in its `system.properties`. On Docker's bridge it is the host's address, since devices cannot connect to the container's own |
| `UNIFIOS_ALLOW_8443` | `false` | `true`, `false` | `true` opens tcp 8443, UniFi Network's own web port, in the firewall ([Ports](../ports/)) |
| `UNIFIOS_FIREWALL` | `true` | `true`, `false` | `false` starts UniFi OS without writing the firewall |
| `UNIFIOS_ALLOW_DOWNGRADE` | `false` | `true`, `false` | `true` installs a build older than the one that last ran on the data, with a warning in the log ([How To Choose A Version](../../how-to/choose-a-version/#go-back-to-an-older-build)) |
| `UNIFIOS_ALLOW_DEVICE_LOSS` | `false` | `true`, `false` | Set to `true` to install the build `UOS_VERSION` names even when its UniFi Network no longer supports an adopted device, such as a USG, with a warning in the log, and to leave UniFi OS's Auto Update for UniFi Network as it is set ([How To Choose A Version](../../how-to/choose-a-version/#keep-a-usg-supported)). |
| `UNIFIOS_IMPORT_FILE` | empty: a `.unf` in `/unifios/import` | the path of a `.unf` file in the container | A UniFi Network backup whose adopted devices each start reads, so that the build it installs keeps them, and which UniFi OS's setup, signed in to a UI account, offers to restore. The file is never removed ([How To Move From The Classic Controller](../../how-to/move-from-the-classic-controller/)). |
| `UNIFIOS_MANAGER` | `true` | `true`, `false` | `false` does not run the UOS Server Manager, the image's service that replies to UniFi Core on its supervisor socket ([How The Container Works](../../explanation/how-the-container-works/#while-it-runs)). Only the manager performs an update, a reset, a restart or a power-off asked for in UniFi OS's interface, offers setup the backup waiting to be imported, adds the image's state to a support file, and keeps `adopted-devices.json`, the record of adopted devices each start checks the build against. Without it, a start goes by the record as the manager last wrote it, if it ever ran, or else by the newest automatic backup ([How To Choose A Version](../../how-to/choose-a-version/#keep-a-usg-supported)) |
| `UNIFIOS_DEBIAN_UPDATES` | `tested` | `tested`, `none`, `latest` | `tested` installs, at each unpack, the Debian security updates the image pins for the build, each checked against its SHA-256; when one cannot be had, none is installed. `none` keeps Ubiquiti's packages as shipped. `latest` has apt install Debian's newest fixes from the build's own sources at each start. Setuid bits an update gives back are cleared again ([How The Container Works](../../explanation/how-the-container-works/)) |
| `UNIFIOS_COLOR` | `always` | `always`, `auto`, `never` | Whether the start writes its banner and its log lines in color ([Log Messages](../log-messages/)). `auto` colors them only when the container has a terminal, as `docker run -t` gives it |
| `NO_COLOR` | empty | any value | Set, turns the start's color off whatever `UNIFIOS_COLOR` says, as [no-color.org](https://no-color.org/) sets out for programs |
| `UOS_INSTALLER_URL` | empty | an `https://` address on `fw-download.ubnt.com`, `fw-download.ui.com` or `dl.ui.com`, with no port and no credentials | Installs that installer instead of a build from the catalog. Its version is `UOS_VERSION` when that is set, or else the version in the installer's file name |
| `UOS_INSTALLER_SHA256` | empty: the hash Ubiquiti serves at the installer's address followed by `.sha256sum` | 64 hexadecimal digits | The SHA-256 the installer `UOS_INSTALLER_URL` names must match |
| `UOS_INSTALLER_SIZE` | empty: the size is not checked | a whole number of bytes | The size the installer `UOS_INSTALLER_URL` names must have |
| `UOS_UUID` | empty: a new one at the first start | a version 5 UUID | The install's identity in UniFi OS, from which its machine ID is also made. Once UniFi OS has saved one in `/data/uos_uuid`, the saved one is used and this variable is ignored |

`true` and `false` may be written in any case.

UniFi OS's own settings, its accounts, sites, devices and applications, are made in its web interface and kept in the appdata volume ([The Appdata Volume](../appdata-volume/)).
