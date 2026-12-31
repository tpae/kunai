#!/usr/bin/env bash
# What the documents name exists: files they link to, headings, settings and
# commands of kunai-server, metrics, tests. And every setting is in a document or in
# --help alone on purpose.
set -euo pipefail
export KUNAI_CALENDARS=off # no test speaks to the public calendars
cd "$(dirname "$0")/.."
cargo build --quiet -p kunai-server -p kunai-cli
exec python3 -I - "$PWD" <<'PY'
import os, re, subprocess, sys
os.chdir(sys.argv[1])
docs = ["README.md", "CHANGELOG.md", "SECURITY.md"] + sorted("docs/" + f for f in os.listdir("docs") if f.endswith(".md"))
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
ops = [d for d in docs if d.startswith("docs/runbook") or d == "docs/self-hosting.md"]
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
# A gap that is called done names a test, and each test that is named exists.
tests = set()
for t in ["crates", "fuzz/tests"]:
    for r, _, fs in os.walk(t):
        for f in fs:
            if f.endswith(".rs"): tests |= set(re.findall(r"#\[(?:tokio::)?test[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:async )?fn (\w+)", open(os.path.join(r, f)).read()))
done = 0
for line in open("docs/production-readiness.md"):
    if not line.startswith("|"): continue
    named = re.findall(r"`([a-z0-9]+(?:_[a-z0-9]+){3,})`", line)
    named = [n for n in named if not n.startswith("kunai_")]
    for n in named:
        if n not in tests: bad.append(f"docs/production-readiness.md names the test {n}, which there is not")
    if "Fixed and tested" in line:
        done += 1
        if not named: bad.append(f"docs/production-readiness.md calls this tested and names no test: {line[:80]}")
if done < 20: bad.append(f"only {done} rows of docs/production-readiness.md are read as done")
if bad: sys.exit("FAIL " + "\nFAIL ".join(bad))
print(f"ok   {links} links, {len(names)} settings, {len(commands)} commands and {len(metrics)} metrics: the documents name what exists; {done} gaps are done and each names its test")
PY
