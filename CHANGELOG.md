# Changelog

## Unreleased

- Log lines, errors and the wiki are reworded in plain language; the Log messages page lists each line as the start now writes it.
- The catalog's floor rises to 5.1.37, the first UniFi OS Server build fixed against Ubiquiti's Security Advisory Bulletins 066 and 067. An exact `UOS_VERSION` below it is refused, and the catalog no longer lists 5.0.8 to 5.1.21.
- While UniFi Network sees or has adopted a USG or another gateway UniFi Network 11 no longer supports, UniFi OS's Auto Update for Network is turned off before each start of UniFi Core, and the UOS Server Manager restarts UniFi Core to turn it off whenever it finds it on. `UNIFIOS_ALLOW_DEVICE_LOSS=true` leaves it as set. `adopted-devices.json` also lists the devices UniFi Core shows from Network's reports, and a start warns of a build that drops one Network sees but has not adopted.
- The daily release stops before publishing when a Security Advisory Bulletin newer than the floor's names UniFi OS Server, naming the bulletin, until the floor and its `bulletin` in `catalog/uos.json` are set from it.
- The catalog's floor rises to 6.0.27, after Security Advisory Bulletin 075 listed nine flaws in UniFi OS Server 6.0.24 and earlier, three of them Critical. The catalog lists 6.0.27 alone, which bundles UniFi Network 10.6.109 as 6.0.24 did, so an adopted USG stays supported. An exact `UOS_VERSION` below 6.0.27, such as 6.0.24 or any 5.x build, now stops the start; data from 5.x moves to 6.0.27.

## 2026.12.20

- First release of the image: UniFi OS Server installed on the first start from Ubiquiti's own installer, checked against Ubiquiti's SHA-256, with every ZIP entry's CRC and every image layer's digest checked.
- `UOS_VERSION` chooses `latest` (release candidates included), `stable` or an exact build from `catalog/uos.json`; builds below 5.0.8 are refused.
- An nftables firewall inside the container opens only Ubiquiti's published ports, the web interface and device discovery; `UNIFIOS_ALLOW_8443` opens tcp 8443.
- systemd runs without SYS_ADMIN; setuid bits stay only on sudo and D-Bus's helper; Debian's daily apt timers are masked.
- One appdata folder for UniFi OS's data and the installer cache; a machine ID of its own for each install.
- An older build is refused over data a newer one has run on, unless `UNIFIOS_ALLOW_DOWNGRADE` is true.
- A wiki of how-to, explanation and reference pages, in `wiki/`.
- Each build's tested Debian security updates are installed before UniFi OS starts, checked against pinned SHA-256s; when one cannot be had, UniFi OS starts on Ubiquiti's packages.
- `UNIFIOS_DEBIAN_UPDATES=none` keeps Ubiquiti's packages as shipped, and `latest` installs Debian's newest fixes at each start.
- An appdata folder other users cannot pass through, such as mode 700, is refused at start with the fix, instead of UniFi OS failing on it.
- Each install makes its own snakeoil key and certificate, where Ubiquiti's image has one pair for every install.
- A container without a virtual eth0, as under host networking or `--network none`, is refused at start with the fix, instead of UniFi OS failing on "Invalid MAC address:".
- Moving from a 5.x build to a 6.x build moves UniFi Network's data from `/var/lib/unifi` to `/data/unifi/data` and lets UniFi OS finish its own migration, as Ubiquiti's installer does.
- 6.x builds get the APP_VERSION their entrypoint expects, so UniFi OS reads its version as Ubiquiti's own setup gives it.
- On an ipvlan or macvlan network over a bridge with bridge netfilter, such as Unraid's br0, replies to UniFi OS's own connections pass the firewall: tc's ct action tracks arriving packets again in the container, or, on a kernel without it, such as Unraid's, tcp that is not a bare SYN and udp to the ephemeral ports pass by rule.
- While a USG or another gateway UniFi Network 11 no longer supports is adopted, a start keeps UniFi Network below 11. The UOS Server Manager reads the adopted devices from Network's database into `adopted-devices.json`; without that record, a start reads the newest automatic backup. An exact build that would drop an adopted gateway is refused, and `UNIFIOS_ALLOW_DEVICE_LOSS=true` installs it anyway.
- A backup in `appdata/import`, or at `UNIFIOS_IMPORT_FILE`, has its adopted devices read at each start, so a new container installs a build that keeps them before the backup is restored.
- A start opens with a banner: the UniFi OS wordmark, the image's tag, its author and its repository. Its log lines are colored by what they report, errors red, warnings yellow, the firewall and finished steps green; `UNIFIOS_COLOR=never` or `NO_COLOR` writes them plain, and `auto` colors them only with a terminal.
- With a UI account signed in, UniFi OS setup's Import Your Existing UniFi Network step offers the backup waiting in `appdata/import`, or at `UNIFIOS_IMPORT_FILE`, and restores it; the copy in `import` is removed once setup has it or has finished without it.
- A support file UniFi OS builds has a `unifios` folder: the build installed, the published ports, the settings the start read, the last-run and adopted-device records, UniFi OS's last reported state, any waiting update or reset, and the journal of the UOS Server Manager and the discovery relay. No backup goes in.
- `UOS_VERSION=live` reads Ubiquiti's release posts at each start and installs a release newer than the image's catalog; when the posts cannot be read, the start installs the catalog's newest and logs three warnings about it.
- UniFi OS builds a support file under Podman's default pids limit: the start lifts systemd's default task limit, which limited each service to 15% of the container's limit, too few tasks for UniFi Core's support-file worker.
- A container run with `--ulimit core=-1`, as the quick start and the Unraid template run it, starts without systemd's `Failed to set RLIMIT_CORE: Operation not permitted`, and every UniFi OS service keeps a core-dump limit of 0, so none writes a core dump.
- An unpack makes the install's snakeoil key without debconf's lines about the frontends it cannot use in a container.
- When a security module refuses the cgroup tree's remount, as Docker's AppArmor profile does on a host with AppArmor such as Ubuntu, the start's error says to add `--security-opt apparmor=unconfined` in place of the SYS_ADMIN advice.
