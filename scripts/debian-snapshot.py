#!/usr/bin/env python3
"""Writes catalog/debian.json: the Debian updates each UniFi OS Server build takes.

Usage: python3 scripts/debian-snapshot.py [catalog/uos.json [catalog/debian.json]]

For each build in the catalog whose installer has a trixie package status
(6.x; 5.x builds run bullseye, whose sources Ubiquiti froze, and take
nothing), reads that status and the Debian archive keyring beside it from the
installer's ZIP with range requests. For trixie, trixie-updates and
trixie-security, the suites Ubiquiti's own sources list besides backports,
reads InRelease from deb.debian.org, has gpgv check its signature against
that keyring, and reads the Packages index of each architecture the builds
use, checked against the size and SHA-256 the signed InRelease gives. Every
installed package with a newer version in a suite becomes an update naming
the newest such version's file, size, SHA-256 and suite, whose InRelease date
also names the snapshot.debian.org archive that keeps the file once Debian
supersedes it. Packages Ubiquiti's apt preferences pin against changes are
left alone. An update whose Depends or Pre-Depends the installed and updated
packages do not satisfy stops the run, since a build must not take it
untested.

Exit status: 0 when the file was written or this text printed for -h, 1 when
a package status, index, signature or dependency failed its check, 2 when no
connection to a server could be made.
"""

import email.utils
import hashlib
import json
import lzma
import os
import re
import struct
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import debian_versions  # noqa: E402  (beside this script, which python -I leaves off the path)
import installer_zip  # noqa: E402

USER_AGENT = "docker-unifios-debian-snapshot"
FETCHABLE = ("https://deb.debian.org/", "https://fw-download.ubnt.com/data/unifi-os-server/")
ARCHITECTURES = {"linux-x64": "amd64", "linux-arm64": "arm64"}
SUITES = (
    ("trixie", "https://deb.debian.org/debian"),
    ("trixie-updates", "https://deb.debian.org/debian"),
    ("trixie-security", "https://deb.debian.org/debian-security"),
)
# Ubiquiti's apt preferences in the image pin these to -10, so apt never
# changes them: hostapd (10-dont-update) and the applications 10-unsupport
# names.
PINNED = frozenset({
    "hostapd", "unifi-directory", "unifi-native", "apollo", "unifi-connect", "uid-agent", "unifi-access",
    "fabric-agent", "unifi-drive-config", "unifi-drive", "unifi-credential-server", "unifi-talk",
})
RELATION = re.compile(r"^([a-z0-9][a-z0-9+.-]+)(?::[a-z0-9-]+)?\s*(?:\(\s*(<<|<=|=|>=|>>)\s*([^)\s]+)\s*\))?$")


class Unreachable(Exception):
    pass


def fetch(url, extra_headers=None):
    if not url.startswith(FETCHABLE):
        raise ValueError(f"{url} is not on Debian's or Ubiquiti's download servers")
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, **(extra_headers or {})})
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            return response.read()
    except (urllib.error.URLError, TimeoutError) as error:
        raise Unreachable(f"{url}: {error}") from error


def byte_range(url, start, end):
    raw = fetch(url, {"Range": f"bytes={start}-{end}"})
    if len(raw) != end - start + 1:
        raise ValueError(f"{url} returned {len(raw)} bytes for the range {start}-{end}")
    return raw


def installed(status):
    """Each installed package's paragraph from a dpkg status, by name."""
    out = {}
    for paragraph in debian_versions.paragraphs(status.decode("utf-8")):
        if paragraph.get("Status") == "install ok installed":
            out[paragraph["Package"]] = paragraph
    return out


def provides(paragraph):
    """The virtual packages a paragraph provides, each with its version or None."""
    out = []
    for item in paragraph.get("Provides", "").split(","):
        if item.strip():
            match = RELATION.match(item.strip())
            if not match:
                raise ValueError(f"{paragraph['Package']} provides {item.strip()!r}, which cannot be read")
            out.append((match.group(1), match.group(3) if match.group(2) == "=" else None))
    return out


def unmet(paragraph, versions, provided):
    """The Depends and Pre-Depends clauses of paragraph that neither versions
    (name to version) nor provided (virtual name to versions) satisfies."""
    missing = []
    for field in ("Pre-Depends", "Depends"):
        for clause in paragraph.get(field, "").split(","):
            if clause.strip() and not any(satisfies(alt.strip(), versions, provided) for alt in clause.split("|")):
                missing.append(clause.strip())
    return missing


def satisfies(alternative, versions, provided):
    match = RELATION.match(alternative)
    if not match:
        raise ValueError(f"a dependency that cannot be read: {alternative!r}")
    name, op, wanted = match.groups()
    candidates = ([versions[name]] if name in versions else []) + provided.get(name, [])
    for version in candidates:
        if op is None:
            return True
        if version is None:
            continue
        order = debian_versions.compare(version, wanted)
        if {"<<": order < 0, "<=": order <= 0, "=": order == 0, ">=": order >= 0, ">>": order > 0}[op]:
            return True
    return False


class Suite:
    """A suite's InRelease, checked once per keyring, and its Packages indexes."""

    def __init__(self, name, base):
        self.name, self.base = name, base
        self.raw = fetch(f"{base}/dists/{name}/InRelease")
        self.checked = {}
        self.indexes = {}

    def release(self, keyring):
        key = hashlib.sha256(keyring).hexdigest()
        if key not in self.checked:
            with tempfile.TemporaryDirectory() as work:
                signed, keys = os.path.join(work, "InRelease"), os.path.join(work, "keyring.gpg")
                with open(signed, "wb") as stream:
                    stream.write(self.raw)
                with open(keys, "wb") as stream:
                    stream.write(keyring)
                # gpgv looks a keyring name without a slash up in its home
                # directory, so the keyring is named ./keyring.gpg from inside
                # the folder it is in.
                result = subprocess.run(["gpgv", "--keyring", "./keyring.gpg", "--output", "-", "InRelease"],
                                        cwd=work, capture_output=True, check=False)
            if result.returncode != 0:
                tail = result.stderr.decode("utf-8", "replace").strip()[-400:]
                raise ValueError(f"{self.base}/dists/{self.name}/InRelease: gpgv refused it: {tail}")
            self.checked[key] = next(debian_versions.paragraphs(result.stdout.decode("utf-8")))
        return self.checked[key]

    def snapshot(self, release):
        date = email.utils.parsedate_to_datetime(release["Date"])
        return date.strftime("%Y%m%dT%H%M%SZ")

    def packages(self, release, architecture):
        if architecture not in self.indexes:
            path = f"main/binary-{architecture}/Packages.xz"
            hashes = {}
            for line in release.get("SHA256", "").splitlines():
                parts = line.split()
                if len(parts) == 3:
                    hashes[parts[2]] = (parts[0], int(parts[1]))
            if path not in hashes:
                raise ValueError(f"{self.name}'s InRelease lists no {path}")
            raw = fetch(f"{self.base}/dists/{self.name}/{path}")
            if (hashlib.sha256(raw).hexdigest(), len(raw)) != hashes[path]:
                raise ValueError(f"{self.name}'s {path} does not match its InRelease")
            newest = {}
            for paragraph in debian_versions.paragraphs(lzma.decompress(raw).decode("utf-8")):
                name = paragraph["Package"]
                if name not in newest or debian_versions.compare(paragraph["Version"], newest[name]["Version"]) > 0:
                    newest[name] = paragraph
            self.indexes[architecture] = newest
        return self.indexes[architecture]


def updates_for(build, suites):
    """The updates one build takes, or None when its installer has no
    trixie package status."""
    url, size = build["url"], build["size"]
    archive = installer_zip.Archive(lambda start, end: byte_range(url, start, end), size, url)
    if archive.find("trixie.dpkg.status") is None:
        return None
    packages = installed(archive.read("trixie.dpkg.status"))
    keyring = archive.read("trixie.debian.keyring")
    architecture = ARCHITECTURES[build["platform"]]
    chosen = {}
    for suite in suites:
        release = suite.release(keyring)
        index = suite.packages(release, architecture)
        for name, current in packages.items():
            offer = index.get(name)
            if name in PINNED or offer is None or offer.get("Architecture") not in (architecture, "all"):
                continue
            best = chosen.get(name, {}).get("paragraph", current)
            if debian_versions.compare(offer["Version"], best["Version"]) > 0:
                chosen[name] = {"paragraph": offer, "suite": suite, "release": release}
    versions = {name: p["Version"] for name, p in packages.items()}
    versions.update({name: c["paragraph"]["Version"] for name, c in chosen.items()})
    provided = {}
    for name in versions:
        paragraph = chosen[name]["paragraph"] if name in chosen else packages[name]
        for virtual, version in provides(paragraph):
            provided.setdefault(virtual, []).append(version)
    out = []
    for name in sorted(chosen):
        paragraph = chosen[name]["paragraph"]
        missing = unmet(paragraph, versions, provided)
        if missing:
            raise ValueError(f"{build['version']} {build['platform']}: {name} {paragraph['Version']} needs "
                             f"{'; '.join(missing)}, which the installed and updated packages do not give")
        suite = chosen[name]["suite"]
        out.append({
            "package": name,
            "architecture": paragraph["Architecture"],
            "installed": packages[name]["Version"],
            "version": paragraph["Version"],
            "suite": suite.name,
            "url": f"{suite.base}/{paragraph['Filename']}",
            "snapshot": suite.snapshot(chosen[name]["release"]),
            "size": int(paragraph["Size"]),
            "sha256": paragraph["SHA256"],
        })
    return out


def main(argv):
    if len(argv) > 1 and argv[1] in ("-h", "--help"):
        print(__doc__, end="")
        return 0
    catalog_path = argv[1] if len(argv) > 1 else "catalog/uos.json"
    target = argv[2] if len(argv) > 2 else "catalog/debian.json"
    try:
        with open(catalog_path, encoding="utf-8") as stream:
            catalog = json.load(stream)
        suites = [Suite(name, base) for name, base in SUITES]
        builds = []
        for build in catalog["builds"]:
            updates = updates_for(build, suites)
            if updates is None:
                print(f"{build['version']} {build['platform']}: no trixie package status, nothing to update", flush=True)
                continue
            builds.append({"version": build["version"], "platform": build["platform"], "updates": updates})
            print(f"{build['version']} {build['platform']}: {len(updates)} updates", flush=True)
    except Unreachable as error:
        print(f"could not connect to a server: {error}", file=sys.stderr, flush=True)
        return 2
    except (OSError, ValueError, KeyError, lzma.LZMAError, zlib.error, struct.error) as error:
        print(f"could not make the snapshot: {error}", file=sys.stderr, flush=True)
        return 1
    with open(target, "w", encoding="utf-8", newline="\n") as stream:
        json.dump({"builds": builds}, stream, indent=2)
        stream.write("\n")
    print(f"wrote {sum(len(b['updates']) for b in builds)} updates for {len(builds)} builds to {target}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
