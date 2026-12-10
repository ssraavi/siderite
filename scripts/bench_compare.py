#!/usr/bin/env python3
"""Compare two Criterion result trees and flag regressions.

Each tree is a ``target/criterion`` directory written by ``cargo bench``.
Benchmarks are matched by their full id (``group/function``); only ids
present in both trees are compared. Times are Criterion's mean point
estimate in nanoseconds.

Example::

    python3 scripts/bench_compare.py \\
        ../base/target/criterion target/criterion --threshold 10
"""

import argparse
import json
import sys
from pathlib import Path

ESTIMATES = Path("new") / "estimates.json"
BENCHMARK = Path("new") / "benchmark.json"


def load(root):
    """Read every benchmark under a Criterion directory.

    Args:
        root: The ``target/criterion`` directory.

    Returns:
        A dict of full benchmark id to (mean ns, CI low ns, CI high ns).
    """
    results = {}
    for meta in Path(root).rglob(str(BENCHMARK)):
        bench_dir = meta.parent.parent
        estimates = bench_dir / ESTIMATES
        if not estimates.is_file():
            continue
        full_id = json.loads(meta.read_text())["full_id"]
        mean = json.loads(estimates.read_text())["mean"]
        interval = mean["confidence_interval"]
        results[full_id] = (
            mean["point_estimate"],
            interval["lower_bound"],
            interval["upper_bound"],
        )
    return results


def fmt_time(nanos):
    """Format nanoseconds with a readable unit.

    Args:
        nanos: Duration in nanoseconds.

    Returns:
        The duration as text, e.g. ``"1.24 µs"``.
    """
    for unit, scale in (("s", 1e9), ("ms", 1e6), ("µs", 1e3)):
        if nanos >= scale:
            return f"{nanos / scale:.2f} {unit}"
    return f"{nanos:.1f} ns"


def classify(base, new, threshold):
    """Label a change given both estimates and a percentage threshold.

    A change counts only when it exceeds the threshold and the two
    confidence intervals do not overlap.

    Args:
        base: (mean, low, high) of the baseline.
        new: (mean, low, high) of the candidate.
        threshold: Minimum change in percent to report.

    Returns:
        ``"regression"``, ``"improvement"`` or ``""``.
    """
    change = (new[0] / base[0] - 1) * 100
    if change > threshold and new[1] > base[2]:
        return "regression"
    if change < -threshold and new[2] < base[1]:
        return "improvement"
    return ""


def compare(base, new, threshold):
    """Build Markdown table rows for the ids both runs share.

    Args:
        base: Results of the baseline, from :func:`load`.
        new: Results of the candidate, from :func:`load`.
        threshold: Minimum change in percent to flag.

    Returns:
        A tuple of (table lines, number of regressions).
    """
    lines = [
        "| benchmark | baseline | candidate | change | verdict |",
        "|---|---:|---:|---:|---|",
    ]
    regressions = 0
    for full_id in sorted(base.keys() & new.keys()):
        old, cur = base[full_id], new[full_id]
        change = (cur[0] / old[0] - 1) * 100
        verdict = classify(old, cur, threshold)
        regressions += verdict == "regression"
        lines.append(
            f"| `{full_id}` | {fmt_time(old[0])} | {fmt_time(cur[0])} "
            f"| {change:+.1f}% | {verdict} |"
        )
    return lines, regressions


def main(argv=None):
    """Print the comparison and exit non-zero on regressions.

    Args:
        argv: Command-line arguments; defaults to ``sys.argv[1:]``.

    Returns:
        The process exit code.
    """
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("baseline", help="baseline target/criterion")
    parser.add_argument("candidate", help="candidate target/criterion")
    parser.add_argument(
        "--threshold",
        type=float,
        default=10.0,
        help="minimum change in percent to flag (default 10)",
    )
    args = parser.parse_args(argv)
    lines, regressions = compare(
        load(args.baseline), load(args.candidate), args.threshold
    )
    print("\n".join(lines))
    print(f"\n{regressions} regression(s) above {args.threshold}%")
    return 1 if regressions else 0


if __name__ == "__main__":
    sys.exit(main())
