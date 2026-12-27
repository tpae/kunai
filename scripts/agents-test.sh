#!/usr/bin/env bash
# Is docs/agents.md true? Runs every command in it, in order, in a home of its
# own and against an instance of its own, with the clients it names; compares
# the configuration it shows with what those clients write; and drives
# `kunai mcp` with the client library of the protocol's authors.
# Needs Node and, the first time, the npm registry. The clients go into
# KUNAI_AGENT_CLIENTS (default target/agent-clients), at the versions below.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
BIN=$PWD/${CARGO_TARGET_DIR:-target}/debug
[ -d "$BIN" ] || BIN=$CARGO_TARGET_DIR/debug
CLIENTS=${KUNAI_AGENT_CLIENTS:-$PWD/target/agent-clients}
PORT=${KUNAI_AGENTS_PORT:-8231}
BASE=http://127.0.0.1:$PORT
WANT="@modelcontextprotocol/sdk@1.32.3 @anthropic-ai/claude-code@2.1.358 @openai/codex@0.180.0"
if [ "$(cat "$CLIENTS/versions" 2>/dev/null)" != "$WANT" ]; then
  mkdir -p "$CLIENTS"
  echo '{"private":true}' > "$CLIENTS/package.json"
  # shellcheck disable=SC2086
  (cd "$CLIENTS" && npm install --no-audit --no-fund --silent $WANT)
  echo "$WANT" > "$CLIENTS/versions"
fi
WORK=$(mktemp -d)
SERVER=
trap '[ -z "$SERVER" ] || kill "$SERVER"; wait 2>/dev/null; rm -rf "$WORK"' EXIT
fail() { echo "FAIL $*"; exit 1; }
KUNAI_DATA=$WORK/data KUNAI_BIND=127.0.0.1:$PORT KUNAI_OPERATOR_BIND=127.0.0.1:$((PORT + 1)) KUNAI_PUBLIC_URL=$BASE \
  "$BIN/kunai-server" serve > "$WORK/server.log" 2>&1 &
SERVER=$!
for _ in $(seq 100); do curl -sf "$BASE/healthz" >/dev/null && break; sleep 0.1; done
curl -sf "$BASE/healthz" >/dev/null || { cat "$WORK/server.log"; fail "no server"; }

node scripts/agents/client.mjs "$CLIENTS" "$BIN/kunai" "$BASE" "$WORK"

# The blocks of the document, with the instance of this test in the place of
# kunai.io. One shell runs them all, as a reader's would.
mkdir -p "$WORK/home/project" "$WORK/blocks"
python3 -I - docs/agents.md "$BASE" "$WORK/blocks" <<'PY'
import re, sys
doc, base, out = sys.argv[1:]
text = open(doc).read().replace("https://kunai.io", base)
blocks = re.findall(r"```(\w+)\n(.*?)```", text, re.S)
sh = [b for k, b in blocks if k == "bash"]
assert len(sh) >= 9, "the commands of the document are not found"
with open(f"{out}/run.sh", "w") as f:
    f.write("set -euo pipefail\n")
    for i, b in enumerate(sh):
        f.write(f"exec > {out}/{i}.out 2> {out}/{i}.err\n{b}\n")
    f.write(f"touch {out}/done\n")
for kind in ("json", "toml"):
    [b] = [b for k, b in blocks if k == kind]
    open(f"{out}/config.{kind}", "w").write(b)
PY
(cd "$WORK/home/project" && env -u KUNAI_SEED -u KUNAI_CONFIG_DIR -u CLAUDE_CONFIG_DIR -u CODEX_HOME HOME="$WORK/home" NO_PROXY=127.0.0.1 \
  PATH="$BIN:$CLIENTS/node_modules/.bin:$PATH" bash "$WORK/blocks/run.sh") || true
[ -e "$WORK/blocks/done" ] || { tail -n 20 "$WORK"/blocks/*.err; fail "a command of docs/agents.md failed"; }
said() { grep -rlq -- "$1" "$WORK/blocks" --include='*.out' || { cat "$WORK"/blocks/*.out; fail "$2"; }; }
said "Kunai, for agents: $BASE" "agents.txt was not read"
said "^$BASE/s/" "publish gave no link"
said "Connected" "Claude Code does not connect to kunai mcp"
said "kunai.*mcp.*enabled" "Codex does not list kunai"
cmp docs/agents/SKILL.md "$WORK/home/.claude/skills/kunai/SKILL.md" || fail "the skill file is another one"
echo "ok   $(ls "$WORK"/blocks/*.out | wc -l) command blocks of docs/agents.md ran; Claude Code connects and Codex has the server"

(cd "$WORK/home/project" && HOME="$WORK/home" PATH="$BIN:$CLIENTS/node_modules/.bin:$PATH" \
  claude mcp add --scope project kunai --env KUNAI_INSTANCE="$BASE" -- kunai mcp >/dev/null)
python3 -I - "$WORK" <<'PY'
import json, sys, tomllib
w = sys.argv[1]
told, wrote = json.load(open(f"{w}/blocks/config.json")), json.load(open(f"{w}/home/project/.mcp.json"))
assert told == wrote, f"Claude Code writes {wrote}"
told, wrote = tomllib.load(open(f"{w}/blocks/config.toml", "rb")), tomllib.load(open(f"{w}/home/.codex/config.toml", "rb"))
assert told["mcp_servers"] == wrote["mcp_servers"], f"Codex writes {wrote}"
print("ok   the configuration shown is what the clients write")
PY
