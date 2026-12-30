"""Tests for prune_caches.py (no network)."""

import unittest

from prune_caches import Cache, family, keeps_caches, plan_deletions

MASTER = "refs/heads/master"
RUST = "v0-rust-stable-coverage-Linux-x64"


def cache(cache_id, key, ref=MASTER, day=1):
    """Build a Cache created on the given day of December 2026.

    Args:
        cache_id: The cache id.
        key: The cache key.
        ref: The git ref.
        day: Day of the month, for ordering.

    Returns:
        The Cache.
    """
    return Cache(cache_id, key, ref, f"2026-12-{day:02d}T00:00:00Z", 10)


class FamilyTests(unittest.TestCase):
    """Trailing hash segments are dropped, names are kept."""

    def test_strips_environment_and_lockfile_hashes(self):
        self.assertEqual(family(f"{RUST}-0a1b2c3d-4e5f6a7b"), RUST)

    def test_keeps_short_or_non_hex_segments(self):
        self.assertEqual(family("bun-1.3.13-linux"), "bun-1.3.13-linux")
        self.assertEqual(family("v0-rust-beta-abc"), "v0-rust-beta-abc")

    def test_never_returns_empty(self):
        self.assertEqual(family("0a1b2c3d"), "0a1b2c3d")


class KeepsCachesTests(unittest.TestCase):
    """Only the default branch and open pull requests keep caches."""

    def test_default_branch(self):
        self.assertTrue(keeps_caches(MASTER, MASTER, frozenset()))

    def test_open_and_closed_pull_requests(self):
        self.assertTrue(keeps_caches("refs/pull/7/merge", MASTER, {7}))
        self.assertFalse(keeps_caches("refs/pull/8/merge", MASTER, {7}))

    def test_other_refs(self):
        self.assertFalse(keeps_caches("refs/heads/topic", MASTER, {7}))
        self.assertFalse(keeps_caches("refs/tags/v1.0.0", MASTER, {7}))


class PlanDeletionsTests(unittest.TestCase):
    """The newest caches of each family survive on kept refs."""

    def ids(self, caches, keep=1, open_pulls=frozenset()):
        """Plan deletions against master.

        Args:
            caches: The Caches in scope.
            keep: Caches to keep per family.
            open_pulls: Numbers of the open pull requests.

        Returns:
            The ids to delete, oldest first.
        """
        return [c.id for c in plan_deletions(caches, keep, MASTER, open_pulls)]

    def test_keeps_newest_per_family(self):
        caches = [
            cache(1, f"{RUST}-00000001-00000001", day=1),
            cache(2, f"{RUST}-00000001-00000002", day=3),
            cache(3, f"{RUST}-00000002-00000002", day=2),
            cache(4, "v0-rust-stable-pages-Linux-x64-00000001-00000001"),
        ]
        self.assertEqual(self.ids(caches), [1, 3])
        self.assertEqual(self.ids(caches, keep=2), [1])

    def test_same_time_breaks_ties_by_id(self):
        caches = [
            cache(5, f"{RUST}-00000001-00000001"),
            cache(6, f"{RUST}-00000001-00000002"),
        ]
        self.assertEqual(self.ids(caches), [5])

    def test_refs_are_pruned_separately(self):
        pull = "refs/pull/7/merge"
        caches = [
            cache(1, f"{RUST}-00000001-00000001", day=1),
            cache(2, f"{RUST}-00000001-00000001", ref=pull, day=2),
            cache(3, f"{RUST}-00000001-00000002", ref=pull, day=3),
        ]
        self.assertEqual(self.ids(caches, open_pulls={7}), [2])
        self.assertEqual(self.ids(caches), [2, 3])

    def test_other_refs_lose_everything(self):
        caches = [cache(1, "bun-1.3.13", ref="refs/heads/topic")]
        self.assertEqual(self.ids(caches, keep=2), [1])


if __name__ == "__main__":
    unittest.main()
