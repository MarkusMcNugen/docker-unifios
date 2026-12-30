---
title: Security Model
weight: 2
---

What the image checks, what runs with which privileges, and what it leaves to UniFi OS.

## The image

The image is `FROM scratch` with two empty folders and the bootstrapper in it, a statically linked Rust program. It has no shell, no package manager and none of Ubiquiti's files. Its HTTPS client, rustls, trusts Mozilla's root certificates, compiled into the program.

## What is checked before UniFi OS runs

- Installers come over HTTPS only, from Ubiquiti's download servers only: `fw-download.ubnt.com`, `fw-download.ui.com` and `dl.ui.com`. An address on any other host, or with a port or credentials in it, is refused.
- The installer's size and SHA-256 must match the catalog's. The catalog's hashes are fixed in the image, so a file changed on Ubiquiti's server after the catalog was made is refused. An address the catalog does not list is checked against the hash Ubiquiti serves beside it, which proves the download is the file on the server.
- A download that does not match is discarded, and so is a cached installer that no longer matches.
- Every ZIP entry's CRC and every image layer's SHA-256 digest are checked before the layers are written to the root.
- The tested Debian security updates come over HTTPS only, from `deb.debian.org` or `snapshot.debian.org`, and each must match the size and SHA-256 fixed in the image; a cached package that no longer matches is fetched again. They are installed all or none: when one cannot be had, none is installed and UniFi OS starts on Ubiquiti's packages.
- No build below 6.0.27 is offered. 6.0.27 is the first fixed against every flaw Ubiquiti's Security Advisory Bulletins 064, 066, 067 and 075 list for UniFi OS Server: the login bypass to remote command execution in 064 (CVE-2026-34908, CVE-2026-34909 and CVE-2026-34910), the command injection, path traversal and SQL injection in 066, the authentication bypass in 067, and in 075 nine flaws in 6.0.24 and earlier, among them an authentication bypass and two that expose user accounts in an external directory (CVE-2026-162355 to CVE-2026-162364). An installer address naming an older build installs it with a warning.

## Privileges

- SYS_ADMIN is used once, to make the cgroup tree writable for systemd, then leaves every capability set, the bounding set included. UniFi OS's processes cannot regain it.
- The other capabilities the quick start adds, NET_ADMIN and NET_RAW, stay with UniFi OS. NET_ADMIN is also what lets the bootstrapper write the firewall.
- Setuid and setgid bits stay on two programs: sudo, which UniFi OS's services run their helpers through, and D-Bus's activation helper. Every other program in Ubiquiti's image is unpacked without them, and the log names each one. When a Debian update gives a program its bits back, they are cleared again.
- Debian's daily apt timers are masked, so the packages in the container change only at an unpack: Ubiquiti's, with the build's tested Debian security updates.

## The firewall

The table is written before UniFi OS starts, in the container's own network namespace, so a service UniFi OS listens with is closed from outside unless the installer publishes its port. [Ports](../../reference/ports/) lists what is open, and the rules in order. In a namespace that shows the host's network devices or other programs' sockets, no rules are written, so the host's own firewall is never touched. Host networking itself is refused at start, since UniFi OS needs a virtual network interface named eth0.

On an ipvlan or macvlan network over a Linux bridge whose host runs bridge netfilter, such as Unraid's br0, packets arrive in the container already tracked by the host's connection tracking, and Linux leaves that tracking in place, so the container's own tracking never sees them. For each ipvlan or macvlan interface, the start adds tc's ct action to the interface's ingress, which tracks those packets again inside the container. A kernel without that action, such as Unraid's 6.18.60, gets two rules instead, which let replies in by their shape: tcp packets that are not a bare SYN, and udp to the container's ephemeral ports. A new connection still opens only on the ports [Ports](../../reference/ports/) lists.

## Identity

Ubiquiti's image has one fixed machine ID, the same for every install of a build. Each install here gets its own, made from its UUID, so no two installs share one. The image also has one snakeoil key and certificate, Debian's default pair; each unpack makes the install a pair of its own.

## Downgrades

An older UniFi OS may not read databases a newer one has written to. A build older than the one that last ran on the data is refused unless `UNIFIOS_ALLOW_DOWNGRADE=true` ([How To Choose A Version](../../how-to/choose-a-version/#go-back-to-an-older-build)).

## What is left to UniFi OS

UniFi OS's accounts and sign-in, its web interface's certificate and its own settings are made in its web interface. Apart from `system_ip`, which `UOS_SYSTEM_IP` sets, the image changes none of them.
