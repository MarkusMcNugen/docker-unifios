---
title: UniFi OS Server Wiki
toc: false
---

Ubiquiti's UniFi OS Server in one container. It downloads Ubiquiti's own installer at its first start, checks it against Ubiquiti's SHA-256, and runs UniFi OS under systemd with SYS_ADMIN dropped, behind a firewall that lets in only the ports Ubiquiti publishes.

{{< cards >}}
  {{< card link="docs/tutorials/" title="Tutorials" subtitle="Your first system, from an empty folder to UniFi Network." icon="academic-cap" >}}
  {{< card link="docs/how-to/" title="How-to" subtitle="One task per page: choosing a build, running on Unraid, moving from the classic controller, fixing a failure." icon="cog" >}}
  {{< card link="docs/explanation/" title="Explanation" subtitle="What a start does, and what each security measure protects against." icon="book-open" >}}
  {{< card link="docs/reference/" title="Reference" subtitle="Environment variables, the appdata volume, ports and the firewall's rules, log lines, versions." icon="document-text" >}}
{{< /cards >}}

## Quick links

- **New here?** [Your First System](docs/tutorials/first-system/), from an empty folder to UniFi Network.
- **Picking a build?** [How To Choose A Version](docs/how-to/choose-a-version/), from `latest` to an installer the catalog does not list.
- **Which ports to publish?** [Ports](docs/reference/ports/), for Docker's bridge, macvlan and host networking.
- **Refused an older build?** [How To Choose A Version](docs/how-to/choose-a-version/#go-back-to-an-older-build).
- **The container stopped?** [How To Fix A Failure](docs/how-to/fix-a-failure/), sorted by the error in the log.

## Wiki contents

### Tutorials

| Page | What it covers |
|---|---|
| [Your First System](docs/tutorials/first-system/) | Start the container, set UniFi OS up with a local account and open UniFi Network. |

### How-to

| Page | What it covers |
|---|---|
| [How To Choose A Version](docs/how-to/choose-a-version/) | `latest`, `stable` or an exact build, an installer the catalog does not list, and going back to an older build. |
| [How To Run On Unraid](docs/how-to/run-on-unraid/) | The template's settings and extra parameters, the stop timeouts Unraid needs, and br0. |
| [How To Move From The Classic Controller](docs/how-to/move-from-the-classic-controller/) | A classic UniFi Network backup, restored during setup with a UI account or after setup with any account. |
| [How To Fix A Failure](docs/how-to/fix-a-failure/) | Each error a start can stop with, and what to do about it. |
| [How To Build And Test](docs/how-to/build-and-test/) | The image from source, the bootstrapper's checks, the tests against Ubiquiti's installer and the static checks. |

### Explanation

| Page | What it covers |
|---|---|
| [How The Container Works](docs/explanation/how-the-container-works/) | A start step by step, from the cgroup tree to UniFi OS's systemd. |
| [Security Model](docs/explanation/security-model/) | What the image checks, what runs with which privileges, and what is left to UniFi OS. |

### Reference

| Page | What it covers |
|---|---|
| [Environment Variables](docs/reference/environment-variables/) | Every variable, its default and the values it accepts. |
| [The Appdata Volume](docs/reference/appdata-volume/) | The folders with UniFi OS's data, the installer cache and the image's own records. |
| [Ports](docs/reference/ports/) | The ports the firewall opens, the ones that stay closed, and its rules. |
| [Log Messages](docs/reference/log-messages/) | The lines a start writes, in order, and what each means. |
| [Versions And The Catalog](docs/reference/versions-and-catalog/) | Where builds come from, the oldest version offered, and what each catalog entry contains. |
