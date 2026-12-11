"""Tests for size_report.py (manifest rewriting and the baseline check)."""

import tomllib
import unittest

import size_report


def report(**sizes):
    """A report with the given stripped sizes.

    Args:
        **sizes: App name to stripped size in bytes.

    Returns:
        The report dict.
    """
    apps = {name: {"raw": 2 * s, "stripped": s} for name, s in sizes.items()}
    return {"target": "x86_64-linux", "profile": {}, "apps": apps}


class ResolveDepTests(unittest.TestCase):
    """``workspace = true`` dependencies become standalone ones."""

    def test_merges_features_and_keeps_flags(self):
        workspace = {"tokio": {"version": "1", "features": ["macros"]}}
        spec = {
            "workspace": True,
            "features": ["net", "macros"],
            "default-features": False,
        }
        dep = size_report.resolve_dep("tokio", spec, workspace)
        self.assertEqual(dep["features"], ["macros", "net"])
        self.assertFalse(dep["default-features"])
        self.assertEqual(dep["version"], "1")

    def test_string_versions_and_paths(self):
        workspace = {"http": "1", "local": {"path": "crates/x"}}
        dep = size_report.resolve_dep("http", {"workspace": True}, workspace)
        self.assertEqual(dep, {"version": "1"})
        dep = size_report.resolve_dep("local", {"workspace": True}, workspace)
        self.assertTrue(dep["path"].endswith("crates/x"))
        self.assertTrue(dep["path"].startswith("/"))
        self.assertEqual(size_report.resolve_dep("y", "2", workspace), "2")


class ManifestTests(unittest.TestCase):
    """The standalone manifest parses and carries the profile."""

    def test_round_trips_through_toml(self):
        root = {
            "workspace": {
                "package": {"edition": "2024"},
                "dependencies": {"serde": {"version": "1"}},
            }
        }
        member = {
            "package": {"name": "app", "edition": {"workspace": True}},
            "dependencies": {"serde": {"workspace": True}},
            "dev-dependencies": {"serde": {"workspace": True}},
            "features": {"dev": ["serde/std"]},
        }
        profile = {"release": {"lto": "fat", "codegen-units": 1}}
        text = size_report.standalone_manifest(member, root, profile)
        parsed = tomllib.loads(text)
        self.assertEqual(parsed["package"]["edition"], "2024")
        self.assertEqual(parsed["dependencies"]["serde"]["version"], "1")
        self.assertNotIn("dev-dependencies", parsed)
        self.assertEqual(parsed["features"]["dev"], ["serde/std"])
        self.assertEqual(parsed["profile"]["release"]["lto"], "fat")
        self.assertEqual(parsed["workspace"], {})


class CompareTests(unittest.TestCase):
    """Growth past the tolerance fails; shrinkage is reported."""

    def test_growth_and_shrinkage(self):
        base = report(a=1000, b=1000, c=1000)
        current = report(a=1040, b=1100, c=800)
        grown, shrunk = size_report.compare(current, base, 5.0)
        self.assertEqual(len(grown), 1)
        self.assertTrue(grown[0].startswith("b:"))
        self.assertEqual(len(shrunk), 1)
        self.assertTrue(shrunk[0].startswith("c:"))

    def test_missing_app_is_a_regression(self):
        grown, _ = size_report.compare(report(), report(a=1), 5.0)
        self.assertEqual(grown, ["a: missing from the report"])


if __name__ == "__main__":
    unittest.main()
