#!/usr/bin/env bash
# Session 1's synthetic repository (10,000 files, ~200 MiB) through plain git:
# clone, push and fetch times, written to target/git-scale-report.json.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo test -q --release -p kunai-cli --test git -- --ignored session_1_scale_repository --nocapture 2>&1 | grep -v ' WARN '
echo "report: target/git-scale-report.json"
cat target/git-scale-report.json
