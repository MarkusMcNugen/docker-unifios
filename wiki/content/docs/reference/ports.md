---
title: Ports
weight: 3
---

The firewall inside the container lets in the ports below and drops every other inbound connection. Most are the ports Ubiquiti's installer publishes, read from the installer of the build that runs; every build in the catalog publishes the same ones.

| Port | Use |
|---|---|
| tcp 443, tcp 80 | the web interface |
| tcp 8080 | device inform |
| udp 3478 | STUN |
| udp 10001 | device discovery |
| udp 10002 | the image's discovery relay, which passes each datagram on to udp 10001 inside the container |
| udp 10003 | UniFi OS |
| udp 5514 | remote syslog from devices |
| tcp 6789 | speed test |
| tcp 8444, tcp 8880 to 8882 | the hotspot portal |
| tcp 5671, tcp 28082 | UniFi Network |
| tcp 9543 | Identity Hub |

tcp 80, tcp 443, udp 10001 and udp 10002 are the image's own additions; the rest come from the installer.

## Closed ports

tcp 8443, UniFi Network's own web interface, stays closed unless `UNIFIOS_ALLOW_8443=true`. UniFi OS's services also listen on ports Ubiquiti does not publish, among them tcp 8843 and 9443, and the firewall keeps those to the container itself. A port the installer publishes on 127.0.0.1 only, such as UniFi Core's 11084, is never opened.

## The rules

The firewall is one nftables table, `unifios`, in the container's own network namespace, written before UniFi OS starts and replaced whole at each start. Its input chain drops by default. In order, it:

1. accepts everything on the loopback interface;
2. drops packets that connection tracking finds invalid;
3. accepts packets of connections already let in, and related ones;
4. accepts ICMP and ICMPv6;
5. accepts the tcp and udp ports above.

The start's log names the open ports in a line beginning `firewall: inbound tcp`. `UNIFIOS_FIREWALL=false` starts UniFi OS without the table.

## On each kind of network

On Docker's bridge, a port answers on the host only where it is published with `-p`, so publish the ones your devices and features use. Devices cannot reach the container's own address there; `UOS_SYSTEM_IP` gives UniFi Network the host's address to hand them.

On a macvlan or ipvlan network, such as Unraid's br0, the container has an address of its own on the LAN, and every open port answers there without `-p`.

With host networking, the container shares the host's network namespace. The start sees the host's network devices or other programs' sockets in it, writes no rules and says so in the log, so the host's own firewall is never touched.
