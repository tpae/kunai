#!/usr/bin/env bash
# Fuzz every parser of data that can come from a stranger (docs/fuzzing.md).
#   scripts/fuzz.sh [seconds per target, 600] [target...]
#   scripts/fuzz.sh --minimize [target...]   keep a small set that reaches every edge
# Needs a nightly compiler and cargo-fuzz. New inputs go to fuzz/corpus; a
# crash is kept in fuzz/artifacts and fails the run. KUNAI_FUZZ_JOBS targets
# run side by side. KUNAI_FUZZ_LOGS keeps the logs. KUNAI_FUZZ_NEW is another
# directory for new inputs, for a run that shall not change the repository.
set -euo pipefail
cd "$(dirname "$0")/.."
MIN=; [ "${1:-}" = --minimize ] && { MIN=1; shift; set -- 0 "$@"; }
SECS=${1:-600}; shift || true
[ $# -gt 0 ] || set -- records signed heads names tree chunk_lists pieces grants keychain car git links ipns proofs render http
LOGS=${KUNAI_FUZZ_LOGS:-$(mktemp -d)}
mkdir -p "$LOGS"
cargo +nightly fuzz build >"$LOGS/build" 2>&1 || { tail -30 "$LOGS/build"; exit 1; }
BIN=$(ls -d fuzz/target/*-unknown-linux-gnu/release | head -1)
if [ -n "$MIN" ]; then
  for t in "$@"; do
    NEW=$(mktemp -d)
    # Edges count, not how often each was passed: that made it four times as
    # many. The second round brings back what a run on its own had missed.
    for how in set_cover_merge merge; do
      ASAN_OPTIONS=detect_leaks=0 "$BIN/$t" -$how=1 -use_counters=0 -max_len=1000000 -rss_limit_mb=4096 "$NEW" "fuzz/corpus/$t" >"$LOGS/min-$t" 2>&1 || { tail -5 "$LOGS/min-$t"; exit 1; }
    done
    echo "$t: $(find "fuzz/corpus/$t" -type f | wc -l) inputs, now $(find "$NEW" -type f | wc -l)"
    rm -rf "fuzz/corpus/$t"; mv "$NEW" "fuzz/corpus/$t"; chmod 755 "fuzz/corpus/$t"
  done
  exit
fi
one() {
  # A server that lives on between inputs looks like a leak; growth shows in
  # the peak all the same.
  local leaks=1; [ "$1" = http ] && leaks=0
  local new=(); [ -n "${KUNAI_FUZZ_NEW:-}" ] && { new=("$KUNAI_FUZZ_NEW/$1"); mkdir -p "${new[@]}"; }
  mkdir -p "fuzz/corpus/$1" "fuzz/artifacts/$1"
  if ASAN_OPTIONS=detect_leaks=$leaks "$BIN/$1" -max_total_time="$SECS" -timeout=10 -rss_limit_mb=2560 -max_len=8192 -print_final_stats=1 -detect_leaks=$leaks \
    -artifact_prefix="fuzz/artifacts/$1/" "${new[@]}" "fuzz/corpus/$1" >"$LOGS/$1" 2>&1; then
    echo "ok   $1: $(sed -n 's/^stat::number_of_executed_units: *//p' "$LOGS/$1") inputs in $SECS s, coverage $(grep -o 'cov: [0-9]*' "$LOGS/$1" | tail -1 | cut -c6-), peak $(sed -n 's/^stat::peak_rss_mb: *//p' "$LOGS/$1") MiB"
  else
    echo "FAIL $1"; grep -E "panicked|ERROR|SUMMARY|Test unit" -A2 "$LOGS/$1" | head -20; return 1
  fi
}
export -f one; export SECS LOGS BIN
printf '%s\n' "$@" | xargs -P "${KUNAI_FUZZ_JOBS:-$(nproc)}" -I{} bash -c 'one {}'
echo "fuzz: no crash, no hang"
