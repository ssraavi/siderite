#!/usr/bin/env python3
"""Measure the release binaries of the example apps (binary-size guard).

Each app is copied out of the workspace and built as a standalone
package, so it gets the release profile that ``siderite new`` writes
into a user's ``Cargo.toml`` instead of the workspace's own profile. The
report records, per app:

* ``raw``: the binary built with that profile but with symbols kept
  (``strip`` forced off, so ``cargo bloat`` can attribute code);
* ``stripped``: the same binary after stripping symbols;
* ``crates``: the largest crates in ``.text`` (``cargo bloat --crates``),
  when ``cargo-bloat`` is installed.

Usage::

    python3 scripts/size_report.py report -o target/size-report.json
    python3 scripts/size_report.py check target/size-report.json \\
        benchmarks/size-baseline.json --tolerance 5
    python3 scripts/size_report.py update target/size-report.json \\
        benchmarks/size-baseline.json

``check`` fails when a stripped size grows more than ``--tolerance``
percent above the baseline. With ``--strict`` it also fails when a size
shrank by more than the tolerance, so the baseline is lowered (with
``update``) in the change that earned it.

Exit status: 0 ok, 1 size regression or stale baseline, 2 usage or
build error.
"""

import argparse
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APPS = ("hello_world", "todo_sqlite", "blog_postgres", "todo_mongo")
DEP_TABLES = ("dependencies", "build-dependencies")


def toml_value(value):
    """Render a Python value as TOML.

    Args:
        value: A str, bool, int, list or dict (as an inline table).

    Returns:
        The TOML text of ``value``.
    """
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return str(value)
    if isinstance(value, str):
        return json.dumps(value)
    if isinstance(value, list):
        return "[" + ", ".join(toml_value(v) for v in value) + "]"
    if isinstance(value, dict):
        items = (f"{k} = {toml_value(v)}" for k, v in value.items())
        return "{ " + ", ".join(items) + " }"
    raise TypeError(f"cannot render {value!r} as TOML")


def toml_table(name, table):
    """Render one ``[name]`` table whose values are scalars or inline.

    Args:
        name: The table header.
        table: Its keys and values.

    Returns:
        The table as TOML text, ending in a blank line.
    """
    lines = [f"[{name}]"]
    lines += [f"{k} = {toml_value(v)}" for k, v in table.items()]
    return "\n".join(lines) + "\n\n"


def resolve_dep(name, spec, workspace_deps):
    """Turn a ``workspace = true`` dependency into a standalone one.

    Args:
        name: The dependency name.
        spec: Its specification in the member's manifest.
        workspace_deps: ``[workspace.dependencies]`` of the root.

    Returns:
        The dependency specification with absolute paths.
    """
    if not isinstance(spec, dict) or not spec.get("workspace"):
        resolved = spec
    else:
        base = workspace_deps[name]
        if isinstance(base, str):
            base = {"version": base}
        resolved = dict(base)
        extra = list(spec.get("features", []))
        if extra:
            features = resolved.get("features", []) + extra
            resolved["features"] = list(dict.fromkeys(features))
        for key in ("optional", "default-features"):
            if key in spec:
                resolved[key] = spec[key]
    if isinstance(resolved, dict) and "path" in resolved:
        resolved = dict(resolved)
        resolved["path"] = str((ROOT / resolved["path"]).resolve())
    return resolved


def standalone_manifest(member, root_manifest, profile):
    """The manifest of a workspace member built outside the workspace.

    Args:
        member: The member's parsed ``Cargo.toml``.
        root_manifest: The workspace's parsed ``Cargo.toml``.
        profile: ``[profile]`` tables to use, as ``siderite new`` writes.

    Returns:
        The standalone ``Cargo.toml`` text.
    """
    workspace = root_manifest["workspace"]
    shared = workspace.get("package", {})
    package = {}
    for key, value in member["package"].items():
        inherited = isinstance(value, dict) and value.get("workspace")
        package[key] = shared[key] if inherited else value
    text = toml_table("package", package)
    deps = workspace.get("dependencies", {})
    for table in DEP_TABLES:
        entries = member.get(table, {})
        if entries:
            resolved = {
                name: resolve_dep(name, spec, deps)
                for name, spec in entries.items()
            }
            text += toml_table(table, resolved)
    if member.get("features"):
        text += toml_table("features", member["features"])
    for name, table in profile.items():
        text += toml_table(f"profile.{name}", table)
    return text + "[workspace]\n"


def scaffold_profile(work):
    """The ``[profile]`` tables of a project written by ``siderite new``.

    Args:
        work: A scratch directory.

    Returns:
        The parsed profile tables (empty when the scaffold sets none).
    """
    messages = run(
        [
            "cargo",
            "build",
            "--locked",
            "--package",
            "siderite-cli",
            "--bin",
            "siderite",
            "--message-format",
            "json",
        ],
        cwd=ROOT,
        capture=True,
    )
    tool = built_binary(messages, "siderite")
    run([str(tool), "new", "sizeprobe", "--path", str(ROOT)], cwd=work)
    manifest = (work / "sizeprobe" / "Cargo.toml").read_text()
    return tomllib.loads(manifest).get("profile", {})


def fail(message):
    """Print an error and exit with status 2.

    Args:
        message: What went wrong.
    """
    print(f"error: {message}", file=sys.stderr)
    sys.exit(2)


def run(cmd, cwd, env=None, capture=False):
    """Run a command, exiting with status 2 when it fails.

    Args:
        cmd: The argument list.
        cwd: The working directory.
        env: Extra environment variables.
        capture: Return stdout instead of streaming it.

    Returns:
        The captured stdout, or ``None``.
    """
    full_env = dict(os.environ, **(env or {}))
    result = subprocess.run(
        cmd,
        cwd=cwd,
        env=full_env,
        text=True,
        stdout=subprocess.PIPE if capture else None,
    )
    if result.returncode != 0:
        fail(f"`{' '.join(cmd)}` failed ({result.returncode})")
    return result.stdout


def built_binary(messages, name):
    """The executable path in ``cargo build --message-format json`` output.

    Args:
        messages: The JSON lines cargo printed.
        name: The binary target name.

    Returns:
        The path of the binary.
    """
    for line in messages.splitlines():
        if not line.startswith("{"):
            continue
        message = json.loads(line)
        target = message.get("target", {})
        if (
            message.get("reason") == "compiler-artifact"
            and "bin" in target.get("kind", [])
            and target.get("name") == name
            and message.get("executable")
        ):
            return Path(message["executable"])
    fail(f"cargo built no binary `{name}`")


def bloat_crates(package, env, top):
    """The largest crates in ``.text``, or ``None`` without cargo-bloat.

    Args:
        package: The standalone package directory.
        env: The build environment.
        top: How many crates to list.

    Returns:
        A list of ``{"name", "size"}`` dicts, largest first.
    """
    if shutil.which("cargo-bloat") is None:
        return None
    out = run(
        [
            "cargo",
            "bloat",
            "--release",
            "--crates",
            "-n",
            str(top),
            "--message-format",
            "json",
        ],
        cwd=package,
        env=env,
        capture=True,
    )
    data = json.loads(out.strip().splitlines()[-1])
    return [{"name": c["name"], "size": c["size"]} for c in data["crates"]]


def measure(app, work, root_manifest, profile, args):
    """Build one example app standalone and measure it.

    Args:
        app: The example directory name.
        work: A scratch directory.
        root_manifest: The workspace's parsed ``Cargo.toml``.
        profile: The scaffold's profile tables.
        args: Parsed command line (``target_dir``, ``top``).

    Returns:
        The app's entry of the report.
    """
    package = work / app
    shutil.copytree(ROOT / "examples" / app, package)
    member = tomllib.loads((package / "Cargo.toml").read_text())
    manifest = standalone_manifest(member, root_manifest, profile)
    (package / "Cargo.toml").write_text(manifest)
    shutil.copy(ROOT / "Cargo.lock", package / "Cargo.lock")
    env = {
        "CARGO_TARGET_DIR": str(Path(args.target_dir).resolve()),
        "CARGO_PROFILE_RELEASE_STRIP": "none",
        "CARGO_PROFILE_RELEASE_DEBUG": "0",
    }
    messages = run(
        ["cargo", "build", "--release", "--message-format", "json"],
        cwd=package,
        env=env,
        capture=True,
    )
    binary = built_binary(messages, member["package"]["name"])
    stripped = work / f"{app}.stripped"
    shutil.copy(binary, stripped)
    flags = ["-S", "-x"] if platform.system() == "Darwin" else ["--strip-all"]
    run(["strip", *flags, str(stripped)], cwd=work)
    entry = {
        "raw": binary.stat().st_size,
        "stripped": stripped.stat().st_size,
    }
    crates = bloat_crates(package, env, args.top)
    if crates is not None:
        entry["crates"] = crates
    return entry


def report(args):
    """Build every app and write the report.

    Args:
        args: Parsed command line (``apps``, ``output``, ``target_dir``,
            ``top``).

    Returns:
        The exit status.
    """
    root_manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
    with tempfile.TemporaryDirectory(prefix="siderite-size-") as tmp:
        work = Path(tmp)
        probe = work / "probe"
        probe.mkdir()
        profile = scaffold_profile(probe)
        apps = {
            app: measure(app, work, root_manifest, profile, args)
            for app in args.apps
        }
    result = {
        "target": f"{platform.machine()}-{platform.system().lower()}",
        "profile": profile,
        "apps": apps,
    }
    text = json.dumps(result, indent=2) + "\n"
    if args.output:
        Path(args.output).write_text(text)
    print(render(result))
    return 0


def mib(size):
    """Format a byte count in MiB.

    Args:
        size: Bytes.

    Returns:
        The size as text, e.g. ``"12.61 MiB"``.
    """
    return f"{size / (1 << 20):.2f} MiB"


def render(result):
    """A text table of a report.

    Args:
        result: The report.

    Returns:
        The table, one app per line, then each app's largest crates.
    """
    lines = [f"{'app':<16}{'raw':>14}{'stripped':>14}"]
    for app, entry in result["apps"].items():
        raw, stripped = mib(entry["raw"]), mib(entry["stripped"])
        lines.append(f"{app:<16}{raw:>14}{stripped:>14}")
    for app, entry in result["apps"].items():
        if entry.get("crates"):
            lines.append(f"\n{app}: largest crates in .text")
            lines += [
                f"  {c['name']:<28}{mib(c['size']):>12}"
                for c in entry["crates"]
            ]
    return "\n".join(lines)


def compare(current, baseline, tolerance):
    """Size changes beyond ``tolerance`` percent.

    Args:
        current: The new report.
        baseline: The committed baseline.
        tolerance: Allowed change in percent.

    Returns:
        ``(grown, shrunk)``: lists of message strings.
    """
    grown, shrunk = [], []
    for app, base in baseline["apps"].items():
        entry = current["apps"].get(app)
        if entry is None:
            grown.append(f"{app}: missing from the report")
            continue
        old, new = base["stripped"], entry["stripped"]
        change = (new - old) * 100 / old
        message = f"{app}: {mib(old)} -> {mib(new)} ({change:+.1f}%)"
        if change > tolerance:
            grown.append(message)
        elif change < -tolerance:
            shrunk.append(message)
    return grown, shrunk


def check(args):
    """Compare a report with the baseline.

    Args:
        args: Parsed command line (``report``, ``baseline``,
            ``tolerance``, ``strict``).

    Returns:
        The exit status.
    """
    current = json.loads(Path(args.report).read_text())
    baseline = json.loads(Path(args.baseline).read_text())
    if current.get("target") != baseline.get("target"):
        print(
            f"error: report target {current.get('target')} differs from "
            f"baseline target {baseline.get('target')}",
            file=sys.stderr,
        )
        return 2
    grown, shrunk = compare(current, baseline, args.tolerance)
    for message in grown:
        print(f"size regression: {message}")
    for message in shrunk:
        print(f"smaller than baseline: {message}")
    if shrunk and args.strict:
        print(
            "lower the baseline: python3 scripts/size_report.py update "
            f"{args.report} {args.baseline}"
        )
    if grown or (shrunk and args.strict):
        return 1
    print(f"binary sizes within {args.tolerance}% of the baseline")
    return 0


def update(args):
    """Write a report's sizes as the new baseline.

    Args:
        args: Parsed command line (``report``, ``baseline``).

    Returns:
        The exit status.
    """
    current = json.loads(Path(args.report).read_text())
    baseline = {
        "_comment": (
            "Stripped release sizes of the example apps, built standalone "
            "with the profile `siderite new` writes. Regenerate with "
            "scripts/size-report.sh, then scripts/size_report.py update."
        ),
        "target": current["target"],
        "profile": current["profile"],
        "apps": {
            app: {"raw": e["raw"], "stripped": e["stripped"]}
            for app, e in current["apps"].items()
        },
    }
    Path(args.baseline).write_text(json.dumps(baseline, indent=2) + "\n")
    return 0


def parse_args(argv):
    """Parse the command line.

    Args:
        argv: Arguments without the program name.

    Returns:
        The parsed namespace.
    """
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    rep = sub.add_parser("report", help="build the apps and measure them")
    rep.add_argument("-o", "--output", help="write the JSON report here")
    rep.add_argument("--apps", nargs="+", default=list(APPS))
    rep.add_argument(
        "--target-dir",
        default=str(ROOT / "target" / "size-report"),
    )
    rep.add_argument("--top", type=int, default=15, help="crates listed")
    rep.set_defaults(func=report)
    chk = sub.add_parser("check", help="compare a report with a baseline")
    chk.add_argument("report")
    chk.add_argument("baseline")
    chk.add_argument("--tolerance", type=float, default=5.0)
    chk.add_argument("--strict", action="store_true")
    chk.set_defaults(func=check)
    upd = sub.add_parser("update", help="write a report as the baseline")
    upd.add_argument("report")
    upd.add_argument("baseline")
    upd.set_defaults(func=update)
    return parser.parse_args(argv)


def main(argv=None):
    """Entry point.

    Args:
        argv: Arguments without the program name (default ``sys.argv``).

    Returns:
        The exit status.
    """
    args = parse_args(sys.argv[1:] if argv is None else argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
