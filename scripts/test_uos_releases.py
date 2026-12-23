"""Tests of uos-releases' check of Ubiquiti's Security Advisory Bulletins.

python3 -I -m unittest discover -s scripts -p 'test_*.py'
"""

import importlib.util
import os
import unittest

_spec = importlib.util.spec_from_file_location(
    "uos_releases", os.path.join(os.path.dirname(os.path.abspath(__file__)), "uos-releases.py"))
releases = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(releases)


class FakeApi:
    """Gives GetReleases pages of `posts` and GetRelease the body in `bodies`,
    keeping the ids GetRelease was called with."""

    def __init__(self, posts, bodies):
        self.posts, self.bodies, self.read = posts, bodies, []

    def call(self, name, variables):
        if name == "GetReleases":
            start = variables["offset"]
            items = self.posts[start:start + variables["limit"]]
            return {"releases": {"items": items, "totalCount": len(self.posts)}}
        self.read.append(variables["id"])
        return {"release": self.bodies[variables["id"]]}


def post(title, version):
    return {"title": title, "version": version, "slug": title.replace(" ", "-") + "-" + version, "id": "id-" + version}


class BulletinTest(unittest.TestCase):
    def test_names_newer_bulletins_that_name_unifi_os_server(self):
        posts = [post("Security Advisory Bulletin", "075"), post("UniFi Mobile Routers", "1.17.18"),
                 post("Security Advisory Bulletin 070", "070"), post("Security Advisory Bulletin", "067")]
        posts += [post("WiFiman Desktop", str(n)) for n in range(60)]
        bodies = {"id-075": {"content": "<p>UniFi OS Server 6.0.24 and earlier</p>"},
                  "id-070": {"content": "<p>UniFi Protect Application 6.1.70 and earlier</p>"}}
        api = FakeApi(posts, bodies)
        self.assertEqual(releases.bulletins_naming_uos(api, 67),
                         [(75, releases.SITE + "/Security-Advisory-Bulletin-075/id-075")])
        self.assertEqual(sorted(api.read), ["id-070", "id-075"])

    def test_leaves_out_builds_below_the_floor_before_reading_them(self):
        posts = [post("UniFi OS Server", "5.1.19"), post("UniFi OS Server", "4.3.6")]
        api = FakeApi(posts, {})
        self.assertEqual(releases.builds(api, "5.1.37"), [])
        self.assertEqual(api.read, [])

    def test_refuses_a_bulletin_post_without_a_number(self):
        api = FakeApi([post("Security Advisory Bulletin", "")], {})
        with self.assertRaises(ValueError):
            releases.bulletins_naming_uos(api, 67)


if __name__ == "__main__":
    unittest.main()
