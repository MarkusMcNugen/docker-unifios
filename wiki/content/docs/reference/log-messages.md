---
title: Log Messages
weight: 4
---

The lines a start writes, in the order it writes them. A banner comes first: the UniFi OS wordmark, then `docker-unifios` with the image's tag (`local build` for an image built from source), its author and its repository. Each line after it begins with `unifios:`; a warning adds `warning:`, and an error, which stops the container, `error:`. After the last line, systemd and UniFi OS's services write to the journal inside the container, which `docker exec <container> journalctl` reads. Values in angle brackets vary.

Each line is colored by what it reports: an error red, a warning yellow, the firewall's lines and a finished step (the installer verified, the build unpacked, UniFi OS starting) green, and the rest blue. `UNIFIOS_COLOR=never` or `NO_COLOR` writes them plain, and `UNIFIOS_COLOR=auto` colors them only when the container has a terminal ([Environment Variables](../environment-variables/)).

## Settings and the build

Every setting is checked before anything changes, so these come first.

| Message | Meaning |
|---|---|
| `error: UNIFIOS_COLOR is always, auto or never, not "<value>"` | written plain, before the banner |
| `error: UNIFIOS_FIREWALL is true or false, not "<value>"`, and the same for `UNIFIOS_ALLOW_8443`, `UNIFIOS_ALLOW_DOWNGRADE`, `UNIFIOS_ALLOW_DEVICE_LOSS` and `UNIFIOS_MANAGER` | |
| `error: UOS_SYSTEM_IP "<value>" is not a host name or address` | only letters, digits, `.`, `-` and `:` are taken |
| `error: UOS_UUID <value> is not a version 5 UUID` | |
| `error: UOS_VERSION is latest, live, stable or a version such as 5.1.42: version <value>: <reason>` | |
| `error: UniFi OS Server <version> is below 6.0.27: Builds before 6.0.27 are vulnerable to ...` | An exact `UOS_VERSION` below the floor. |
| `error: no UniFi OS Server <version> for <platform> is known; known: <versions>; or give UOS_INSTALLER_URL` | the catalog has no such build for this platform |
| `error: <host> is not one of Ubiquiti's download servers (fw-download.ubnt.com, fw-download.ui.com, dl.ui.com)` | `UOS_INSTALLER_URL` names another host |
| `error: <address> is not an https address`, `error: <address> names no plain host` | `UOS_INSTALLER_URL` is not https, or has a port or credentials in it |
| `error: UOS_INSTALLER_SHA256 is not 64 hexadecimal digits`, `error: UOS_INSTALLER_SIZE "<value>": <reason>` | |
| `error: the installer's file name has no version in it; give an exact UOS_VERSION beside UOS_INSTALLER_URL` | |
| `warning: UniFi OS Server <version> is below 6.0.27: ...; installing it because UOS_INSTALLER_URL names it` | |
| `error: /unifios is mode <mode>, so UniFi OS's services, which run as users of their own, cannot open their data in it; run chmod 711 or chmod 755 on the host folder mapped to it` | [How To Fix A Failure](../../how-to/fix-a-failure/#the-appdata-folders-mode) |
| `error: this container has no virtual network interface named eth0, which UniFi OS takes its serial number from, ...` | [How To Fix A Failure](../../how-to/fix-a-failure/#no-virtual-eth0) |

## The cgroup tree

| Message | Meaning |
|---|---|
| `cgroup tree ready in the Private namespace; SYS_ADMIN is dropped` | the container's own cgroup namespace, remounted read-write when it was read-only; `Host` when the container shares the host's |
| `the cgroup mount's option <option> is left out of the remount` | an option of the read-only mount the remount leaves out |
| `error: remount the container's cgroup tree read-write (start the container with --cap-add SYS_ADMIN, ...): <reason>` | the container lacks SYS_ADMIN |
| `error: remount the container's cgroup tree read-write: Permission denied (os error 13); a security module refused it, ...` | Docker's AppArmor profile refused the remount, on a host with AppArmor such as Ubuntu; start the container with `--security-opt apparmor=unconfined` ([How To Fix A Failure](../../how-to/fix-a-failure/#the-cgroup-tree)). |
| `error: the container shares the host's cgroup namespace but /sys/fs/cgroup is read-only; ...` | |
| `error: /sys/fs/cgroup is <type>, not cgroup2; ...`, `error: this host uses cgroup v1, ...` | UniFi OS's systemd needs cgroup v2 |

## A reset from UniFi OS

| Message | Meaning |
|---|---|
| `reset as requested in UniFi OS: moved <n> folders and files to /unifios/reset-<date>-<time>; UniFi OS starts fresh` | a reset asked for in UniFi OS's interface: everything in appdata but `cache`, `import` and earlier resets is moved, and nothing is deleted |
| `warning: a reset was requested in UniFi OS, but it keeps its data in volumes of their own; empty them by hand to reset` | appdata is not a volume of its own, so nothing is moved |

## The live lookup

With `UOS_VERSION=live` ([How To Choose A Version](../../how-to/choose-a-version/#follow-ubiquitis-newest-release)).

| Message | Meaning |
|---|---|
| `UOS_VERSION is live: Ubiquiti's release posts name UniFi OS Server <version>, newer than <version> in this image's catalog` | the start installs the release the posts name |
| `UOS_VERSION is live: Ubiquiti's release posts name UniFi OS Server <version> as the newest, and this image's catalog lists <version>` | the start installs the catalog's newest |
| `warning: UOS_VERSION is live, but Ubiquiti's release posts could not be read: <reason>`, followed by `warning: installing UniFi OS Server <version>, the newest this image's catalog lists, which may be older than Ubiquiti's newest release` and `warning: the next start looks the release posts up again` | the site, its script bundle or its API could not be fetched or read |

## The adopted devices

[How To Choose A Version](../../how-to/choose-a-version/#keep-a-usg-supported) explains the check these lines come from.

| Message | Meaning |
|---|---|
| `installing UniFi OS Server <version>, the build an update requested in UniFi OS names` | an update from UniFi OS's interface named a build newer than the channel's choice |
| `the update requested in UniFi OS named <version>, and <version> is as new; the request is done` | the channel has caught up with the build the update named |
| `UniFi OS's update request is dropped: <reason>` | an update from UniFi OS's interface named a build that is pinned out, that the channel has caught up with, or that would drop an adopted device |
| `UOS_VERSION is live, but this image's catalog does not record which UniFi Network UniFi OS Server <version> bundles, so it cannot be checked against <models>; keeping to this image's catalog, and UNIFIOS_ALLOW_DEVICE_LOSS=true installs <version> anyway` | a legacy gateway is adopted and the release posts named a build newer than the catalog's |
| `the backup waiting to be imported, <path>, lists adopted <models>` | a `.unf` in `import`, or at `UNIFIOS_IMPORT_FILE`; `lists no adopted devices` when it has none |
| `error: the backup waiting to be imported: read the backup <path>: <reason>` | the backup could not be read; replace it or remove it |
| `error: /unifios/import has <n> backups in it (<paths>); keep only the one to import` | |
| `error: UNIFIOS_IMPORT_FILE names <path>, which is not a file`, `error: UNIFIOS_IMPORT_FILE names <path>: <reason>` | |
| `no device record yet; the newest automatic backup, <path>, lists adopted <models>` | the first start without `adopted-devices.json` on data UniFi Network has used |
| `warning: UniFi Network's adopted devices are not known: there is no record at <path>, and <reason>; until the UOS Server Manager has read them, a build whose UniFi Network drops UGW3, UGW4, UGW8, UGWXG is skipped or refused` | neither a record nor an automatic backup could be read |
| `<source> lists the adopted <models>, which UniFi Network <version> and later no longer support` | a legacy gateway is adopted |
| `warning: UniFi OS Server <version> bundles UniFi Network <version>, which no longer supports the <models> UniFi Network sees but has not adopted; UOS_VERSION=<version> keeps it supported` | The build is installed all the same. The line ends `no build this image knows keeps it supported` when none does. |
| `staying at UniFi OS Server <version>, the newest whose UniFi Network still supports them: UniFi OS Server <version> bundles UniFi Network <version>, which no longer supports the adopted <models>; UNIFIOS_ALLOW_DEVICE_LOSS=true installs <version> anyway` | `latest`, `stable` or an update from UniFi OS's interface would have dropped the gateway |
| `error: UniFi OS Server <version> bundles UniFi Network <version>, which no longer supports the adopted <models>, and that cannot be undone; set UOS_VERSION to <version>, the newest that keeps them, or UNIFIOS_ALLOW_DEVICE_LOSS=true to install it anyway` | an exact `UOS_VERSION` |
| `warning: UniFi OS Server <version> bundles UniFi Network <version>, which no longer supports the adopted <models>; installing it because UNIFIOS_ALLOW_DEVICE_LOSS is true` | |
| `UniFi Network <version> already ran on this data with UniFi OS Server <version>, and it no longer supports the adopted <models>; no build can keep them now` | |

## The downgrade check

| Message | Meaning |
|---|---|
| `error: UniFi OS Server <version> last ran on this data and <version> is older, ...` | [How To Choose A Version](../../how-to/choose-a-version/#go-back-to-an-older-build) |
| `warning: installing UniFi OS Server <version> on data UniFi OS Server <version> last ran on, because UNIFIOS_ALLOW_DOWNGRADE is true` | |

## The installer

| Message | Meaning |
|---|---|
| `UniFi OS Server <version> is already unpacked` | a restart: the download and the unpack are skipped, and the start goes on to the address and the identity |
| `removing the previous unpack from the container's root` | the root has another build's files |
| `checking the installer against <address>.sha256sum: <hash>` | an address the catalog does not list, without `UOS_INSTALLER_SHA256` |
| `using the cached installer <path>` | the installer in `cache/installers` matches |
| `the cached installer <path> does not match; downloading it again` | |
| `downloading UniFi OS Server <version> for <platform> from <address>` | with `, resuming at <n> bytes` when an earlier attempt stopped partway |
| `downloaded <n> of <total> MiB` | every 64 MiB |
| `installer verified: <n> bytes, SHA-256 <hash>` | the download matched and is in place |
| `error: UniFi OS Server <version> bundles UniFi Network <version>, which no longer supports the adopted <models>, and that cannot be undone; name a build that keeps them, or set UNIFIOS_ALLOW_DEVICE_LOSS=true to install it anyway` | the installer's own record of its UniFi Network, read before anything is removed, as for an installer `UOS_INSTALLER_URL` names |
| `error: the installer of UniFi OS Server <version> records no UniFi Network version, so it cannot be checked against the adopted <models>; ...` | a 6.x installer without the record, while a legacy gateway is adopted |
| `download attempt <n> of 4 failed: <reason>` | the next attempt follows after 2, 4 or 8 s |
| `error: could not download <address>: <reason>` | the fourth attempt failed |

## The unpack

| Message | Meaning |
|---|---|
| `checking and unpacking the image inside the installer` | |
| `<path> is a volume of its own`, with ` and empty, so it takes the image's files` | a persistent path mapped to a volume of its own |
| `warning: <path> is a tmpfs the container runtime mounted, so what is kept there is lost at every restart; map a folder to <path> to keep it` | |
| `applied layer <n> of <m> (<digest>): <n> entries written, <n> whiteouts, <n> left alone` | one line per image layer |
| `unpacked <n> programs without their setuid and setgid bits: <paths>` | |
| `warning: <path> has neither a setuid nor a setgid bit`, `warning: this build has no <path>` | sudo or D-Bus's helper is not as the image expects |
| `masked apt-daily.timer, apt-daily-upgrade.timer` | |
| `dpkg: <line>` | dpkg's own lines while it installs the build's tested Debian updates |
| `installed <n> tested Debian updates: <package> <version>, ...` | [How The Container Works](../../explanation/how-the-container-works/) |
| `cleared the setuid and setgid bits dpkg gave back to <n>: <paths>` | |
| `moved <n> entries of UniFi Network's data from /var/lib/unifi to /data/unifi/data, ...` | a 5.x install's first start on a 6.x build ([How To Choose A Version](../../how-to/choose-a-version/#move-from-a-5x-build-to-a-6x-build)) |
| `placed Ubiquiti's trixie updater at /persistent/migrate60/uof-updater, ...` | the same start; UniFi OS runs it to finish its migration |
| `warning: /data/unifi/data already has files in it, so UniFi Network's data stays in /var/lib/unifi` | nothing is moved over existing data |
| `made this install its own snakeoil key and certificate` | Ubiquiti's image has one pair for every install |
| `warning: make-ssl-cert could not renew the snakeoil key (<status>); the image's own stays`, `warning: make-ssl-cert could not run (<reason>); the image's snakeoil key stays` | the start goes on |
| `warning: none of the <n> tested Debian updates is installed, because <n> could not be had: <package> <version>: <reason>; ...` | UniFi OS starts on Ubiquiti's packages |
| `error: dpkg could not install the tested Debian updates (<status>), as its lines above say; ...` | dpkg refused them; its `dpkg:` lines come just before |
| `UniFi OS Server <version> is unpacked: <n> entries written, <n> whiteouts applied, <n> left alone` | |
| `error: neither <path> nor /unifios is a volume; map a host folder to /unifios so UniFi OS keeps its data` | |
| `error: <path> already has files in it and is neither a volume nor linked to <folder>` | |
| an error naming a CRC-32, a blob's hash or a damaged ZIP record | the installer matched its SHA-256, but its archive or the image inside it is damaged or in a form the bootstrapper does not read |

## The address and the identity

| Message | Meaning |
|---|---|
| `UniFi Network will tell devices to inform at <address>` | `UOS_SYSTEM_IP` is set |
| `set the machine ID made from this install's UOS_UUID` | after each unpack, when the root has Ubiquiti's fixed machine ID |

## The firewall

| Message | Meaning |
|---|---|
| `firewall: packets arriving on <interfaces> can already be tracked by the host's connection tracking, so tc's ct action tracks them again in this container` | an ipvlan or macvlan network ([Security Model](../../explanation/security-model/#the-firewall)) |
| `firewall: packets arriving on <interfaces> can already be tracked by the host's connection tracking, and tc's ct action could not be added (<interface>: <reason>), so replies pass by rule: tcp that is not a bare SYN, and udp to ports <first>-<last>` | the same, on a kernel without the ct action |
| `firewall: inbound tcp <ports> and udp <ports> are open; every other inbound connection is dropped` | [Ports](../ports/) |
| `UNIFIOS_FIREWALL is false, so no firewall rules are written` | |
| `no firewall rules are written: network device <name> has hardware behind it, so this network namespace is shared, ...` | host networking, or a namespace that shows a physical device |
| `no firewall rules are written: <file> lists a socket on <address>, so this network namespace is shared, ...` | a program outside UniFi OS already listens in the namespace; the address is as `/proc/net` writes it |
| `error: <reason>; UNIFIOS_FIREWALL=false starts UniFi OS without the firewall` | the table could not be written, as when the container lacks NET_ADMIN |

## systemd

| Message | Meaning |
|---|---|
| `UNIFIOS_MANAGER is false, so the UOS Server Manager does not run` | its systemd service is removed from the container's root ([Environment Variables](../environment-variables/)) |
| `starting UniFi OS Server <version> with <command>` | the last line; the bootstrapper becomes systemd |
| `Failed to set RLIMIT_CORE: Operation not permitted` | Written by systemd as it starts in a container run without `--ulimit core=-1`, when it cannot raise its core-dump limit to unlimited. UniFi OS starts as usual ([How To Run On Unraid](../../how-to/run-on-unraid/#extra-parameters)). |

## The image's services

The UOS Server Manager and the discovery relay write to the journal inside the container, not to `docker logs`. Read them with `docker exec <container> journalctl -u unifios-manager` and `docker exec <container> journalctl -u unifios-discovery-relay`. Their lines begin with `unifios:` too.

| Message | Meaning |
|---|---|
| `manager: connected to UniFi Core's supervisor socket` | |
| `manager: UniFi Core closed the supervisor socket` | |
| `manager: <reason>` | The manager could not connect to UniFi Core, or the connection broke, or it could not watch UniFi Core's config folder. |
| `manager: UniFi Network has adopted <models>` | The devices changed, or were read the first time. ` and sees <models>, not adopted` follows for devices UniFi Core lists from Network's reports that Network has not adopted, and for a legacy gateway, `; UniFi Network 11.0.0 and later no longer support <model>`; with none, the line is `UniFi Network has adopted no devices`. |
| `manager: could not read UniFi Network's adopted devices: <reason>` | the record keeps what it had |
| `manager: could not read UniFi Core's device list: <reason>` | The record keeps the devices it had as seen. |
| `manager: restarted UniFi Core to turn Auto Update for UniFi Network off, since UniFi Network <version> and later no longer support the <models> it sees or has adopted` | Auto Update for UniFi Network was on in UniFi OS ([How To Choose A Version](../../how-to/choose-a-version/#keep-a-usg-supported)). |
| `manager: Auto Update for UniFi Network: <reason>` | The manager could not check Auto Update or restart UniFi Core. After a restart that failed or left Auto Update on, it restarts UniFi Core for this again only once the container starts again. |
| `manager: checks of Auto Update end: <reason>` | The manager no longer checks Auto Update until it starts again. |
| `manager: setup's legacy import has the UniFi Network <version> backup <path>` | setup requested the backup waiting to be imported, which now waits where setup restores it from |
| `manager: <path> is removed, since UniFi OS has its own copy` | the backup was in `import` |
| `manager: <path> stays, since UNIFIOS_IMPORT_FILE names it` | |
| `manager: setup finished without importing <path>, so it is removed` | |
| `manager: legacyNetBackup: <reason>` | setup could not have the backup, and shows Failed to import UniFi Network |
| `manager: hasLegacyNet: <reason>`, `manager: setupCompleted: <reason>` | |
| `manager: added the image's state and journal to the support file in <path>` | UniFi OS built a support file, and the manager added its `unifios` folder ([How The Container Works](../../explanation/how-the-container-works/#while-it-runs)) |
| `manager: exportSupportData: <reason>` | what the manager could not add; the support file has UniFi OS's own data and every file the manager could add |
| `relay: device discovery arriving on udp 10002 goes on to 127.255.255.255:10001` | the relay is listening |

Before each start of UniFi Core, unless `UNIFIOS_ALLOW_DEVICE_LOSS` is true, `unifios network-auto-update` runs and writes to UniFi Core's journal: `docker exec <container> journalctl -u unifi-core`.

| Message | Meaning |
|---|---|
| `unifios: Auto Update for UniFi Network is turned off, since UniFi Network <version> and later no longer support the <models> it sees or has adopted` | `adopted-devices.json` lists a legacy gateway, and Auto Update for UniFi Network was on. |
| `unifios: warning: Auto Update for UniFi Network is left as it is: <reason>` | UniFi Core starts all the same. |
