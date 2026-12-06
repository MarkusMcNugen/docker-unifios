"""Tests of debian_versions against the orderings dpkg gives.

python3 -I -m unittest discover -s scripts -p 'test_*.py'
"""

import unittest

from debian_versions import compare, paragraphs, split


def sign(number):
    return (number > 0) - (number < 0)


class CompareTest(unittest.TestCase):
    def test_orders_as_dpkg_does(self):
        cases = [
            ("1.0", "1.0", 0),
            ("1.0-1", "1.0-1", 0),
            ("1.0", "1.0-0", 0),
            ("0:1.0", "1.0", 0),
            ("1.0", "1.0-1", -1),
            ("1.0~rc1", "1.0", -1),
            ("1.0~~", "1.0~", -1),
            ("1.0", "1.0+b1", -1),
            ("1.0", "1.0a", -1),
            ("1.0a", "1.0+", -1),
            ("1.9", "1.10", -1),
            ("1.2.3-a", "1.2.3-b", -1),
            ("2.0", "1:1.0", -1),
            ("3.5.9-1~deb13u1", "3.5.9-1", -1),
            ("3.5.9-1~deb13u1", "3.5.9-1~deb13u2", -1),
            ("2.41-12+deb13u5", "2.41-12+deb13u6", -1),
            ("8.14.1-2+deb13u7", "8.14.1-2+deb13u10", -1),
            ("257.13-1~deb13u1", "257.9-1~deb13u1", 1),
        ]
        for a, b, expected in cases:
            with self.subTest(a=a, b=b):
                self.assertEqual(sign(compare(a, b)), expected)
                self.assertEqual(sign(compare(b, a)), -expected)

    def test_splits_epoch_upstream_and_revision(self):
        self.assertEqual(split("1:2.3-4-5"), (1, "2.3-4", "5"))
        self.assertEqual(split("2.3"), (0, "2.3", ""))
        with self.assertRaises(ValueError):
            split("a:1.0")
        with self.assertRaises(ValueError):
            split("-1")


class ParagraphsTest(unittest.TestCase):
    def test_reads_fields_and_continuation_lines(self):
        text = (
            "Package: curl\nStatus: install ok installed\nVersion: 8.14.1-2+deb13u7\n"
            "Description: a tool\n first line\n .\n last line\n"
            "\n\n"
            "Package: libc6\nVersion: 2.41-12+deb13u5\n"
        )
        found = list(paragraphs(text))
        self.assertEqual([p["Package"] for p in found], ["curl", "libc6"])
        self.assertEqual(found[0]["Description"], "a tool\nfirst line\n.\nlast line")
        self.assertEqual(found[1]["Version"], "2.41-12+deb13u5")

    def test_refuses_lines_it_cannot_read(self):
        with self.assertRaises(ValueError):
            list(paragraphs(" orphan continuation\n"))
        with self.assertRaises(ValueError):
            list(paragraphs("Package: x\nno colon here\n"))


if __name__ == "__main__":
    unittest.main()
