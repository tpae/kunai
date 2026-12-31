#!/usr/bin/env bash
# Milestone gates. Each gate must pass before work on the next milestone
# starts. Usage: scripts/verify.sh lint|deps|debug|release|web|fuzz|1|2|3|4|5|6|7|fixes|i2m0|i2b|i2c|s2|s3|s4|s5|s6|s7|s8|s9|s10|s11|s12|s13|s14|s15|s16|s17|s18|all
# Requires Docker (offline Kubo), the wasm32 target, wasm-bindgen-cli, Node
# with Playwright, and the Python venv for the reference vectors
# (KUNAI_VECTOR_PYTHON, see crates/kunai-core/vectors/gen_vectors.py).
# KUNAI_KUBO_CONTAINER, KUNAI_KUBO_RPC_PORT and KUNAI_KUBO_GW_PORT move the
# offline Kubo, for a machine where the default ports are taken.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
step() { echo; echo "=== $*"; }

# cargo test, which must run something. cargo passes when a filter matches no
# test, so a test that is renamed or removed would leave its gate green. Here
# every filter after `--` must match a test that ran and passed; without
# filters at least one must have.
#   t <cargo test arguments> [-- <filter>...]
t() {
  local log=$TMP/cargo-test f n a args=() filters=()
  while [ $# -gt 0 ] && [ "$1" != -- ]; do args+=("$1"); shift; done
  [ $# -eq 0 ] || shift
  filters=("$@")
  # ${x[@]+...}: an empty array is an unset variable to the bash of macOS.
  if ! cargo test "${args[@]}" -- ${filters[@]+"${filters[@]}"} > "$log" 2>&1; then cat "$log"; return 1; fi
  # "test name ... ok"; a test that prints to stdout itself may split the line.
  sed -nE 's/^test (.*[^ ]) +\.\.\. ok$/\1/p' "$log" > "$log.ran"
  for f in ${filters[@]+"${filters[@]}"}; do
    grep -qF -- "$f" "$log.ran" || { echo "FAIL no test that ran matches \"$f\": cargo test ${args[*]} -- ${filters[*]}" >&2; return 1; }
  done
  n=$(wc -l < "$log.ran")
  [ "$n" -gt 0 ] || { echo "FAIL no test ran: cargo test ${args[*]}" >&2; return 1; }
  echo "ok   $n tests: cargo test ${args[*]}${filters:+ -- ${filters[*]}}"
}

# The same with offline Kubo, which the tests find through these variables.
# (scripts/kubo-offline.sh must be running.)
k() {
  KUNAI_TEST_KUBO=http://127.0.0.1:${KUNAI_KUBO_RPC_PORT:-5001} KUNAI_TEST_GATEWAY=http://127.0.0.1:${KUNAI_KUBO_GW_PORT:-8088} t "$@"
}

# Session 9: what CI runs first (.github/workflows/ci.yml).
lint() {
  step "Formatting, and clippy with warnings as errors"
  cargo fmt --all -- --check
  cargo fmt --manifest-path fuzz/Cargo.toml -- --check
  cargo clippy --quiet --workspace --all-targets --all-features -- -D warnings
  for f in scripts/*.sh; do bash -n "$f"; done
  echo "ok   formatted, no warnings"
}
deps() {
  step "Dependencies: advisories, licences, sources (docs/dependencies.md)"
  command -v cargo-audit >/dev/null && command -v cargo-deny >/dev/null || cargo install --quiet --locked cargo-audit cargo-deny
  cargo audit --quiet
  cargo deny --log-level error check
}
debug() {
  step "Every test of every crate, in debug"
  t --workspace
}
release() {
  step "Every test of every crate, in release (tests of the kill points are ignored, by name)"
  t --release --workspace
  grep -E "^test .* ignored" "$TMP/cargo-test"
}
web() {
  step "The WebAssembly modules build, and are the bytes that are committed"
  assets_reproducible
  step "The reference vectors under wasm32"
  t -p kunai-core --target wasm32-unknown-unknown --test vectors
}

m1() {
  step "M1: reference vectors regenerate identically from the Python reference"
  PY=${KUNAI_VECTOR_PYTHON:-python3}
  "$PY" -I crates/kunai-core/vectors/gen_vectors.py > "$TMP/v2.json"
  diff -q "$TMP/v2.json" crates/kunai-core/vectors/v2.json
  "$PY" -I crates/kunai-core/vectors/check_v4.py
  "$PY" -I crates/kunai-core/vectors/gen_schema4.py | diff -q - crates/kunai-core/vectors/schema4.json
  step "M1: kunai-core tests (native)"
  t -p kunai-core
  step "M1: kunai-core vectors under wasm32 (Node)"
  t -p kunai-core --target wasm32-unknown-unknown --test vectors
  step "M1: CID parity, IPNS acceptance, and a pin published to and read from offline Kubo with no kunai server"
  scripts/no-server-test.sh
}

m2() {
  step "M2: the IPNS measurement tool reports injected faults exactly (the real measurement is for a public server)"
  scripts/ipns-measure-test.sh
}

m3() {
  step "M3: server and CLI tests without Kubo"
  t -p kunai-server
  t -p kunai-cli --lib --bins
  step "M3: server tests against offline Kubo"
  scripts/kubo-offline.sh start
  k -p kunai-server
  scripts/kubo-offline.sh stop
  step "M3: real binaries end to end, including recovery"
  scripts/server-kubo-test.sh
}

# Rebuild the generated browser assets and require identical bytes, so what
# is committed is what the source produces.
assets_reproducible() {
  local files=(crates/kunai-server/static/kunai_wasm.js crates/kunai-server/static/kunai_wasm_bg.wasm
    crates/kunai-server/static/kunai_render_wasm.js crates/kunai-server/static/kunai_render_wasm_bg.wasm
    crates/kunai-server/static/kunai_pick_wasm.js crates/kunai-server/static/kunai_pick_wasm_bg.wasm)
  sha256sum "${files[@]}" > "$TMP/assets.before"
  scripts/build-web.sh >/dev/null
  sha256sum "${files[@]}" > "$TMP/assets.after"
  diff "$TMP/assets.before" "$TMP/assets.after"
}

m4() {
  step "M4: committed browser assets are reproducible from source"
  assets_reproducible
  step "M4: kunai-core vectors under wasm32 (same bytes as native)"
  t -p kunai-core --target wasm32-unknown-unknown --test vectors
  step "M4: keychain endpoint tests"
  t -p kunai-core -- keychain
  t -p kunai-server --test e2e -- keychain_endpoints
  step "M4: browser: publish from the page, passkey create and restore (headless Chromium)"
  scripts/browser-test.sh tests/browser/m4-passkey.cjs
}

m5() {
  step "M5: rendering: Markdown, sanitizing, highlighting"
  t -p kunai-render
  cargo build -q -p kunai-render-wasm --target wasm32-unknown-unknown --profile wasm
  step "M5: committed browser assets are reproducible from source"
  assets_reproducible
  step "M5: server: the pin page that names nothing, cache headers, assets"
  t -p kunai-server --test e2e -- pin_pages
  step "M5: browser: editor, pin page, verified panel, versions with diff, your pins (headless Chromium)"
  scripts/browser-test.sh tests/browser/m5-web.cjs
}

m6() {
  step "M6: secret patterns, seed text format (native)"
  t -p kunai-core --lib -- scan seed_text
  step "M6: the same scanner results under wasm32 (the browser scans with this build)"
  t -p kunai-core --target wasm32-unknown-unknown --test vectors -- secret_scan
  step "M6: scanner false positives on real code"
  scripts/scan-corpus.sh
  step "M6: committed browser assets are reproducible from source"
  assets_reproducible
  step "M6: CLI: a publish warns about secrets and a share link that reaches one is refused; links turned off; no token in logs or files; key file formats"
  scripts/share-links-test.sh
  step "M6: browser: share links: make, open, list, turn off; secret warnings (headless Chromium)"
  scripts/browser-test.sh tests/browser/m6-links.cjs
}

m7() {
  step "M7: hardening: rate limits before parsing, IPv6 by /64, trusted client-IP header, a token on any route is never cached,"
  step "    slow clients cut off, connection cap, denylist on every path, Cloudflare purges, backup and restore"
  t -p kunai-server --test e2e -- invalid_writes client_address keys_on_any_route slow_clients connections_over \
    cloudflare_purges denylist_covers backup_and_restore
  step "M7: the whole server suite against offline Kubo (IPNS puts now run outside the write lock)"
  scripts/kubo-offline.sh start
  k -p kunai-server
  scripts/kubo-offline.sh stop
  step "M7: Docker image (set KUNAI_BUILD_CA behind a TLS-intercepting proxy)"
  scripts/docker-build.sh >/dev/null
  step "M7: self-host stack with Docker Compose: exposure, non-root, restart, backup and restore, logs"
  scripts/compose-test.sh
}

# Review fixes after milestone 7 (docs/history/reports/iteration-1.md, "Review fixes"). Each test
# below failed on the code before its fix.
fixes() {
  step "Fixes: must 1, shared blocks: reference counts, deny, codecs in Kubo, direct pins, reindex, backup; two pins share none"
  scripts/kubo-offline.sh start
  k -p kunai-server --test e2e -- \
    the_same_text_in_two_pins copied_ciphertext repeated_text same_bytes deny_spares shared_blocks_survive \
    reindex_rebuilds
  scripts/kubo-offline.sh stop
  step "Fixes: an index, a backup or a record made by a protocol 1 kunai is refused by name and left as it was"
  t -p kunai-server --test e2e -- an_index_made_by_an_older_kunai a_backup_that_cannot_be_read protocol_1_records
  t -p kunai-core --test vectors -- protocol_1_is_refused
  step "Fixes: must 2, only canonical URLs with no query string are publicly cacheable"
  t -p kunai-server --test e2e -- only_canonical_urls
  step "Fixes: must 3, IPNS republishing: bounded concurrency, per-put timeout, stalest first, cycle time in /healthz"
  t -p kunai-server --test e2e -- republishing_is_bounded
  step "Fixes: should 1, byte budgets per address and per pin, disk high-water mark for new pins"
  t -p kunai-server --test e2e -- byte_budgets
  step "Fixes: should 2, a write lock per pin and per block; Kubo timeouts on the write path; queued Kubo unpins"
  t -p kunai-server --test e2e -- writes_to_one_pin
  step "Fixes: should 3 and 4, rollback detection in the CLI; paged version lists"
  t -p kunai-server --test e2e -- the_cli_refuses pin_history_is_paged
  step "Fixes: should 5, a record over the size cap: a clear error from the builders and the server"
  t -p kunai-core --test vectors -- size_caps
  t -p kunai-server --test e2e -- an_oversized_head_record
  step "Fixes: should 6, a removed latest version points to the newest that remains"
  t -p kunai-server --test e2e -- a_removed_latest_version
  step "Fixes: should 7, unpin commands are bound to the instance origin"
  t -p kunai-core --test vectors -- instance_origins_are_canonical
  t -p kunai-server --test e2e -- an_unpin_signed_for_another_origin
  step "Fixes: browser: rollback refused, freshness note, shown version verified first, history walked on demand, removed latest version (headless Chromium)"
  scripts/browser-test.sh tests/browser/fixes.cjs
}

# Iteration 2, milestone 0: rollback detection. Both tests failed on the code before the fix.
i2m0() {
  step "I2 M0: the CLI records the sequences it publishes; --accept-rollback after a restore; the whole recovery path"
  scripts/rollback-test.sh
  t -p kunai-server --test e2e -- the_cli_refuses
  step "I2 M0: the browser records the sequences it publishes and asks before accepting a rollback (headless Chromium)"
  scripts/browser-test.sh tests/browser/rollback.cjs tests/browser/fixes.cjs
}

# Iteration 2, milestone B: staged uploads, held counts, GC, plans and accounts.
i2b() {
  step "I2 B: staged uploads, tree checks, held counts that follow links, unpin and GC, plans, claims, deny/reindex/backup with trees"
  step "    (against offline Kubo: records and roots pinned, removal of unused blocks)"
  t -p kunai-server --lib -- plans
  scripts/kubo-offline.sh start
  k -p kunai-server --test repos -- \
    versions_cost the_same_files_in_two_pins plans_limits staging_rules names_are_never_stored reindex_backup
  scripts/kubo-offline.sh stop
  step "I2 B: browser: plan and usage on /me (headless Chromium)"
  scripts/browser-test.sh tests/browser/m5-web.cjs
}

# Iteration 2, milestone C: serving paths, the CLI on directories, the repository browser.
i2c() {
  step "I2 C: link paths (native and wasm32)"
  t -p kunai-core --test vectors -- link_forms
  t -p kunai-core --target wasm32-unknown-unknown --test vectors -- link_forms
  step "I2 C: paths under a share link: listings, JSON, bundles, content types, ranges, no-store; nothing at the pin's own address"
  t -p kunai-server --test repos -- serving_repository_paths
  step "I2 C: CLI on directories: .git and .gitignore, updates that send only the change, get -o, history and diff per path,"
  step "    secret scanning of every text file, resume"
  t -p kunai-server --test repos -- cli_publishes_directories
  step "I2 C: committed browser assets are reproducible from source"
  assets_reproducible
  step "I2 C: browser: repository browser, verified paths, the owner's repositories decrypted in the browser (headless Chromium)"
  scripts/browser-test.sh tests/browser/m7-repo.cjs
}

# Iteration 2, session 2: the plan bypass, and the git bridge.
s2() {
  step "S2 0: claims and unclaims are checked against the plan they move the pin to"
  t -p kunai-server --test repos -- unclaim_cannot_park claims_check_the_receiving unpublished_claims plans_limits_and_downgrade
  step "S2 A+B: git clone, fetch and push against a real server: objects equal to git's, the owner's seed, share links until they are turned off,"
  step "    removed versions as shallow history, corrupted blocks, refused pushes, pacing and retry, recorded requests,"
  step "    and identical clones from the instance and from offline Kubo's gateway"
  scripts/kubo-offline.sh start
  k -p kunai-cli --test git
  scripts/kubo-offline.sh stop
  step "S2 B: browser: a pin published in the browser, cloned and pushed to with git (headless Chromium)"
  scripts/browser-test.sh tests/browser/s2-git.cjs
}

# Iteration 2, session 3: bulk transfer. (Benchmarks: scripts/bench.sh.)
s3() {
  step "S3 0: a pin made by a git push opens for its owner only, pushes after a removed latest version, Retry-After"
  t -p kunai-cli --test git -- a_new_pin_from_git_push push_after clients_honour a_long_push
  step "S3: secret scanning by literals finds what every pattern on every line finds"
  t -p kunai-core -- scan car
  step "S3 B+C: one-stream fetch (instance and offline Kubo's gateway), staging from a stream, batch publish"
  scripts/kubo-offline.sh start
  k -p kunai-server --test transfer
  k -p kunai-cli --test git -- \
    by_stream one_batch identical corrupted
  step "S3 D: deletions left to the background survive a killed server"
  k -p kunai-server --test repos -- pending_deletes
  scripts/kubo-offline.sh stop
}

# Session 4: Kubo off the request path, collections, constant staging cost,
# secrets in pushes.
s4() {
  step "S4 1+2: writes answer with Kubo down, paused and slow; a kill at every step; Kubo holds no content"
  step "    a foreign collection is repaired; a denied block leaves Kubo"
  scripts/kubo-offline.sh start
  k -p kunai-server --test kubo_queue
  t -p kunai-server --lib
  scripts/kubo-offline.sh stop
  step "S4 1: the same with a real Kubo container stopped, paused and started again"
  scripts/kubo-away.sh
  step "S4: a staging request costs the same whatever is staged"
  t --release -p kunai-server --test staging
  step "S4: a push is scanned for secrets, and what it finds stops a share link"
  t -p kunai-cli --test git -- a_secret
}

# Session 5: the web app.
s5() {
  step "S5 0: the documented install command gives kunai and git-remote-kunai"
  scripts/install-test.sh
  step "S5 0: /healthz is 200 with only Kubo down, 503 when the index takes no writes"
  t -p kunai-server --test e2e -- healthz_is
  step "S5 A-D, F: what a folder leaves out; every browser test: each screen in both themes and at phone width, keyboard-only use, folders, memory"
  t -p kunai-core --features pick -- pick
  t -p kunai-wasm -- folder
  scripts/browser-test.sh
  step "S5 E: official pins: the file is checked; published by script, badged only by configuration"
  t -p kunai-server --lib -- official
  scripts/official-test.sh
}

# Session 6: every pin encrypted with a key per path, and share links.
s6() {
  step "S6: a key for a path opens that path and nothing else; grants and derivations as the reference has them"
  t -p kunai-core --test repo -- a_subtree_key_opens a_subtree_is_proved an_access_finds unchanged_files
  t -p kunai-core --test vectors -- rule_node_keys rule_sealing rule_grants
  step "S6: share links on the server (always without Kubo): what a link opens, ends, limits, the owner's list, a kill at every step,"
  step "    nothing secret stored or logged, the token never leaves the machine"
  t -p kunai-server --test links
  step "S6: the CLI: share, links, unshare, publish --share, secrets asked about, what a folder leaves out"
  t -p kunai-cli --test cli
  step "S6: git: clone by share link until it is turned off, read-only, no token printed or sent, secrets in a push"
  t -p kunai-cli --test git -- share_link token secret
  step "S6: with offline Kubo: git by share link, and a repository read through one"
  scripts/kubo-offline.sh start
  k -p kunai-cli --test git -- share_link token secret
  k -p kunai-server --test repos -- serving_repository_paths
  scripts/kubo-offline.sh stop
  step "S6: real binaries next to offline Kubo: secrets, links, no token in the server's log or files"
  scripts/share-links-test.sh
}

# Session 7: re-keying and the account pin.
s7() {
  step "S7 0: re-keying: an old key opens nothing new, links end, siblings keep their blocks, a kill at each step"
  t -p kunai-core -- rekey
  t -p kunai-cli -- rekey
  t -p kunai-server --test links -- rekey
  step "S7 A-C: the account pin: found from the seed, two devices, a removed pin stays removed, only the profile can be shared,"
  step "    a broken or missing list, the CLI keeps it in step"
  t -p kunai-core --test account
  t -p kunai-cli --test account
  step "S7: browser: two devices, a rebuild; links that were saved, a long list, the filter (headless Chromium)"
  scripts/browser-test.sh tests/browser/s7-account.cjs tests/browser/s7-panel.cjs
  step "S7 E: 10,000 pins: every target"
  scripts/many-pins.sh
}

# Session 8: one block store.
s8() {
  step "S8 A: blocks by hash as an IPFS gateway serves them, removed from the store before the purge, a check of the public address"
  t -p kunai-server --test gateway
  step "S8 A: the server and CLI suites with their blocks in an S3 store (MinIO)"
  scripts/minio.sh start
  s3store -p kunai-server
  s3store -p kunai-cli
  step "S8 A: IPFS's gateway conformance tests, against the server and against the store's own address"
  (eval "$(scripts/minio.sh env)"; scripts/gateway-conformance.sh)
  scripts/minio.sh stop
  step "S8 B: a stock Kubo told only a pin's name fetches every block from the block address; kunai's Kubo sends and keeps none"
  scripts/stranger.sh
  step "S8 C: the CLI and git read blocks from the block address, ranges read only their blocks, a wrong block is refused, large files behind a link"
  t -p kunai-cli --lib --test direct
  step "S8 C: browser: blocks from another origin, six at a time; a wrong block; files too large for a page"
  scripts/browser-test.sh tests/browser/s8-blocks.cjs
  step "S8 D: a file of 192 MiB is never held whole by publish, get, update, rekey, git push or clone; a killed upload goes on; 64 GiB"
  t -p kunai-cli --test big
  step "S8 E: sizes over the plan are refused before the bytes, and as they arrive; the example plans; memory shared by uploads"
  t -p kunai-server --lib --test transfer
  step "S8 F: 1 GiB through MinIO: upload, cut and resumed; what the server sends, holds and keeps; ranges; a removed pin is not served"
  scripts/big-load.sh 1 s3 > /dev/null
}
# Session 9: production hardening.
s9() {
  step "S9 0: the memory of a child is its own; a wait for a rate limit is announced and ends; purges survive a CDN that is away;"
  step "    /healthz tells the public two things; the server's kill points are not in a release"
  t -p kunai-cli --test big -- the_measurement
  t -p kunai-cli --test waiting
  t -p kunai-server --test operator
  step "S9 B: hostile clients, records, blocks and links; the fuzz corpus on the stable compiler"
  t -p kunai-core --test hostile
  t -p kunai-server --test hostile
  t -p kunai-cli --test hostile
  corpus
  step "S9 C: limits for pins without an account, the lifetime, accounts required, reports, removal, blocking, and nothing readable"
  t -p kunai-server --test abuse
  scripts/browser-test.sh tests/browser/s9-abuse.cjs
  step "S9 D: old layouts migrated, backup and restore, fsck, a clean stop; with local blocks and with blocks in S3"
  t -p kunai-server --test data
  scripts/minio.sh start
  s3store -p kunai-server --test data
  scripts/minio.sh stop
  step "S9 E: an unpin waits for its own blocks; a long history is read ahead; what the editor costs before any pin; a page left while it writes"
  t -p kunai-server --test repos -- an_unpin_waits unpins_at_once
  t -p kunai-cli --test git -- a_long_history
  scripts/browser-test.sh tests/browser/s9-memory.cjs tests/browser/s9-left-page.cjs
  step "S9 F: check names every mistake; every route asked, and nothing secret in the log; metrics; the documents name what exists"
  t -p kunai-server --test check --test operator
  scripts/docs-test.sh
}
# Every input the fuzzers kept (docs/fuzzing.md).
corpus() { (cd fuzz && t --no-default-features --test corpus); }
# A short run of each target. Needs a nightly compiler and cargo-fuzz.
fuzz() { step "Fuzzing: 30 seconds for each target"; KUNAI_FUZZ_NEW=$(mktemp -d) scripts/fuzz.sh "${KUNAI_FUZZ_SECS:-30}"; }
# The same with the blocks in the S3 store that scripts/minio.sh started.
s3store() { (eval "$(scripts/minio.sh env)"; t "$@"); }

TMP=$(mktemp -d)
# Everything a gate puts into a temporary directory goes into this one, which
# is emptied after each gate, however its tests ended.
mkdir "$TMP/run"; export TMPDIR=$TMP/run
stopped() { [ -z "${WATCH:-}" ] || kill "$WATCH" 2>/dev/null || true; scripts/minio.sh stop; scripts/kubo-offline.sh stop >/dev/null 2>&1 || true; rm -rf "$TMP"; }
trap stopped EXIT

# The disk `all` needs with an empty target/ (scripts/README.md says how it was measured).
NEEDS_GB=25
free_mb() { df -Pm . | awk 'NR == 2 { print $4 }'; }
# What a gate leaves and no later one reads: its temporary files, the state of
# incremental builds, and the builds that one gate alone uses.
tidy() {
  rm -rf "${TMP:?}/run"; mkdir "$TMP/run"
  rm -rf target/debug/incremental target/release/incremental
  case "$1" in
    fuzz) rm -rf fuzz/target ;;
    s5) rm -rf target/install-test ;;
  esac
}
all() {
  local have start least g
  # Said now, and not by gate s8 after two hours.
  python3 -c 'import socket; socket.gethostbyname("big.localhost")' 2>/dev/null || {
    echo 'big.localhost does not resolve here (systemd-resolved would do it): add "127.0.0.1 big.localhost" to /etc/hosts' >&2; exit 1; }
  have=$({ du -sm target fuzz/target 2>/dev/null || true; } | awk '{ n += $1 } END { print n + 0 }')
  start=$(free_mb)
  if [ $((start + have)) -lt $((NEEDS_GB * 1024)) ]; then
    echo "verify all needs $NEEDS_GB GB, and there are $((start / 1024)) GB free beside $((have / 1024)) GB of earlier builds" >&2; exit 1
  fi
  echo "$start" > "$TMP/least"
  (while sleep 5; do n=$(free_mb); [ "$n" -ge "$(cat "$TMP/least")" ] || echo "$n" > "$TMP/least"; done) & WATCH=$!
  for g in "$@"; do
    "$g"
    tidy "$g"
    echo "done $g: $(($(free_mb) / 1024)) GB free, $((SECONDS / 60)) min so far"
  done
  least=$(cat "$TMP/least")
  echo; echo "disk: $(((start - least) / 1024)) GB more than at the start at the most, beside $((have / 1024)) GB of earlier builds"
}
s10() {
  step "S10 A: versions with any parents, sealed names, two pushes at once, a kill at every request, prune, re-keying over branches,"
  step "    limits by plan, pins from before, and what a stranger's node walks"
  t -p kunai-core --test names --test account
  t -p kunai-server --test graph
  t -p kunai-server --test data
  t -p kunai-cli --test big
  scripts/kubo-offline.sh start
  k -p kunai-server --test kubo_queue
  scripts/kubo-offline.sh stop
  scripts/stranger.sh
  step "S10 B, C: every kind of ref and history through two clones, beside a bare repository; one stream for a history;"
  step "    a repository with its whole history; a large file in it; links and commands; the example of docs/mirroring.md"
  t -p kunai-cli --test refs
  t -p kunai-cli --test git
  t -p kunai-server --test transfer
  step "S10 E: addresses that name a branch or tag, and links that follow one, in the browser"
  scripts/browser-test.sh tests/browser/s10-refs.cjs
  scripts/docs-test.sh
}

s11() {
  step "S11 A: the app's files, their hashes and headers; check-app and release signatures; the CLI's own files; the sealed seed"
  t -p kunai-server --test app
  t -p kunai-cli --test app
  scripts/browser-test.sh tests/browser/s11-app.cjs
  step "S11 B: signing in with a recovery phrase, several passkeys, the ways back, in both themes and at phone width"
  t -p kunai-core --lib -- phrase
  t -p kunai-server --test passkeys
  t -p kunai-cli --test keys
  scripts/browser-test.sh "tests/browser/s11-ways.cjs dark" "tests/browser/s11-ways.cjs light"
  step "S11 C: a store that stalls; the order of every flush; the disk lost under load, with the replica and the blocks in MinIO; the same in Compose"
  t -p kunai-server --test stall --test durable
  scripts/minio.sh start
  (export KUNAI_LITESTREAM_BIN; KUNAI_LITESTREAM_BIN=$(scripts/litestream.sh); s3store -p kunai-server --test replica)
  scripts/minio.sh stop
  docker image inspect kunai:local >/dev/null 2>&1 || scripts/docker-build.sh
  scripts/compose-replica-test.sh
  step "S11 D: the canary; the index against the store; the alerts in a real Prometheus; proof of work"
  t -p kunai-server --test canary --test work
  t -p kunai-cli --test work
  scripts/alerts-test.sh
  scripts/browser-test.sh "tests/browser/s11-work.cjs dark" "tests/browser/s11-work.cjs light"
  scripts/docs-test.sh
}

# Session 12.
s12() {
  step "S12 A and B: compression and keyed boundaries (layout 4), against stored vectors; the switch; what an older kunai stored is used again"
  t -p kunai-core --test layout4 --test vectors
  t -p kunai-cli --test cli -- compression_is_a_switch_of_each_pin
  t -p kunai-cli --test account -- the_account_pin_is_never_compressed
  t -p kunai-server --test data -- what_an_older_kunai_stored_is_used_again
  t -p kunai-server --test repos -- versions_cost_what_changed
  step "S12 C and D: packs, on local disk and in MinIO; what is told is on the disk; a restore cut short"
  t -p kunai-server --test packs --test durable
  t -p kunai-server --lib -- batch::tests together::tests
  KUNAI_STRANGER_PACKS=on scripts/stranger.sh
  scripts/minio.sh start
  s3store -p kunai-server --test packs --test durable --test data --test gateway --test repos
  scripts/minio.sh stop
  step "S12 E: many blocks in one request, by the clients and the app; the app's files small and named ahead"
  t -p kunai-server --test gateway -- several_blocks_in_one_request
  t -p kunai-server --test app -- the_apps_files_are_sent_small
  t -p kunai-server --lib -- pages_name_their_modules
  t -p kunai-cli --test git -- a_history_is_sealed_as_its_files_are a_large_fetch_that_breaks_off
  scripts/browser-test.sh tests/browser/s12-together.cjs
}

# Session 13.
s13() {
  step "S13 A and B: tags, HEAD, held requests, what ends them, and their caps; a restart"
  t -p kunai-server --test waits
  t -p kunai-server --test links
  step "S13 C: a link that explains itself, the guide, one answer for every dead link, and every code in SPEC.md"
  t -p kunai-server --test agents
  t -p kunai-server --lib -- the_guides_for_agents_are_short_and_filled_in
  step "S13 D: kunai wait, the first run, and the fields of --json"
  t -p kunai-cli --test agents
  step "S13 E: the tools over MCP, by hand and with its authors' client; every command of docs/agents.md, with Claude Code and Codex"
  t -p kunai-cli --lib -- mcp::tests
  t -p kunai-cli --test mcp
  scripts/agents-test.sh
  step "S13 F: the whole loop, two processes and one server, on local disk and in MinIO"
  t -p kunai-cli --test loop -- the_whole_loop
  scripts/minio.sh start
  s3store -p kunai-cli --test loop --test agents
  s3store -p kunai-server --test waits --test agents
  scripts/minio.sh stop
  step "S13 B7: 10,000 requests held by one server"
  scripts/waits-load.sh
}
s14() {
  step "S14 A and B: the parser of proofs, with real proofs and real headers; stamp, upgrade, proof, compare, verify, and what each refuses"
  t -p kunai-core --test ots
  t -p kunai-cli --test stamps
  step "S14 C: /proof, the header, /about, the guides, the codes, and the tools"
  t -p kunai-server --test agents
  t -p kunai-cli --test mcp
  step "S14 E: a link alone, and no link among the arguments"
  t -p kunai-cli --lib -- given:: no_argument_holds_a_link
  t -p kunai-cli --test cli -- a_link_is_revoked_with_the_link_alone a_link_need_not_be_an_argument
  t -p kunai-cli --test git -- clone_with_the_link_in_the_environment
  step "S14: the inputs of the fuzz target for proofs"
  t --manifest-path fuzz/Cargo.toml --no-default-features --test corpus
}
s15() {
  step "S15 A: what a calendar is sent, who is given a proof, and the warning about dates"
  t -p kunai-core --test ots
  t -p kunai-server --test agents
  step "S15 B, C and D: additions, sealing that commits, signatures as a list; and schema 4 as a second implementation writes it"
  t -p kunai-core --test v4 --test account
  t -p kunai-core --test vectors -- schema_4
  t -p kunai-core --target wasm32-unknown-unknown --test vectors -- schema_4
  step "S15 E: proofs in the pin, made after, sources"
  t -p kunai-cli --test stamps
  step "S15 F: forks, what a link follows, and the tools"
  t -p kunai-cli --test forks --test mcp
  t -p kunai-server --test waits
  t -p kunai-wasm --lib
  step "S15 G: a seed for each agent"
  t -p kunai-cli --test seeds
  step "S15 H: a store of session 14, on local disk and in MinIO; and every input of the fuzz targets"
  t -p kunai-cli --test stores
  scripts/minio.sh start
  s3store -p kunai-cli --test stores
  scripts/minio.sh stop
  corpus
}
# Session 16.
s16() {
  step "S16 A: exactly one signature: the core, the vectors and their second implementation, an instance, fsck, stores of sessions 14 and 15"
  t -p kunai-core --test v4
  t -p kunai-core --test vectors -- schema_4
  "${KUNAI_VECTOR_PYTHON:-python3}" -I crates/kunai-core/vectors/gen_schema4.py | diff -q - crates/kunai-core/vectors/schema4.json
  t -p kunai-server --test hostile --test data -- second_signature fsck
  t -p kunai-cli --test stores
  step "S16 B: nothing outlives kunai mcp, ten times over"
  for _ in $(seq 10); do t -p kunai-cli --test mcp; done
  step "S16 C: which pins are kept, a new link, a link as an argument, a fork that is not allowed"
  t -p kunai-core --lib -- seed_text
  t -p kunai-cli --test seeds --test cli --test forks
  t -p kunai-server --test abuse -- account keep_it
  step "S16 E: the documents name what exists; every package is under the MIT licence, and what it uses allows that"
  scripts/docs-test.sh
  for d in . fuzz; do
    cargo metadata --format-version 1 --no-deps --manifest-path "$d/Cargo.toml" | python3 -c 'import json,sys
bad = [p["name"] for p in json.load(sys.stdin)["packages"] if p["license"] != "MIT"]
sys.exit("FAIL not under MIT: " + ", ".join(bad) if bad else 0)'
  done
  deps
}

# Session 17. It takes times: nothing else should run on the machine.
s17() {
  step "S17: what a page knows before it is painted: the flag, set and taken away with the key"
  scripts/browser-test.sh tests/browser/s17-key.cjs
  step "S17: no page flickers, moves or is built twice; what moves does so quietly; nothing is readable later than before"
  scripts/smooth.sh looks motion times
}
# The small web app.
s18() {
  step "S18: one press gives a link; a reader opens a folder, a file and an older version; revoke, delete, a phone, the keyboard, no scripts"
  scripts/browser-test.sh tests/browser/s18-simple.cjs
  step "S18: how it is found: titles, icons, the card, the map; no preview tells or uses a link; markdown for agents"
  t -p kunai-server --test found
}

case "${1:-all}" in
  i2m0) i2m0 ;; i2b) i2b ;; i2c) i2c ;; s2) s2 ;; s3) s3 ;; s4) s4 ;; s5) s5 ;; s6) s6 ;; s7) s7 ;; s8) s8 ;; s9) s9 ;; s10) s10 ;; s11) s11 ;; s12) s12 ;; s13) s13 ;; s14) s14 ;; s15) s15 ;; s16) s16 ;; s17) s17 ;; s18) s18 ;;
  fuzz) fuzz ;; lint) lint ;; deps) deps ;; debug) debug ;; release) release ;; web) web ;;
  1) m1 ;; 2) m2 ;; 3) m3 ;; 4) m4 ;; 5) m5 ;; 6) m6 ;; 7) m7 ;; fixes) fixes ;;
  all) all lint deps debug release web fuzz m1 m2 m3 m4 m5 m6 m7 fixes i2m0 i2b i2c s2 s3 s4 s5 s6 s7 s8 s9 s10 s11 s12 s13 s14 s15 s16 s17 s18 ;;
  *) echo "usage: $0 lint|deps|debug|release|web|fuzz|1|2|3|4|5|6|7|fixes|i2m0|i2b|i2c|s2|s3|s4|s5|s6|s7|s8|s9|s10|s11|s12|s13|s14|s15|s16|s17|s18|all" >&2; exit 2 ;;
esac
echo; echo "verify ${1:-all}: passed"
