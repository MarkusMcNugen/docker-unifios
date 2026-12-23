#!/usr/bin/env python3
"""Writes catalog/uos.json from Ubiquiti's own release posts.

Usage: python3 scripts/uos-releases.py [catalog/uos.json]

Reads the GraphQL API behind community.ui.com, the one its pages use, with
the query and fragment text taken from the site's current script bundle.
Every post titled "UniFi OS Server" becomes catalog entries for linux-x64
and linux-arm64: its version, its stage (GA as official, RC as
release-candidate), each installer's address, its size from the download
server, and the SHA-256 Ubiquiti publishes beside it. A post whose stage is
unknown or whose Linux installers or checksums are missing stops the run.
The catalog's floor is kept, and builds below it are left out.

The floor's bulletin is the newest Security Advisory Bulletin it accounts
for. A newer bulletin whose post names UniFi OS Server stops the run before
the catalog is written, naming the bulletin, so that a person reads it and
sets the floor and its bulletin.

Exit status: 0 when the catalog was written or this text printed for -h,
1 when the catalog's floor or a post could not be read, 2 when no connection
to Ubiquiti's servers could be made, 3 when a newer bulletin names UniFi OS
Server.
"""

import json
import os
import re
import struct
import sys
import urllib.error
import urllib.request
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import installer_zip  # noqa: E402  (beside this script, which python -I leaves off the path)

SITE = "https://community.ui.com/releases"
API = "https://community.svc.ui.com/"
DOWNLOADS = "https://fw-download.ubnt.com/data/unifi-os-server/"
USER_AGENT = "docker-unifios-release-check"
STAGES = {"GA": "official", "RC": "release-candidate"}
PLATFORMS = {"linux-x64": re.compile(r"-linux-x64-"), "linux-arm64": re.compile(r"-linux-arm64-")}
PLACEHOLDER = re.compile(r"\$\{\w+\}")
SHA256 = re.compile(r"[0-9a-f]{64}")
BULLETIN = "Security Advisory Bulletin"


class Unreachable(Exception):
    pass


FETCHABLE = ("https://community.ui.com/", "https://community.svc.ui.com/", DOWNLOADS)


def fetch(url, data=None, method=None, extra_headers=None):
    if not url.startswith(FETCHABLE):
        raise ValueError(f"{url} is not on Ubiquiti's community or download servers")
    headers = {"User-Agent": USER_AGENT, **(extra_headers or {})}
    if data is not None:
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return response.read(), response.headers
    except (urllib.error.URLError, TimeoutError) as error:
        raise Unreachable(f"{url}: {error}") from error


def bundle_text():
    page, _ = fetch(SITE)
    match = re.search(rb'src="(/assets/index-[A-Za-z0-9_-]+\.js)"', page)
    if not match:
        raise ValueError(f"{SITE} names no script bundle")
    bundle, _ = fetch("https://community.ui.com" + match.group(1).decode())
    return bundle.decode("utf-8", "replace")


class Api:
    def __init__(self, js):
        self.js = js
        self.fragments = {}
        for m in re.finditer(r"fragment (\w+) on \w+[^`]*", js):
            self.fragments.setdefault(m.group(1), PLACEHOLDER.sub("", m.group(0)))

    def document(self, name):
        found = re.search(r"query " + name + r"\b[^`]*", self.js)
        if not found:
            raise ValueError(f"the site bundle has no query {name}")
        query = PLACEHOLDER.sub("", found.group(0))
        needed, pending = {}, [query]
        while pending:
            for ref in re.findall(r"\.\.\.(\w+)", pending.pop()):
                if ref in self.fragments and ref not in needed:
                    needed[ref] = self.fragments[ref]
                    pending.append(self.fragments[ref])
        return query + "\n" + "\n".join(needed.values())

    def call(self, name, variables):
        body = json.dumps({"operationName": name, "query": self.document(name), "variables": variables})
        raw, _ = fetch(API, body.encode())
        result = json.loads(raw)
        if result.get("errors"):
            raise ValueError(f"{name}: {json.dumps(result['errors'])[:600]}")
        return result["data"]


def size_of(url):
    _, headers = fetch(url, method="HEAD")
    length = headers.get("Content-Length")
    if length is None or not length.isdigit():
        raise ValueError(f"{url} reports no size")
    return int(length)


def published_sha256(url):
    raw, _ = fetch(url + ".sha256sum")
    text = raw.decode("ascii", "replace").strip().lower()
    digest = text.split()[0] if text else ""
    if not SHA256.fullmatch(digest):
        raise ValueError(f"{url}.sha256sum has no SHA-256 in it: {text[:100]!r}")
    return digest


def byte_range(url, start, end):
    """Bytes start to end, both included, of the file at url."""
    raw, _ = fetch(url, extra_headers={"Range": f"bytes={start}-{end}"})
    if len(raw) != end - start + 1:
        raise ValueError(f"{url} returned {len(raw)} bytes for the range {start}-{end}")
    return raw


def bundled_network(url, size):
    """The unifi package's version in the *.dpkg.status entry of the ZIP
    appended to the installer at url, read with range requests; None when
    the installer has no such entry, as 5.x installers have not."""
    archive = installer_zip.Archive(lambda start, end: byte_range(url, start, end), size, url)
    name = archive.find(".dpkg.status")
    if name is None:
        return None
    for block in archive.read(name).decode("utf-8", "replace").split("\n\n"):
        if re.search(r"^Package: unifi$", block, re.M):
            version = re.search(r"^Version: (\S+)$", block, re.M)
            if version:
                return version.group(1)
    raise ValueError(f"{url}: {name} lists no unifi package")


def bulletins_naming_uos(api, after):
    """The Security Advisory Bulletins numbered above `after` whose posts
    name UniFi OS Server, as (number, address), lowest first."""
    posts, offset = [], 0
    while True:
        page = api.call("GetReleases", {"limit": 50, "offset": offset, "searchTerm": BULLETIN, "sortBy": "LATEST"})
        items = page["releases"]["items"]
        posts += [p for p in items if str(p.get("title", "")).startswith(BULLETIN)]
        offset += len(items)
        if not items or offset >= page["releases"]["totalCount"]:
            break
    naming = []
    for post in posts:
        number = str(post.get("version", ""))
        if not number.isdigit():
            raise ValueError(f"the post {post.get('title')!r} gives no bulletin number: {number!r}")
        if int(number) <= after:
            continue
        release = api.call("GetRelease", {"id": post["id"]})["release"]
        if "UniFi OS Server" in json.dumps(release):
            naming.append((int(number), f"{SITE}/{post['slug']}/{post['id']}"))
    return sorted(naming)


def version_key(version):
    return tuple(int(part) for part in version.split("."))


def builds(api, floor):
    """The catalog entries of every post at or above the floor version;
    posts below it are left out before their installers are read."""
    posts, offset = [], 0
    while True:
        page = api.call("GetReleases", {"limit": 50, "offset": offset, "searchTerm": "UniFi OS Server", "sortBy": "LATEST"})
        items = page["releases"]["items"]
        posts += [p for p in items if p.get("title") == "UniFi OS Server"]
        offset += len(items)
        if not items or offset >= page["releases"]["totalCount"]:
            break
    out = []
    for post in posts:
        if version_key(post["version"]) < version_key(floor):
            print(f"left out {post['version']}: below the floor {floor}", flush=True)
            continue
        stage = post.get("stage")
        if stage not in STAGES:
            raise ValueError(f"UniFi OS Server {post.get('version')} has stage {stage!r}, which the catalog does not map")
        release = api.call("GetRelease", {"id": post["id"]})["release"]
        links = set(re.findall(re.escape(DOWNLOADS) + r"[A-Za-z0-9._-]+", json.dumps(release)))
        for platform, pattern in PLATFORMS.items():
            installers = sorted(u for u in links if pattern.search(u) and not u.endswith(("sum", ".exe", ".dmg")))
            if len(installers) != 1:
                raise ValueError(f"UniFi OS Server {post['version']} names {len(installers)} {platform} installers")
            url = installers[0]
            size = size_of(url)
            build = {
                "version": post["version"],
                "channel": STAGES[stage],
                "platform": platform,
                "url": url,
                "size": size,
                "sha256": published_sha256(url),
            }
            network = bundled_network(url, size)
            if network:
                build["network"] = network
            out.append(build)
            print(f"{post['version']} {STAGES[stage]} {platform} network {network or '-'}: {url}", flush=True)
    return out


def main(argv):
    if len(argv) > 1 and argv[1] in ("-h", "--help"):
        print(__doc__, end="")
        return 0
    target = argv[1] if len(argv) > 1 else "catalog/uos.json"
    try:
        with open(target, encoding="utf-8") as current:
            floor = json.load(current)["floor"]
        if not isinstance(floor["bulletin"], int):
            raise ValueError(f"floor.bulletin is {floor['bulletin']!r}, not a number")
    except (OSError, ValueError, KeyError) as error:
        print(f"could not read the floor from {target}: {error}", file=sys.stderr, flush=True)
        return 1
    try:
        api = Api(bundle_text())
        naming = bulletins_naming_uos(api, floor["bulletin"])
        found = [] if naming else builds(api, floor["version"])
    except Unreachable as error:
        print(f"could not connect to Ubiquiti's servers: {error}", file=sys.stderr, flush=True)
        return 2
    except (ValueError, KeyError, TypeError, struct.error, zlib.error) as error:
        print(f"could not read the release posts: {error}", file=sys.stderr, flush=True)
        return 1
    if naming:
        for number, address in naming:
            print(f"{BULLETIN} {number:03d} names UniFi OS Server: {address}", file=sys.stderr, flush=True)
        print(f"read each one, raise the floor in {target} when it names builds above the floor's,"
              f" and set floor.bulletin to {naming[-1][0]}", file=sys.stderr, flush=True)
        return 3
    if not found:
        print("no UniFi OS Server release posts were found", file=sys.stderr, flush=True)
        return 1
    kept = sorted(found, key=lambda b: (version_key(b["version"]), b["platform"]), reverse=True)
    with open(target, "w", encoding="utf-8", newline="\n") as catalog:
        json.dump({"floor": floor, "builds": kept}, catalog, indent=2)
        catalog.write("\n")
    print(f"wrote {len(kept)} builds to {target}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
