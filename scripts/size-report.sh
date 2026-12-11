#!/usr/bin/env bash
# Build the example apps standalone with the profile `siderite new`
# writes, then report their raw and stripped release sizes and the
# largest crates (with cargo-bloat installed). Arguments go to
# `scripts/size_report.py report`, e.g. `-o target/size-report.json`.
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 scripts/size_report.py report "$@"
