---
title: How The Container Works
weight: 1
---

The image contains one program, the bootstrapper: a static Rust binary in an otherwise empty image. UniFi OS Server itself comes from Ubiquiti's installer, a program with a ZIP archive appended, and the archive contains the container image that Ubiquiti's own launcher runs under Podman. The bootstrapper downloads the installer, checks it, unpacks that image into the container's root and starts its systemd, so UniFi OS runs as Ubiquiti built it.

## A start, step by step

1. **The settings and the build.** Every variable is checked, and `UOS_VERSION` picks a build from the catalog built into the bootstrapper, or `UOS_INSTALLER_URL` is set to an installer's address ([How To Choose A Version](../../how-to/choose-a-version/)). A value the image does not accept stops the container here, before anything changes.
2. **The cgroup tree.** UniFi OS's systemd needs a writable cgroup v2 tree. In Docker's private cgroup namespace the container's own subtree is mounted read-only, and the bootstrapper remounts it read-write, which is what SYS_ADMIN is for. Under Podman's systemd mode the tree is writable already. Either way, SYS_ADMIN then leaves every capability set, the bounding set included, so nothing started afterwards can regain it.
3. **The downgrade check.** A build older than the one `last-run.json` records stops the container, unless `UNIFIOS_ALLOW_DOWNGRADE=true`.
4. **The installer.** Skipped when the container's root already has this build. The installer is downloaded over HTTPS from Ubiquiti's servers into `cache/installers` in the appdata volume, resuming where an interrupted download stopped, in up to four attempts. It is moved into place only once its size and SHA-256 match the catalog's, or, for an address the catalog does not list, the hash Ubiquiti serves beside it. An installer cached by an earlier start is checked the same way, and downloaded again when it no longer matches.
5. **The unpack.** Skipped as well when the root already has this build. Whatever an earlier unpack left in the root is removed first, and the volumes are left as they are. The image inside the installer is read with every ZIP entry's CRC and every layer's SHA-256 digest checked, then its layers are written into the root in order. Each path where UniFi OS saves data becomes a link to a folder of its own in the appdata volume, filled with the image's files only while it is empty ([The Appdata Volume](../../reference/appdata-volume/)). Setuid and setgid bits stay only on sudo and D-Bus's activation helper, and Debian's daily apt timers are masked.
6. **Debian's fixes.** Part of the unpack. The image lists, for each build, the Debian security updates tested on it. They are downloaded into `cache/debian` in the appdata volume, from Debian's archive or, once Debian has replaced them there, from snapshot.debian.org, and each must match the size and SHA-256 the image fixes. Once all of them are there, dpkg installs them before systemd starts, and the setuid and setgid bits dpkg sets again are cleared. When any cannot be had, none is installed, the log says which and why, and UniFi OS starts on Ubiquiti's packages.
7. **The address devices inform at.** With `UOS_SYSTEM_IP` set, UniFi Network's `system.properties` gets it as `system_ip`.
8. **The identity.** The install's UUID is the one UniFi OS saved in `/data/uos_uuid`, or else `UOS_UUID`, or else a new version 5 UUID. The machine ID is made from it. In Ubiquiti's image, every install of a build has the same machine ID; this one is the install's own, and stays the same through restarts, recreates and changes of build.
9. **The firewall.** An nftables table in the container's network namespace lets in the ports the installer publishes, the web interface and device discovery, and drops every other inbound connection ([Ports](../../reference/ports/)). A namespace shared with the host gets no rules.
10. **The image's services.** Two systemd services of the image's own join UniFi OS's: the UOS Server Manager, unless `UNIFIOS_MANAGER` is false, and the discovery relay, both described below. systemd's default task limit is lifted, so the container's pids limit is the only one on UniFi OS's services. systemd's own default, 15% of that limit, is 307 tasks under Podman's default of 2048, too few for UniFi Core to build a support file. Every service's core-dump limit is set to 0, so none writes a core dump: systemd raises its own limit to unlimited as it starts, which `--ulimit core=-1` lets it do, and its services would otherwise inherit that ([systemd-system.conf](https://www.freedesktop.org/software/systemd/man/latest/systemd-system.conf.html)).
11. **The record.** The build is written to `last-run.json` for the downgrade check of later starts.
12. **systemd.** The bootstrapper replaces itself with the image's own start command, systemd, in the environment Ubiquiti's launcher sets: `container=podman`, the product's name and model, the platform, the build's version and the install's UUID.

The start's own lines in `docker logs` begin with `unifios:`.

## While it runs

systemd is process 1 and runs UniFi OS's services: UniFi Core, UniFi Network, their databases and the web server in front of them. `docker stop` sends SIGRTMIN+3, systemd's signal to shut down, and systemd stops the services in order. With `--stop-timeout 120`, the databases have two minutes to close.

UniFi Core expects a peer on its supervisor socket, a part Ubiquiti's launcher plays from the host. The UOS Server Manager plays it from inside the container. It connects to the socket through UniFi OS's web server, replies to UniFi Core's requests, and saves the latest system state UniFi OS reports in `uos-systemState.json` in the appdata volume. A restart requested in UniFi OS ends the container, and the container's restart policy sets whether it starts again. An update requested in UniFi OS, while `UOS_VERSION` is `latest`, `live` or `stable` and `UOS_INSTALLER_URL` is unset, is saved in `requested-build.json` and ends the container too, and the next start installs it when it is newer than the build `UOS_VERSION` chooses and still supports the adopted devices. A reset is saved in `reset-requested.json` and ends the container, and the next start moves UniFi OS's data into `reset-<date>-<time>` in the appdata volume and starts it afresh; nothing is deleted. When UniFi OS builds a support file, the manager adds a folder named `unifios` to it: the build installed, the published ports, the settings the start read with their values (any other `UOS_` or `UNIFIOS_` variable by name only), the last-run and adopted-device records, the state UniFi OS last reported, any update or reset waiting for the next start, and the journal of the manager and the discovery relay. No backup goes in.

The discovery relay listens on udp 10002 and sends each datagram on to udp 10001 inside the container, where UniFi OS listens for device discovery ([Ports](../../reference/ports/)).

## Restarts and recreates

After a restart, the container's root is still there: the start finds the build there, skips the download, the unpack and Debian's fixes, and starts UniFi OS. A recreated container starts from the image's empty root and unpacks again, from the cached installer, installs Debian's fixes again from `cache/debian`, then finds UniFi OS's data where it was in the appdata volume.

## A stop that runs out of time

When a stop passes its timeout, Docker sends SIGKILL, as `docker kill` does, and every process in the container ends at once with nothing shut down. Unraid stops containers with its own Docker Stop Timeout, 10 s unless it is raised under Settings > Docker, in place of `--stop-timeout`.

The image's test kills a running install this way and checks that UniFi OS starts again on its data and that the owner signs in ([How To Build And Test](../../how-to/build-and-test/)). What such a stop can lose:

- UniFi OS's own data is in PostgreSQL. Ubiquiti's settings let a commit return before PostgreSQL writes it to its log (`synchronous_commit` off) and write that log every 10 s (`wal_writer_delay`), so up to about the last 30 s of changes can be lost. PostgreSQL still recovers to a consistent state ([PostgreSQL](https://www.postgresql.org/docs/current/wal-async-commit.html)).
- UniFi Network's data is in MongoDB 3.6 with the WiredTiger engine, which writes its journal to disk every 100 ms and replays it from the last checkpoint at the next start, so changes from the last 100 ms or so can be lost ([MongoDB](https://www.mongodb.com/docs/manual/core/journaling/)).
- The journal service, journald, renames the file it was writing with a `.journal~` suffix and starts a new one ([systemd-journald](https://www.freedesktop.org/software/systemd/man/latest/systemd-journald.service.html)). The next start still shows what is in that file, but Ubiquiti's image deletes such files whenever journald starts, so they are gone after the start that follows.
- The adopted-device record lists the devices UniFi Network last reported, without the reading the UOS Server Manager takes as the container stops.
