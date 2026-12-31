---
title: Versions And The Catalog
weight: 5
---

The builds the image may install are listed in its catalog, [catalog/uos.json](https://github.com/MarkusMcNugen/docker-unifios/blob/main/catalog/uos.json), which is compiled into the bootstrapper. A newer image has a newer catalog. Which build each `UOS_VERSION` installs is in [How To Choose A Version](../../how-to/choose-a-version/).

## Where builds come from

Ubiquiti announces each UniFi OS Server build in a release post on its community site, with links to the Linux installers. `scripts/uos-releases.py` reads those posts through the site's own API and writes the catalog. Each post becomes two entries, one for `linux-x64` and one for `linux-arm64`, and Ubiquiti's stage gives the channel: a general-availability post is `official`, a release candidate `release-candidate`. A post with an unknown stage, or without both Linux installers and their checksums, stops the script, and the catalog is left as it was.

```bash
python3 scripts/uos-releases.py catalog/uos.json
```

## The floor

The catalog's `floor` is the oldest version offered, with the advisory that sets it. Builds below it are left out of the catalog, and an exact `UOS_VERSION` below it is refused. The floor is 6.0.27, the first build fixed against every flaw Ubiquiti's Security Advisory Bulletins 064, 066, 067 and 075 list for UniFi OS Server. When a later bulletin names a newer fixed build, the floor moves up to it.

The floor's `bulletin` is the number of the newest bulletin it accounts for, 75. `scripts/uos-releases.py` reads every newer bulletin's post, and when one names UniFi OS Server it stops before writing the catalog, with exit status 3 and the bulletin's address, so the daily release publishes nothing until a person has read the bulletin and set the floor and its `bulletin`.

## An entry

| Field | Contents |
|---|---|
| `version` | The build, such as `6.0.27`. |
| `channel` | `official` or `release-candidate`. |
| `platform` | `linux-x64` or `linux-arm64`. |
| `url` | The installer's address on Ubiquiti's download server. |
| `size` | The installer's size in bytes, as the download server reports it. |
| `sha256` | The SHA-256 Ubiquiti publishes beside the installer, at its address followed by `.sha256sum`. |
| `network` | The UniFi Network version the build bundles, read from the Debian package list inside the installer. 5.x installers have no such list, and their entries have no `network`. |
