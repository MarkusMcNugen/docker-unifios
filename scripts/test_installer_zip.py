"""Tests of installer_zip against an archive appended to other bytes, as an
installer carries one.

python3 -I -m unittest discover -s scripts -p 'test_*.py'
"""

import io
import unittest
import zipfile
import zlib

from installer_zip import Archive

STATUS = b"Package: unifi\nVersion: 10.6.109-36013-1\nArchitecture: all\n\n" * 50


def installer(entries):
    """An ELF-like head with a ZIP of entries (name, bytes, method) after it."""
    body = io.BytesIO()
    with zipfile.ZipFile(body, "w") as archive:
        for name, data, method in entries:
            archive.writestr(zipfile.ZipInfo(name), data, compress_type=method)
    return b"\x7fELF" + bytes(range(256)) * 40 + body.getvalue()


def reader(data, calls=None):
    def read_range(start, end):
        if calls is not None:
            calls.append((start, end))
        return data[start:end + 1]
    return read_range


class ArchiveTest(unittest.TestCase):
    def test_reads_deflated_and_stored_entries_behind_a_program(self):
        data = installer([("trixie.dpkg.status", STATUS, zipfile.ZIP_DEFLATED),
                          ("portmap.json", b'{"UOS": {}}', zipfile.ZIP_STORED)])
        archive = Archive(reader(data), len(data))
        self.assertEqual(archive.find(".dpkg.status"), "trixie.dpkg.status")
        self.assertIsNone(archive.find(".keyring"))
        self.assertEqual(archive.read("trixie.dpkg.status"), STATUS)
        self.assertEqual(archive.read("portmap.json"), b'{"UOS": {}}')

    def test_reads_only_the_ranges_it_needs(self):
        data = installer([("big.bin", bytes(200000), zipfile.ZIP_STORED),
                          ("small.txt", b"x", zipfile.ZIP_STORED)])
        calls = []
        Archive(reader(data, calls), len(data)).read("small.txt")
        self.assertLess(sum(end - start + 1 for start, end in calls), 70000)

    def test_refuses_damaged_data(self):
        data = bytearray(installer([("portmap.json", b'{"UOS": {}}', zipfile.ZIP_STORED)]))
        at = bytes(data).find(b'{"UOS"')
        data[at + 2] ^= 0xFF
        archive = Archive(reader(bytes(data)), len(data))
        with self.assertRaises(ValueError):
            archive.read("portmap.json")

    def test_refuses_a_file_without_an_archive(self):
        data = b"\x7fELF" + bytes(1000)
        with self.assertRaises(ValueError):
            Archive(reader(data), len(data))
        with self.assertRaises((ValueError, zlib.error)):
            Archive(reader(installer([])), len(installer([]))).read("missing")


if __name__ == "__main__":
    unittest.main()
