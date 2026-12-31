---
title: Ports
weight: 3
---

The firewall inside the container lets in the ports below and drops every other inbound connection. Most are the ports Ubiquiti's installer publishes, read from the installer of the build that runs; every build in the catalog publishes the same ones.

| Port | Use |
|---|---|
| TCP 443, TCP 80 | The web interface. |
| TCP 8080 | Device inform. |
| UDP 3478 | STUN. |
| UDP 10001 | Device discovery. |
| UDP 10002 | The image's discovery relay, which passes each datagram on to UDP 10001 inside the container. |
| UDP 10003 | UniFi OS. |
| UDP 5514 | Remote syslog from devices. |
| TCP 6789 | The speed test. |
| TCP 8444, TCP 8880 to 8882 | The hotspot portal. |
| TCP 5671, TCP 28082 | UniFi Network. |
| TCP 9543 | Identity Hub. |

TCP 80, TCP 443, UDP 10001 and UDP 10002 are the image's own additions; the rest come from the installer.

## Closed ports

TCP 8443, UniFi Network's own web interface, stays closed unless `UNIFIOS_ALLOW_8443` is `true`. UniFi OS's services also listen on ports Ubiquiti does not publish, among them TCP 8843 and 9443, and the firewall closes those to everything outside the container. A port the installer publishes on 127.0.0.1 only, such as UniFi Core's 11084, is never opened.

## The rules

The firewall is one nftables table, `unifios`, in the container's own network namespace, written before UniFi OS starts and replaced whole at each start. Its input chain drops by default. Its rules, in order:

1. Accept everything on the loopback interface.
2. Drop packets that connection tracking finds invalid.
3. Accept packets of connections already let in, and related ones.
4. Accept ICMP and ICMPv6.
5. Accept the TCP and UDP ports above.

On an ipvlan or macvlan network whose kernel has no tc ct action, two rules follow the third: one accepts TCP packets that are not a bare SYN, and one accepts UDP to the container's ephemeral ports, so that replies pass ([Security Model](../../explanation/security-model/#the-firewall)).

The start's log lists the open ports in a line beginning `firewall: inbound tcp`. `UNIFIOS_FIREWALL=false` starts UniFi OS without the table.

## On each kind of network

On Docker's bridge, a port is open on the host only where it is published with `-p`, so publish the ones your devices and features use. Publish device discovery as `-p 10001:10002/udp`: Docker passes a device's discovery broadcast in only as a datagram addressed to the container, which only one of UniFi OS's two sockets on UDP 10001 receives, while the relay on UDP 10002 broadcasts it again inside the container, where both receive it. Devices cannot connect to the container's own address there; set `UOS_SYSTEM_IP` to the host's address, and UniFi Network sends that address to them.

On a macvlan or ipvlan network, such as Unraid's br0, the container has an address of its own on the LAN, and every open port is available on that address without `-p`. Replies to the container's own connections pass there as on any other network; how the start makes sure of that is in [Security Model](../../explanation/security-model/#the-firewall).

Host networking is not supported. UniFi OS takes its serial number from a virtual network interface named eth0, which a host's own network interface is not, so the start stops with a message that lists the networks to use instead. The firewall also writes no rules in a network namespace that shows the host's network devices or other programs' sockets, so the host's own firewall is never touched.
