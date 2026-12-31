---
title: How To Run On Unraid
weight: 4
---

Install **unifios** from Community Apps. Its template fills in the settings below.

## Template settings

| Setting | Value |
|---|---|
| Repository | `markusmcnugen/unifios` |
| Network type | Bridge |
| Port 443, TCP | `11443` |
| Port 8080, TCP | `8080` |
| Port 3478, UDP | `3478` |
| Port 10002, UDP | `10001` |
| Path `/unifios` | `/mnt/user/appdata/unifios` |
| Variable `UOS_SYSTEM_IP` | This server's address |
| Variable `UOS_VERSION` | `latest` |

Set `UOS_SYSTEM_IP` to this server's address. UniFi Network tells devices to inform there, and on the bridge they cannot connect to the container's own address. Keep port 8080 at 8080 on the host, since devices are told to inform at port 8080. Unraid's own web interface takes 443, so UniFi OS's is published on 11443. Host udp 10001 goes to the container's udp 10002, the image's discovery relay, which passes each device's discovery broadcast on to both of UniFi OS's listeners on udp 10001 ([Ports](../../reference/ports/#on-each-kind-of-network)).

The first start downloads UniFi OS Server, about 760 MB, checks it and unpacks it, which takes a few minutes; the container's log shows when UniFi OS starts. Then open `https://<server>:11443/` and set UniFi OS up.

Every other variable is in [Environment Variables](../../reference/environment-variables/), and every port UniFi OS uses is in [Ports](../../reference/ports/). On the bridge, add the ports your devices and features use to the template.

## Extra parameters

The template sets **Extra Parameters**, shown in the advanced view, to:

```text
--hostname=unifios --restart=unless-stopped --stop-timeout=120 --ulimit=core=-1 --cgroupns=private --cap-add=SYS_ADMIN --cap-add=NET_ADMIN --cap-add=NET_RAW --tmpfs=/run:exec --tmpfs=/run/lock --tmpfs=/tmp:exec
```

| Parameter | What it is for |
|---|---|
| `--cgroupns=private`, `--cap-add=SYS_ADMIN` | A cgroup tree of the container's own, which the start makes writable for systemd before it drops SYS_ADMIN ([How The Container Works](../../explanation/how-the-container-works/#a-start-step-by-step)). |
| `--cap-add=NET_ADMIN`, `--cap-add=NET_RAW` | Capabilities UniFi OS runs with; NET_ADMIN also lets the start write the firewall ([Security Model](../../explanation/security-model/)). |
| `--tmpfs` | Memory-backed `/run`, `/run/lock` and `/tmp`, as Podman mounts them for a container that runs systemd. |
| `--restart=unless-stopped` | An update, a restart or a reset requested in UniFi OS ends the container, and this starts it again. |
| `--hostname=unifios` | A host name that stays the same when the container is recreated, where Docker's default is the container's ID. |
| `--stop-timeout=120` | Two minutes for UniFi OS's databases to close when `docker stop` stops the container. |
| `--ulimit=core=-1` | Lets systemd raise its core-dump limit as it starts, which it otherwise reports with `Failed to set RLIMIT_CORE: Operation not permitted`; the image sets every service's limit to 0, so none writes a core dump. |

Leave **Privileged** off; the container does not need it.

## Stop timeouts

Unraid stops containers with its own Docker container stop timeout, 10 s unless raised, in place of `--stop-timeout`, and force-stops any still running when it ends. Raise it to 120 s under **Settings > Docker**, in the advanced view, and raise the **Shutdown time-out** under **Settings > Disk Settings** past it, as Unraid's [Unclean shutdowns](https://docs.unraid.net/unraid-os/troubleshooting/common-issues/unclean-shutdowns/) page describes. What a stop that runs out of time can lose is in [How The Container Works](../../explanation/how-the-container-works/#a-stop-that-runs-out-of-time).

## On br0

On a custom network such as br0, the container has an address of its own on your LAN, and every port in [Ports](../../reference/ports/) is open on that address. Set **Network type** to br0, give the container a fixed IP address, and set `UOS_SYSTEM_IP` to that address.

## Moving from the classic controller

Before the first start, put a backup of the classic UniFi Network application, a `.unf` file, in `/mnt/user/appdata/unifios/import`. While the backup has an adopted USG, or another gateway UniFi Network 11 no longer supports, the start installs a build that still supports it ([How To Choose A Version](../choose-a-version/#keep-a-usg-supported)). When you sign in to a UI account during setup, setup offers to restore the backup; with a local account, restore it after setup instead ([How To Move From The Classic Controller](../move-from-the-classic-controller/)).
