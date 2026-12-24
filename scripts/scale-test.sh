#!/usr/bin/env bash
# Milestone D scale test: a 10,000-file, ~200 MiB repository with 20 more
# versions, on a release build against offline Kubo. Writes the timings and
# disk use to target/scale-report.json. Needs Docker for Kubo; without it,
# set KUNAI_SCALE_NO_KUBO=1 to run against the block store alone.
set -euo pipefail
cd "$(dirname "$0")/.."
if [ -z "${KUNAI_SCALE_NO_KUBO:-}" ]; then
  scripts/kubo-offline.sh start
  trap 'scripts/kubo-offline.sh stop >/dev/null 2>&1 || true' EXIT
  export KUNAI_TEST_KUBO=http://127.0.0.1:${KUNAI_KUBO_RPC_PORT:-5001} KUNAI_TEST_GATEWAY=http://127.0.0.1:${KUNAI_KUBO_GW_PORT:-8088}
fi
cargo build --release -q -p kunai-cli -p kunai-server
cargo test --release -q -p kunai-server --test scale -- --ignored --nocapture --test-threads 1 2>&1 \
  | tee target/scale-test.log
echo "report: target/scale-report.json"
