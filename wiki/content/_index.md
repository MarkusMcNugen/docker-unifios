---
title: UniFi OS Server Wiki
toc: false
---

Ubiquiti's UniFi OS Server in one container. It downloads Ubiquiti's own installer at its first start, checks it against Ubiquiti's SHA-256, and runs UniFi OS under systemd with SYS_ADMIN dropped, behind a firewall that lets in only the ports Ubiquiti publishes.

{{< cards >}}
  {{< card link="docs/how-to/" title="How-to" subtitle="One task per page: choosing a build, going back to an older one, fixing a failure, building and testing." icon="cog" >}}
  {{< card link="docs/explanation/" title="Explanation" subtitle="What a start does, and what each security measure protects against." icon="book-open" >}}
  {{< card link="docs/reference/" title="Reference" subtitle="Environment variables, the appdata volume, ports and the firewall's rules, log lines, versions." icon="document-text" >}}
{{< /cards >}}

## Quick links

- **Picking a build?** [How To Choose A Version](docs/how-to/choose-a-version/), from `latest` to an installer the catalog does not list.
- **Which ports to publish?** [Ports](docs/reference/ports/), for Docker's bridge, macvlan and host networking.
- **Refused an older build?** [How To Choose A Version](docs/how-to/choose-a-version/#go-back-to-an-older-build).
- **The container stopped?** [How To Fix A Failure](docs/how-to/fix-a-failure/), keyed by the error the start wrote.

## Wiki contents

### How-to

- [How To Choose A Version](docs/how-to/choose-a-version/) - `latest`, `stable` or an exact build, an installer the catalog does not list, and going back to an older build.
- [How To Build And Test](docs/how-to/build-and-test/) - the image from source, the bootstrapper's checks, the first-boot test against Ubiquiti's installer and the static checks.
- [How To Fix A Failure](docs/how-to/fix-a-failure/) - each error a start can stop with, and what to do about it.

### Explanation

- [How The Container Works](docs/explanation/how-the-container-works/) - a start step by step, from the cgroup tree to UniFi OS's systemd.
- [Security Model](docs/explanation/security-model/) - what the image checks, what runs with which privileges, and what it leaves to UniFi OS.

### Reference

- [Environment Variables](docs/reference/environment-variables/) - every variable, its default and what it accepts.
- [The Appdata Volume](docs/reference/appdata-volume/) - the folders UniFi OS keeps its data in, the installer cache and the image's own records.
- [Ports](docs/reference/ports/) - what the firewall lets in, what it keeps closed, and its rules.
- [Log Messages](docs/reference/log-messages/) - the lines a start writes, in order, and what each means.
- [Versions And The Catalog](docs/reference/versions-and-catalog/) - where builds come from, the floor, and what each catalog entry contains.
