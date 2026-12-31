---
title: Your First System
weight: 1
---

This tutorial starts UniFi OS Server in an empty folder, sets it up with a local account and opens UniFi Network, ready for your first device. Most of the time is the first download, about 760 MB.

## Start the container

Make a folder for UniFi OS's data, then start the image. Replace `192.168.1.10` with the address of your Docker host:

```bash
mkdir -p /srv/unifios
docker run -d --name unifios --restart unless-stopped --stop-timeout 120 --ulimit core=-1 \
  --cgroupns=private --cap-add=SYS_ADMIN --cap-add=NET_ADMIN --cap-add=NET_RAW \
  --tmpfs /run:exec --tmpfs /run/lock --tmpfs /tmp:exec \
  -p 11443:443 -p 8080:8080 -p 3478:3478/udp -p 10001:10002/udp \
  -v /srv/unifios:/unifios \
  -e UOS_SYSTEM_IP=192.168.1.10 \
  markusmcnugen/unifios
```

On a Docker host with AppArmor, such as Ubuntu, add `--security-opt apparmor=unconfined`. On Unraid, use the template instead ([How To Run On Unraid](../../how-to/run-on-unraid/)).

Follow the start in the log:

```bash
docker logs -f unifios
```

```text
unifios: downloading UniFi OS Server 6.0.27 for linux-x64 from https://fw-download.ubnt.com/data/unifi-os-server/...
unifios: installer verified: 757443019 bytes, SHA-256 89838fc8...
unifios: checking and unpacking the image inside the installer
unifios: UniFi OS Server 6.0.27 is unpacked: 42947 entries written, 5 whiteouts applied, 32 left alone
unifios: starting UniFi OS Server 6.0.27 with /root/uos-entrypoint.sh
```

There are more lines than these ([Log Messages](../../reference/log-messages/)), and your version may be newer. After the last one, press Ctrl+C to stop following the log; the container continues to run.

## Set it up

1. Open `https://192.168.1.10:11443/`, with your host's address. No public authority issued UniFi OS's certificate, so the browser shows a warning; continue to the page.
2. The page shows **UniFi OS Server Booting** for a minute or two, then **UniFi OS Server Setup**. Type a name for the server and choose **Next**.
3. Choose **Proceed Without a UI Account**, then **Continue Anyway**. You can also sign in to a UI account here, which adds Ubiquiti's remote management and cloud backups.
4. Under **Set Console password**, type a password twice, accept Ubiquiti's terms and choose **Finish**.

The sign-in page needs only that password.

## Open UniFi Network

Signing in opens UniFi Network's dashboard. **Server IP** shows the address you set in `UOS_SYSTEM_IP`, which UniFi devices connect to.

The devices page, at `https://192.168.1.10:11443/network/default/devices`, lists the UniFi devices UniFi Network finds on your network, ready to adopt. For a device on another network, **Adoption Instructions** on the dashboard opens [Ubiquiti's guide](https://help.ui.com/hc/en-us/articles/204909754-UniFi-Layer-3-Adoption-for-Remote-UniFi-Network-Applications).

## What you have

- `/srv/unifios` contains UniFi OS's data, UniFi Network's database and the downloaded installer, so the container can be created again without losing them ([The Appdata Volume](../../reference/appdata-volume/)).
- A newer UniFi OS Server is installed when you create the container again from a newer image, or when you update it in UniFi OS's own interface ([How To Choose A Version](../../how-to/choose-a-version/)).
- The firewall inside the container opens the ports UniFi OS and your devices use, and drops the rest ([Ports](../../reference/ports/)).

Next: [How To Move From The Classic Controller](../../how-to/move-from-the-classic-controller/) if you have a backup of the older UniFi Network application, or [How To Fix A Failure](../../how-to/fix-a-failure/) if the container stopped.
