#!/usr/bin/env bash
# Milestone gates. Each gate must pass before work on the next milestone
# starts. Usage: scripts/verify.sh 1|2|3|4|5|6|7|fixes|i2m0|i2b|i2c|s2|s3|s4|s5|all
# Requires Docker (offline Kubo), the wasm32 target, wasm-bindgen-cli, Node
# with Playwright, and the Python venv for the reference vectors
# (KUNAI_VECTOR_PYTHON, see crates/kunai-core/vectors/gen_vectors.py).
set -euo pipefail
cd "$(dirname "$0")/.."
step() { echo; echo "=== $*"; }

m1() {
  step "M1: reference vectors regenerate identically from the Python reference"
  PY=${KUNAI_VECTOR_PYTHON:-python3}
  "$PY" -I crates/kunai-core/vectors/gen_vectors.py > "$TMP/v1.json"
  diff -q "$TMP/v1.json" crates/kunai-core/vectors/v1.json
  step "M1: kunai-core tests (native)"
  cargo test -p kunai-core --quiet
  step "M1: kunai-core vectors under wasm32 (Node)"
  cargo test -p kunai-core --target wasm32-unknown-unknown --test vectors
  step "M1: CID parity, IPNS acceptance, private pin round trip and revocation against offline Kubo"
  scripts/m1-offline.sh
}

m2() {
  step "M2: the IPNS measurement tool reports injected faults exactly (the real measurement is for a public server)"
  scripts/m2-check.sh
}

m3() {
  step "M3: server and CLI tests without Kubo"
  cargo test -q -p kunai-server
  cargo test -q -p kunai-cli --lib --bins
  step "M3: server tests against offline Kubo"
  scripts/kubo-offline.sh start
  KUNAI_TEST_KUBO=http://127.0.0.1:5001 KUNAI_TEST_GATEWAY=http://127.0.0.1:8088 cargo test -q -p kunai-server
  scripts/kubo-offline.sh stop
  step "M3: real binaries end to end, including recovery"
  scripts/m3-e2e.sh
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
  cargo test -p kunai-core --target wasm32-unknown-unknown --test vectors
  step "M4: keychain endpoint tests"
  cargo test -q -p kunai-core keychain
  cargo test -q -p kunai-server --test e2e keychain_endpoints
  step "M4: browser: publish from the page, passkey create and restore (headless Chromium)"
  scripts/browser-test.sh tests/browser/m4-passkey.cjs
}

m5() {
  step "M5: rendering: Markdown, sanitizing, highlighting"
  cargo test -q -p kunai-render
  cargo build -q -p kunai-render-wasm --target wasm32-unknown-unknown --profile wasm
  step "M5: committed browser assets are reproducible from source"
  assets_reproducible
  step "M5: server: pin page, private pages, cache headers, assets"
  cargo test -q -p kunai-server --test e2e pin_pages
  step "M5: browser: editor, pin page, verified panel, versions with diff, your pins (headless Chromium)"
  scripts/browser-test.sh tests/browser/m5-web.cjs
}

m6() {
  step "M6: secret patterns, seed text format (native)"
  cargo test -q -p kunai-core --lib -- scan seed_text
  step "M6: the same scanner results under wasm32 (the browser scans with this build)"
  cargo test -p kunai-core --target wasm32-unknown-unknown --test vectors secret_scan
  step "M6: scanner false positives on real code"
  scripts/scan-corpus.sh
  step "M6: committed browser assets are reproducible from source"
  assets_reproducible
  step "M6: CLI: refuses public publishes and updates with secrets, key file formats, rotation on every link form"
  scripts/m6-e2e.sh
  step "M6: browser: #k= on every link form, replace share link, secret warnings (headless Chromium)"
  scripts/browser-test.sh tests/browser/m6-private.cjs
}

m7() {
  step "M7: hardening: rate limits before parsing, IPv6 by /64, trusted client-IP header, keys never cached on any route,"
  step "    slow clients cut off, connection cap, denylist on every path, Cloudflare purges, backup and restore"
  cargo test -q -p kunai-server --test e2e -- invalid_writes client_address keys_on_any_route slow_clients connections_over \
    cloudflare_purges denylist_covers backup_and_restore
  step "M7: the whole server suite against offline Kubo (IPNS puts now run outside the write lock)"
  scripts/kubo-offline.sh start
  KUNAI_TEST_KUBO=http://127.0.0.1:5001 KUNAI_TEST_GATEWAY=http://127.0.0.1:8088 cargo test -q -p kunai-server
  scripts/kubo-offline.sh stop
  step "M7: Docker image (set KUNAI_BUILD_CA behind a TLS-intercepting proxy)"
  scripts/docker-build.sh >/dev/null
  step "M7: self-host stack with Docker Compose: exposure, non-root, restart, backup and restore, logs"
  scripts/m7-compose.sh
}

# Review fixes after milestone 7 (REPORT.md, "Review fixes"). Each test
# below failed on the code before its fix.
fixes() {
  step "Fixes: must 1, shared blocks: reference counts, deny, codecs in Kubo, direct pins, reindex, backup, migration (schema 0 and 1 fixtures retired in D73; now from schema 2)"
  scripts/kubo-offline.sh start
  KUNAI_TEST_KUBO=http://127.0.0.1:5001 KUNAI_TEST_GATEWAY=http://127.0.0.1:8088 cargo test -q -p kunai-server --test e2e -- \
    shared_public_text copied_ciphertext repeated_text same_bytes deny_spares shared_blocks_survive unpinned_version_leaves \
    reindex_rebuilds migrates_a_schema_2_index
  scripts/kubo-offline.sh stop
  step "Fixes: must 2, only canonical URLs with no query string are publicly cacheable"
  cargo test -q -p kunai-server --test e2e -- only_canonical_urls
  step "Fixes: must 3, IPNS republishing: bounded concurrency, per-put timeout, stalest first, cycle time in /healthz, schema 2"
  cargo test -q -p kunai-server --test e2e -- republishing_is_bounded migrates_a_schema_2_index
  step "Fixes: should 1, byte budgets per address and per pin, disk high-water mark for new pins"
  cargo test -q -p kunai-server --test e2e -- byte_budgets
  step "Fixes: should 2, a write lock per pin and per block; Kubo timeouts on the write path; queued Kubo unpins"
  cargo test -q -p kunai-server --test e2e -- writes_to_one_pin
  step "Fixes: should 3 and 4, rollback detection in the CLI; paged version lists"
  cargo test -q -p kunai-server --test e2e -- the_cli_refuses pin_history_is_paged
  step "Fixes: should 5, the revocation limit: a clear error from the builders and the server"
  cargo test -q -p kunai-core --test vectors -- revocations_stop_at_the_record_size_cap
  cargo test -q -p kunai-server --test e2e -- an_oversized_head_record
  step "Fixes: should 6, a removed latest version points to the newest that remains"
  cargo test -q -p kunai-server --test e2e -- a_removed_latest_version
  step "Fixes: should 7, unpin commands are bound to the instance origin"
  cargo test -q -p kunai-core --test vectors -- instance_origins_are_canonical
  cargo test -q -p kunai-server --test e2e -- an_unpin_signed_for_another_origin
  step "Fixes: browser: rollback refused, freshness note, shown version verified first, history walked on demand, removed latest version (headless Chromium)"
  scripts/browser-test.sh tests/browser/fixes.cjs
}

# Iteration 2, milestone 0: rollback detection. Both tests failed on the code before the fix.
i2m0() {
  step "I2 M0: the CLI records the sequences it publishes; --accept-rollback after a restore; the whole recovery path"
  scripts/m0-rollback.sh
  cargo test -q -p kunai-server --test e2e -- the_cli_refuses
  step "I2 M0: the browser records the sequences it publishes and asks before accepting a rollback (headless Chromium)"
  scripts/browser-test.sh tests/browser/m0-rollback.cjs tests/browser/fixes.cjs
}

# Iteration 2, milestone B: staged uploads, held counts, GC, plans and accounts.
i2b() {
  step "I2 B: staged uploads, tree checks, held counts that follow links, unpin and GC, plans, claims, deny/reindex/backup with trees"
  step "    (against offline Kubo: batched puts, recursive root pins, removal of unused blocks)"
  cargo test -q -p kunai-server --lib plans
  scripts/kubo-offline.sh start
  KUNAI_TEST_KUBO=http://127.0.0.1:5001 KUNAI_TEST_GATEWAY=http://127.0.0.1:8088 cargo test -q -p kunai-server --test repos -- \
    versions_cost shared_blocks_at plans_limits staging_rules private_repository reindex_backup
  scripts/kubo-offline.sh stop
  step "I2 B: migration from a real schema 2 index"
  cargo test -q -p kunai-server --test e2e -- migrates_a_schema_2_index
  step "I2 B: browser: plan and usage on /me (headless Chromium)"
  scripts/browser-test.sh tests/browser/m5-web.cjs
}

# Iteration 2, milestone C: serving paths, the CLI on directories, the repository browser.
i2c() {
  step "I2 C: link paths (native and wasm32)"
  cargo test -q -p kunai-core --test vectors -- link_forms
  cargo test -p kunai-core --target wasm32-unknown-unknown --test vectors link_forms
  step "I2 C: paths, listings, JSON, bundles, content types, ranges, caching, private repositories never read by the server"
  cargo test -q -p kunai-server --test repos -- serving_repository_paths
  step "I2 C: CLI on directories: .git and .gitignore, updates that send only the change, get -o, history and diff per path,"
  step "    secret scanning of every text file, resume"
  cargo test -q -p kunai-server --test repos -- cli_publishes_directories
  step "I2 C: committed browser assets are reproducible from source"
  assets_reproducible
  step "I2 C: browser: repository browser, verified paths, private repositories in the browser (headless Chromium)"
  scripts/browser-test.sh tests/browser/m7-repo.cjs
}

# Iteration 2, session 2: the plan bypass, and the git bridge.
s2() {
  step "S2 0: claims and unclaims are checked against the plan they move the pin to"
  cargo test -q -p kunai-server --test repos -- unclaim_cannot_park claims_check_the_receiving unpublished_claims plans_limits_and_downgrade
  step "S2 A+B: git clone, fetch and push against a real server: objects equal to git's, private pins, revocation,"
  step "    removed versions as shallow history, corrupted blocks, refused pushes, pacing and retry, recorded requests,"
  step "    and identical clones from the instance and from offline Kubo's gateway"
  scripts/kubo-offline.sh start
  KUNAI_TEST_KUBO=http://127.0.0.1:5001 KUNAI_TEST_GATEWAY=http://127.0.0.1:8088 cargo test -q -p kunai-cli --test git
  scripts/kubo-offline.sh stop
  step "S2 B: browser: a pin published in the browser, cloned and pushed to with git (headless Chromium)"
  scripts/browser-test.sh tests/browser/s2-git.cjs
}

# Iteration 2, session 3: bulk transfer. (Benchmarks: scripts/bench.sh.)
s3() {
  step "S3 0: a git push makes private pins, pushes after a removed latest version, Retry-After"
  cargo test -q -p kunai-cli --test git -- a_new_pin_from_git_push push_after clients_honour a_long_push
  step "S3: secret scanning by literals finds what every pattern on every line finds"
  cargo test -q -p kunai-core -- scan car
  step "S3 B+C: one-stream fetch (instance and offline Kubo's gateway), staging from a stream, batch publish"
  scripts/kubo-offline.sh start
  KUNAI_TEST_KUBO=http://127.0.0.1:5001 KUNAI_TEST_GATEWAY=http://127.0.0.1:8088 cargo test -q -p kunai-server --test transfer
  KUNAI_TEST_KUBO=http://127.0.0.1:5001 KUNAI_TEST_GATEWAY=http://127.0.0.1:8088 cargo test -q -p kunai-cli --test git -- \
    by_stream one_batch identical corrupted
  step "S3 D: deletions left to the background survive a killed server"
  KUNAI_TEST_KUBO=http://127.0.0.1:5001 cargo test -q -p kunai-server --test repos pending_deletes
  scripts/kubo-offline.sh stop
}

# Session 4: Kubo off the request path, collections, constant staging cost,
# secrets in pushes.
s4() {
  step "S4 1+2: writes answer with Kubo down, paused and slow; a kill at every step; publishes racing collections;"
  step "    the ceiling, a forced collection, denied blocks inside repositories; the index of the version before"
  scripts/kubo-offline.sh start
  KUNAI_TEST_KUBO=http://127.0.0.1:5001 cargo test -q -p kunai-server --test kubo_queue
  cargo test -q -p kunai-server --lib
  scripts/kubo-offline.sh stop
  step "S4 1: the same with a real Kubo container stopped, paused and started again"
  scripts/kubo-away.sh
  step "S4: a staging request costs the same whatever is staged"
  cargo test -q --release -p kunai-server --test staging
  step "S4: a push to a public pin is scanned for secrets"
  cargo test -q -p kunai-cli --test git -- a_secret
}

# Session 5: the web app.
s5() {
  step "S5 0: the documented install command gives kunai and git-remote-kunai"
  scripts/install-test.sh
  step "S5 0: /healthz is 200 with only Kubo down, 503 when the index takes no writes"
  cargo test -q -p kunai-server --test e2e -- healthz_is
  step "S5 A-D, F: every browser test: each artboard's screen in both themes and at phone width, keyboard-only use, folders, memory"
  cargo test -q -p kunai-pick-wasm
  scripts/browser-test.sh
  step "S5 E: official pins: the file is checked; published by script, listed, badged only by configuration"
  cargo test -q -p kunai-server --lib -- official
  scripts/official-test.sh
}

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"; scripts/kubo-offline.sh stop >/dev/null 2>&1 || true' EXIT
case "${1:-all}" in
  i2m0) i2m0 ;; i2b) i2b ;; i2c) i2c ;; s2) s2 ;; s3) s3 ;; s4) s4 ;; s5) s5 ;;
  1) m1 ;; 2) m2 ;; 3) m3 ;; 4) m4 ;; 5) m5 ;; 6) m6 ;; 7) m7 ;; fixes) fixes ;;
  all) m1; m2; m3; m4; m5; m6; m7; fixes; i2m0; i2b; i2c; s2; s3; s4; s5 ;;
  *) echo "usage: $0 1|2|3|4|5|6|7|fixes|i2m0|i2b|i2c|s2|s3|s4|s5|all" >&2; exit 2 ;;
esac
echo; echo "verify ${1:-all}: passed"
