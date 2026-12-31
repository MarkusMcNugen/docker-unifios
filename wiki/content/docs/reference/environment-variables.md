---
title: Environment Variables
weight: 1
---

Every variable the container reads. All are optional. An empty value counts as unset, and spaces around a value are dropped. If a value is not accepted, the container stops before anything is changed, with a message that shows the variable.

| Variable | Default | Accepted values | Effect |
|---|---|---|---|
| `UOS_VERSION` | `latest` | `latest`, `live`, `stable`, or a version in the catalog, such as `6.0.27`. | The UniFi OS Server build to install ([How To Choose A Version](../../how-to/choose-a-version/)). `latest` is the newest build, release candidates included, and `stable` the newest official one. `live` looks Ubiquiti's release posts up at each start and installs a newer release than the catalog's, or the catalog's newest, with warning lines, when the posts cannot be read ([Follow Ubiquiti's newest release](../../how-to/choose-a-version/#follow-ubiquitis-newest-release)). A version below 6.0.27 is refused. |
| `UOS_SYSTEM_IP` | Empty | A host name or an address: letters, digits, `.`, `-` and `:`. | The address UniFi Network tells devices to inform at, written at each start as `system_ip` in its `system.properties`. On Docker's bridge it is the host's address, since devices cannot connect to the container's own. |
| `UNIFIOS_ALLOW_8443` | `false` | `true`, `false` | `true` opens TCP 8443, UniFi Network's own web port, in the firewall ([Ports](../ports/)). |
| `UNIFIOS_FIREWALL` | `true` | `true`, `false` | `false` starts UniFi OS without writing the firewall. |
| `UNIFIOS_ALLOW_DOWNGRADE` | `false` | `true`, `false` | `true` installs a build older than the one that last ran on the data, with a warning in the log ([How To Choose A Version](../../how-to/choose-a-version/#go-back-to-an-older-build)). |
| `UNIFIOS_ALLOW_DEVICE_LOSS` | `false` | `true`, `false` | `true` installs the build `UOS_VERSION` is set to even when its UniFi Network no longer supports an adopted device, such as a USG, with a warning in the log, and leaves UniFi OS's Auto Update for UniFi Network as it is set ([How To Choose A Version](../../how-to/choose-a-version/#keep-a-usg-supported)). |
| `UNIFIOS_IMPORT_FILE` | Empty: a `.unf` in `/unifios/import`. | The path of a `.unf` file in the container. | A UniFi Network backup whose adopted devices each start reads, so that the build it installs still supports them, and which UniFi OS's setup, signed in to a UI account, offers to restore. The file is never removed ([How To Move From The Classic Controller](../../how-to/move-from-the-classic-controller/)). |
| `UNIFIOS_MANAGER` | `true` | `true`, `false` | `false` does not run the UOS Server Manager, the image's service that replies to UniFi Core on its supervisor socket ([How The Container Works](../../explanation/how-the-container-works/#while-it-runs)). Only the manager performs an update, a reset, a restart or a power-off requested in UniFi OS's interface, offers setup the backup waiting to be imported, adds the image's state to a support file, and updates `adopted-devices.json`, the record of adopted devices each start checks the build against. Without it, a start uses the record as the manager last wrote it, if it ever ran, or else the newest automatic backup ([How To Choose A Version](../../how-to/choose-a-version/#keep-a-usg-supported)). |
| `UNIFIOS_DEBIAN_UPDATES` | `tested` | `tested`, `none`, `latest` | `tested` installs, at each unpack, the Debian security updates the image pins for the build, each checked against its SHA-256; when one is not available, none is installed. `none` leaves Ubiquiti's packages as shipped. `latest` has apt install Debian's newest fixes from the build's own sources at each start. Setuid bits an update sets again are cleared ([How The Container Works](../../explanation/how-the-container-works/)). |
| `UNIFIOS_COLOR` | `always` | `always`, `auto`, `never` | Whether the start writes its banner and its log lines in color ([Log Messages](../log-messages/)). `auto` colors them only when the container has a terminal, as with `docker run -t`. |
| `NO_COLOR` | Empty | Any value. | When it is set, the start writes no color, whatever `UNIFIOS_COLOR` is set to, as [no-color.org](https://no-color.org/) describes. |
| `UOS_INSTALLER_URL` | Empty | An `https://` address on `fw-download.ubnt.com`, `fw-download.ui.com` or `dl.ui.com`, with no port and no credentials. | Installs that installer instead of a build from the catalog. Its version is `UOS_VERSION` when that is set, or else the version in the installer's file name. |
| `UOS_INSTALLER_SHA256` | Empty: the hash Ubiquiti serves at the installer's address followed by `.sha256sum`. | 64 hexadecimal digits. | The SHA-256 the installer at `UOS_INSTALLER_URL` must match. |
| `UOS_INSTALLER_SIZE` | Empty: the size is not checked. | A whole number of bytes. | The size the installer at `UOS_INSTALLER_URL` must have. |
| `UOS_UUID` | Empty: a new one at the first start. | A version 5 UUID. | The install's identity in UniFi OS, from which its machine ID is also made. Once UniFi OS has saved one in `/data/uos_uuid`, the saved one is used and this variable is ignored. |

`true` and `false` may be written in any case.

UniFi OS's own settings, its accounts, sites, devices and applications, are made in its web interface and saved in the appdata volume ([The Appdata Volume](../appdata-volume/)).
