"""Tests of debian-snapshot's dependency check.

python3 -I -m unittest discover -s scripts -p 'test_*.py'
"""

import importlib.util
import os
import unittest

_spec = importlib.util.spec_from_file_location(
    "debian_snapshot", os.path.join(os.path.dirname(os.path.abspath(__file__)), "debian-snapshot.py"))
snapshot = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(snapshot)


class DependencyTest(unittest.TestCase):
    versions = {"libc6": "2.41-12+deb13u5", "libssl3t64": "3.5.10-1~deb13u1", "debconf": "1.5.91"}
    provided = {"debconf-2.0": [None], "awk": ["1:5.2.1-2"]}

    def test_takes_versions_alternatives_and_provides(self):
        paragraph = {
            "Package": "openssl",
            "Pre-Depends": "libc6 (>= 2.34)",
            "Depends": "libssl3t64 (= 3.5.10-1~deb13u1), debconf (>= 0.5) | debconf-2.0, awk:any",
        }
        self.assertEqual(snapshot.unmet(paragraph, self.versions, self.provided), [])

    def test_names_each_clause_nothing_satisfies(self):
        paragraph = {
            "Package": "openssl",
            "Depends": "libssl3t64 (>= 3.6), libnew1, debconf-2.0 (>= 1.0)",
        }
        self.assertEqual(snapshot.unmet(paragraph, self.versions, self.provided),
                         ["libssl3t64 (>= 3.6)", "libnew1", "debconf-2.0 (>= 1.0)"])

    def test_reads_versioned_provides(self):
        self.assertEqual(snapshot.provides({"Package": "mawk", "Provides": "awk (= 1:5.2.1-2), x-awk"}),
                         [("awk", "1:5.2.1-2"), ("x-awk", None)])
        with self.assertRaises(ValueError):
            snapshot.provides({"Package": "bad", "Provides": "Not A Name!"})


if __name__ == "__main__":
    unittest.main()
