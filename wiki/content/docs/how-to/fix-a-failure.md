---
title: How To Fix A Failure
weight: 3
---

A start that cannot go on writes a line beginning `unifios: error:` and stops the container. Find the line with `docker logs unifios`, then the section below that matches it. Every line a start writes is in [Log Messages](../../reference/log-messages/).

## A setting is refused

The line names the variable and the value it refused, such as `UNIFIOS_FIREWALL is true or false, not "yes"`. Correct the value in the container's settings and start it again; [Environment Variables](../../reference/environment-variables/) lists what each one accepts. Nothing has changed at this point.

## No virtual eth0

`this container has no virtual network interface named eth0, ...`: UniFi OS takes its serial number from a virtual network interface named eth0, which Docker's bridge, macvlan and ipvlan networks give a container and host networking and `--network none` do not. Start the container on one of those networks, such as Unraid's br0. Nothing has changed at this point.

A container moved to another network while it runs is left with an interface named eth1, and UniFi OS then stops at every start with `Invalid MAC address:` in its journal. Restart the container, which names the interface eth0 again, and change a container's network only while it is stopped.

## The cgroup tree

`remount the container's cgroup tree read-write (start the container with --cap-add SYS_ADMIN, ...)`: the container runs in its own cgroup namespace without SYS_ADMIN. Start it with both:

```bash
--cgroupns=private --cap-add=SYS_ADMIN
```

The bootstrapper uses SYS_ADMIN once and drops it before UniFi OS starts ([Security Model](../../explanation/security-model/)).

`remount the container's cgroup tree read-write: Permission denied (os error 13); a security module refused it, ...`: Docker applies its own AppArmor profile on a host with AppArmor, such as Ubuntu, and the profile refuses the remount whatever the container's capabilities. Start the container with:

```bash
--security-opt apparmor=unconfined
```

On Unraid the remount succeeds with the template's options, which do not include this one.

`the container shares the host's cgroup namespace but /sys/fs/cgroup is read-only`: the same two options fix it.

`/sys/fs/cgroup is <type>, not cgroup2` or `this host uses cgroup v1`: UniFi OS's systemd needs cgroup v2, which the host's kernel and container runtime must provide.

## No volume

`neither <path> nor /unifios is a volume; map a host folder to /unifios so UniFi OS keeps its data`: map a host folder to `/unifios`, such as `-v /srv/unifios:/unifios`. Without one, UniFi OS's data would go with the container.

## The appdata folder's mode

`/unifios is mode 0700, so UniFi OS's services, which run as users of their own, cannot open their data in it; run chmod 711 or chmod 755 on the host folder mapped to it`: UniFi OS's databases and services run as users of their own, and each must pass through the appdata folder to open its data. Give the host folder mapped to `/unifios` mode 711 or 755, such as `chmod 755 /mnt/user/appdata/unifios`, and start the container again. Nothing has changed at this point.

## The firewall

`<reason>; UNIFIOS_FIREWALL=false starts UniFi OS without the firewall`: the firewall could not be written. The container needs `--cap-add=NET_ADMIN`, and the host's kernel nftables, which most load on first use. `UNIFIOS_FIREWALL=false` starts UniFi OS without the firewall, and every port the container publishes then goes straight to UniFi OS's services.

## The download

`download attempt <n> of 4 failed: <reason>`, then `could not download <address>: <reason>`: the container could not fetch the installer from Ubiquiti's download server over HTTPS. Check that the container can resolve `fw-download.ubnt.com` and connect to it on tcp 443, then start it again; a download that stopped partway resumes where it stopped.

`the download's SHA-256 is not <hash>` in every attempt: the file Ubiquiti serves no longer matches the hash the catalog recorded, and nothing from it is unpacked. Choose another build with `UOS_VERSION` until an image whose catalog records the new file is out.

## An older build

`UniFi OS Server <version> last ran on this data and <version> is older, ...`: see [How To Choose A Version](../choose-a-version/#go-back-to-an-older-build).

## The web interface does not open

A first start downloads and unpacks about 760 MB before UniFi OS starts, and UniFi OS then takes a few minutes of its own. The bootstrapper's last line is `starting UniFi OS Server <version> with <command>`; until it appears, the start is still at work. After it, check that the web port is published (`-p 11443:443` on Docker's bridge) and that the firewall line in the log lists tcp 443.
