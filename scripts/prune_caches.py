#!/usr/bin/env python3
"""Delete old GitHub Actions caches, keeping the newest few per family.

A family is a cache key without its trailing hash segments, so
``v0-rust-stable-coverage-Linux-x64-0a1b2c3d-4e5f6a7b`` and the same key
with new toolchain or lockfile hashes belong together. Per ref:

* the default branch and open pull requests keep the newest ``--keep``
  caches of each family;
* closed pull requests and any other ref keep nothing.

Runs in GitHub Actions (``.github/workflows/cache-prune.yml`` and the
``prune-caches`` job in ``ci.yml``). Needs ``GITHUB_TOKEN`` with
``actions: write``, and ``pull-requests: read`` unless ``--ref`` names a
branch. Usage:

    python3 scripts/prune_caches.py --keep 1
    python3 scripts/prune_caches.py --keep 1 --ref refs/heads/master
    python3 scripts/prune_caches.py --keep 2 --dry-run

Exit status: 0 ok, 1 a request failed, 2 usage or environment error.
"""

import argparse
import dataclasses
import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request

PAGE_SIZE = 100
HASH_SEGMENT = re.compile(r"[0-9a-f]{8,}")
PULL_REF = re.compile(r"refs/pull/(\d+)/(?:merge|head)")
USER_AGENT = "siderite-cache-prune"


@dataclasses.dataclass(frozen=True)
class Cache:
    """One Actions cache entry.

    Attributes:
        id: The cache id used to delete it.
        key: The full cache key.
        ref: The git ref the cache belongs to.
        created_at: ISO 8601 creation time; sorts chronologically.
        size: Size in bytes.
    """

    id: int
    key: str
    ref: str
    created_at: str
    size: int

    @classmethod
    def from_api(cls, item):
        """Build a Cache from one ``actions_caches`` item.

        Args:
            item: The decoded JSON object from the REST API.

        Returns:
            The Cache.
        """
        return cls(
            id=item["id"],
            key=item["key"],
            ref=item["ref"],
            created_at=item["created_at"],
            size=item.get("size_in_bytes", 0),
        )


def family(key):
    """Strip trailing hash segments from a cache key.

    Args:
        key: A cache key such as ``v0-rust-stable-Linux-x64-0a1b2c3d``.

    Returns:
        The key without its trailing hex segments of 8 or more characters.
    """
    parts = key.split("-")
    while len(parts) > 1 and HASH_SEGMENT.fullmatch(parts[-1]):
        parts.pop()
    return "-".join(parts)


def keeps_caches(ref, default_ref, open_pulls):
    """Tell whether a ref keeps its newest caches or loses them all.

    Args:
        ref: The cache's git ref.
        default_ref: The default branch, e.g. ``refs/heads/master``.
        open_pulls: Numbers of the open pull requests.

    Returns:
        True for the default branch and open pull requests.
    """
    if ref == default_ref:
        return True
    match = PULL_REF.fullmatch(ref)
    return bool(match) and int(match.group(1)) in open_pulls


def plan_deletions(caches, keep, default_ref, open_pulls):
    """Choose the caches to delete.

    Args:
        caches: Every Cache in scope.
        keep: How many caches of each family a kept ref retains.
        default_ref: The default branch, e.g. ``refs/heads/master``.
        open_pulls: Numbers of the open pull requests.

    Returns:
        The Caches to delete, oldest first.
    """
    groups = {}
    for cache in caches:
        groups.setdefault((cache.ref, family(cache.key)), []).append(cache)
    doomed = []
    for (ref, _), members in groups.items():
        members.sort(key=lambda c: (c.created_at, c.id), reverse=True)
        retain = keep if keeps_caches(ref, default_ref, open_pulls) else 0
        doomed.extend(members[retain:])
    return sorted(doomed, key=lambda c: (c.created_at, c.id))


class GitHub:
    """A minimal client for the GitHub REST API.

    Args:
        token: A token with access to the repository.
        repository: ``owner/name``.
        api_url: The REST API root.
    """

    def __init__(self, token, repository, api_url):
        self._base = f"{api_url.rstrip('/')}/repos/{repository}"
        self._headers = {
            "Accept": "application/vnd.github+json",
            "Authorization": f"Bearer {token}",
            "User-Agent": USER_AGENT,
            "X-GitHub-Api-Version": "2022-11-28",
        }

    def _request(self, method, path, query=None):
        """Send one request.

        Args:
            method: The HTTP method.
            path: The path below the repository, starting with ``/``.
            query: Optional query parameters.

        Returns:
            The decoded JSON body, or None when it is empty.

        Raises:
            urllib.error.HTTPError: The API answered with an error.
        """
        url = self._base + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        request = urllib.request.Request(
            url, method=method, headers=self._headers
        )
        with urllib.request.urlopen(request, timeout=30) as response:
            body = response.read()
        return json.loads(body) if body else None

    def _pages(self, path, field, query):
        """Collect every item of a paginated listing.

        Args:
            path: The listing path below the repository.
            field: The response field holding the items, or None when
                the body is the list itself.
            query: Query parameters besides the paging ones.

        Returns:
            All items, in API order.
        """
        items = []
        page = 1
        while True:
            body = self._request(
                "GET", path, {**query, "per_page": PAGE_SIZE, "page": page}
            )
            batch = body[field] if field else body
            items.extend(batch)
            if len(batch) < PAGE_SIZE:
                return items
            page += 1

    def default_ref(self):
        """Look up the default branch.

        Returns:
            The default branch as a full ref, e.g. ``refs/heads/master``.
        """
        branch = self._request("GET", "")["default_branch"]
        return f"refs/heads/{branch}"

    def caches(self, ref=None):
        """List the repository's caches.

        Args:
            ref: Only caches of this ref, when given.

        Returns:
            The Caches.
        """
        query = {"ref": ref} if ref else {}
        items = self._pages("/actions/caches", "actions_caches", query)
        return [Cache.from_api(item) for item in items]

    def open_pulls(self):
        """List the open pull requests.

        Returns:
            Their numbers.
        """
        items = self._pages("/pulls", None, {"state": "open"})
        return frozenset(item["number"] for item in items)

    def delete_cache(self, cache_id):
        """Delete one cache; a cache that is already gone is fine.

        Args:
            cache_id: The cache id.

        Raises:
            urllib.error.HTTPError: The API refused for another reason.
        """
        try:
            self._request("DELETE", f"/actions/caches/{cache_id}")
        except urllib.error.HTTPError as error:
            if error.code != 404:
                raise


def parse_args(argv):
    """Parse the command line.

    Args:
        argv: Arguments after the program name.

    Returns:
        The parsed namespace.
    """
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument(
        "--keep",
        type=int,
        default=1,
        help="caches to keep per family on kept refs (default 1)",
    )
    parser.add_argument("--ref", help="only prune caches of this ref")
    parser.add_argument(
        "--dry-run", action="store_true", help="list, do not delete"
    )
    args = parser.parse_args(argv)
    if args.keep < 1:
        parser.error("--keep must be at least 1")
    return args


def main(argv):
    """Prune the caches.

    Args:
        argv: Arguments after the program name.

    Returns:
        The exit status.
    """
    args = parse_args(argv)
    token = os.environ.get("GITHUB_TOKEN")
    repository = os.environ.get("GITHUB_REPOSITORY")
    if not token or not repository:
        print(
            "GITHUB_TOKEN and GITHUB_REPOSITORY are required", file=sys.stderr
        )
        return 2
    api = GitHub(
        token,
        repository,
        os.environ.get("GITHUB_API_URL", "https://api.github.com"),
    )
    try:
        default_ref = api.default_ref()
        caches = api.caches(args.ref)
        needs_pulls = args.ref is None or PULL_REF.fullmatch(args.ref)
        open_pulls = api.open_pulls() if needs_pulls else frozenset()
        doomed = plan_deletions(caches, args.keep, default_ref, open_pulls)
        verb = "Would delete" if args.dry_run else "Deleting"
        for cache in doomed:
            print(f"{verb} {cache.ref} {cache.key} ({cache.size} bytes)")
            if not args.dry_run:
                api.delete_cache(cache.id)
    except urllib.error.URLError as error:
        print(f"GitHub API request failed: {error}", file=sys.stderr)
        return 1
    freed = sum(cache.size for cache in doomed)
    print(f"{len(doomed)} of {len(caches)} caches, {freed} bytes.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
