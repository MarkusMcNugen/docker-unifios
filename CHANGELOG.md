# Changelog

## Unreleased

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
- Each install makes its own snakeoil key and certificate, where Ubiquiti's image carries one pair for every install.
- A container without a virtual eth0, as under host networking or `--network none`, is refused at start with the fix, instead of UniFi OS failing on "Invalid MAC address:".
- Moving from a 5.x build to a 6.x build moves UniFi Network's data from `/var/lib/unifi` to `/data/unifi/data` and lets UniFi OS finish its own migration, as Ubiquiti's installer does.
- 6.x builds get the APP_VERSION their entrypoint expects, so UniFi OS reads its version as Ubiquiti's own setup gives it.
