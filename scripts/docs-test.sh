#!/usr/bin/env bash
# What the documents name exists: files they link to, headings, settings and
# commands of kunai-server, metrics, scripts. Every metric, command and script is in
# a document. And nothing names a file that the repository no longer has.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
exec python3 -I - "$PWD" <<'PY'
import os, re, subprocess, sys
os.chdir(sys.argv[1])
server = os.environ.get("CARGO_TARGET_DIR", "target") + "/debug/kunai-server"
bad = []
def slug(h):
    h = re.sub(r"[`*]|\]\([^)]*\)|\[", "", h.strip().lower())
    return re.sub(r"[^\w\- ]", "", h).replace(" ", "-")
def anchors(p):
    text = re.sub(r"```.*?```", "", open(p).read(), flags=re.S)
    return {slug(h) for h in re.findall(r"^#+ (.*)$", text, re.M)}
links = 0
every = subprocess.run(["git", "ls-files", "-co", "--exclude-standard", "*.md"], capture_output=True, text=True, check=True).stdout.split()
for d in sorted({d for d in every if os.path.exists(d)}):
    text = re.sub(r"```.*?```", "", open(d).read(), flags=re.S)
    for to in re.findall(r"\]\(([^)\s]+)\)", text):
        if re.match(r"[a-z]+:|\{\{URL\}\}", to): continue # {{URL}} is the instance, in its own guides
        links += 1
        path, _, at = to.partition("#")
        p = os.path.normpath(os.path.join(os.path.dirname(d), path)) if path else d
        if not os.path.exists(p): bad.append(f"{d} links to {to}, which is not there")
        elif at and p.endswith(".md") and at not in anchors(p): bad.append(f"{d} links to {to}: no such heading")
helped = subprocess.run([server, "--help"], capture_output=True, text=True, check=True).stdout
names = set(re.findall(r"env: (KUNAI_\w+)", helped))
commands = set(re.findall(r"^  ([a-z][a-z-]+)  ", helped.split("Commands:")[1].split("Options:")[0], re.M))
ops = ["docs/self-hosting.md", "docs/troubleshooting.md"] + sorted("docs/operations/" + f for f in os.listdir("docs/operations"))
metrics = {re.sub(r"_(bucket|sum|count)$", "", m) for m in re.findall(r'"(kunai_[a-z_]+)"', open("crates/kunai-server/src/metrics.rs").read())}
# Settings of scripts, tests and the CLI.
others = set(re.findall(r"KUNAI_\w+", "".join(open(os.path.join(r, f), errors="replace").read() for t in ["scripts", "deploy", "crates/kunai-cli/src", "crates/kunai-server/src", "tools"] for r, _, fs in os.walk(t) for f in fs)))
for d in ops:
    text = open(d).read()
    for n in set(re.findall(r"KUNAI_[A-Z0-9_]+[A-Z0-9]", text)):
        if n not in names | others and not any(x.startswith(n) for x in names): bad.append(f"{d} names {n}, which nothing reads")
    for c in set(re.findall(r"kunai-server ([a-z][a-z-]+)", text)) | set(re.findall(r"run --rm (?:--no-deps )?kunai ([a-z-]+)", text)):
        if c not in commands and "`kunai-server " + c in text: bad.append(f"{d} names kunai-server {c}, which is no command")
    for m in set(re.findall(r"\bkunai_[a-z_]+\b", text)):
        if m not in metrics and m not in ("kunai_server",): bad.append(f"{d} names the metric {m}, which there is not")
    for f in set(re.findall(r"scripts/[\w./-]+\.(?:sh|py)", text)):
        if not os.path.exists(f): bad.append(f"{d} names {f}, which is not there")
listed = open("scripts/README.md").read()
for f in subprocess.run(["git", "ls-files", "scripts"], capture_output=True, text=True, check=True).stdout.split():
    if f != "scripts/README.md" and f.removeprefix("scripts/") not in listed: bad.append(f"scripts/README.md does not list {f}")
told = open("docs/self-hosting.md").read()
for m in sorted(metrics):
    if m not in told: bad.append(f"docs/self-hosting.md does not name the metric {m}")
for c in sorted(commands - {"help", "serve", "healthcheck"}):
    if not any(c in open(d).read() for d in ops): bad.append(f"no operator's document names the command {c}")
# The specification, the decisions and the reports that kunai was first built from are in
# git's history alone. What was worth keeping of them is in docs/, and is named there.
gone = re.compile(r"(?<![\w./-])D\d{1,3}(?![\w-])|\b(?:SPEC|DECISIONS|REPORT)\.md|docs/(?:runbook-|bench\b|screens\b|history\b)|production-readiness|crypto-review-brief|design-rotation|decisions-in-force|v1-freeze")
text = re.compile(r"\.(rs|cjs|mjs|js|css|html|txt|sh|py|md|yml|yaml|toml|example|env|service|timer)$|(^|/)(Dockerfile|Caddyfile)$")
for f in subprocess.run(["git", "ls-files", "-co", "--exclude-standard"], capture_output=True, text=True, check=True).stdout.split("\n"):
    if not text.search(f) or re.search(r"fixtures/|^fuzz/corpus|static/fonts/|^scripts/docs-test.sh$", f) or not os.path.exists(f): continue
    for n, line in enumerate(open(f, errors="replace"), 1):
        m = gone.search(line)
        if m: bad.append(f"{f}:{n} names {m[0]}, which is not here any more")
if bad: sys.exit("FAIL " + "\nFAIL ".join(bad))
print(f"ok   {links} links, {len(names)} settings, {len(commands)} commands and {len(metrics)} metrics: the documents name what exists")
PY
