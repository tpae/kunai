#!/usr/bin/env python3
"""Markdown tables from the harness's JSON files.

  scripts/bench/tables.py times      one table per repository: git and each label
  scripts/bench/tables.py server     server CPU, memory, requests and Kubo time
  scripts/bench/tables.py disk       disk use beside git's

Labels are the directories of docs/bench, in the order given with
--labels (default: baseline first, then by time measured).

Runs before session 6 have the cells `public` and `private` (protocol 1).
Later ones have `owner` and `share`: the pin's owner, and somebody with a
share link. Protocol 1's private pins were sealed and read with a key as every
pin is now, so `owner` and `share` stand in one table with `private`.
"""
import argparse
import json
import os
import statistics

DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../docs/bench")
OPS = [("publish", "First publish"), ("update10", "`kunai update`, 10 files changed"), ("push10", "`git push`, 10 files changed"),
       ("pushmany", "`git push`, 10 commits"),
       ("clone", "`git clone`"), ("fetch10", "`git fetch`, 10 files changed"), ("get", "`kunai get`")]
GROUPS = [("Public pin (protocol 1)", ["public"]), ("Encrypted pin", ["private", "owner", "share"])]
LAT = [("page", "Repository page"), ("listing", "Deep directory")]

ap = argparse.ArgumentParser()
ap.add_argument("what", choices=["times", "server", "disk"])
ap.add_argument("--labels", default="")
ap.add_argument("--repos", default="small,medium,large")
A = ap.parse_args()


def load():
    out = {}
    for label in os.listdir(DIR):
        d = os.path.join(DIR, label)
        if os.path.isdir(d):
            for f in os.listdir(d):
                if f.endswith(".json"):
                    with open(os.path.join(d, f)) as h:
                        out.setdefault(label, {})[f[:-5]] = json.load(h)
    # Operations added to the harness later, measured on the baseline's code.
    for repo, extra in out.pop("baseline-pushmany", {}).items():
        for cell, ops in extra["ops"].items():
            if "pushmany" in ops:
                out["baseline"][repo]["ops"][cell].setdefault("pushmany", ops["pushmany"])
    names = A.labels.split(",") if A.labels else sorted(out, key=lambda x: min(r["started"] for r in out[x].values()))
    return {n: out[n] for n in names if n in out}


def secs(v):
    return f"{v:.2f}" if v < 100 else f"{v:.0f}"


def cell(samples):
    if not samples:
        return ""
    v = [s["secs"] for s in samples if "secs" in s]
    if not v:
        return "failed"
    m = f"{secs(statistics.median(v))} s"
    return m if len(v) == 1 else f"{m} ({secs(min(v))}–{secs(max(v))})"


def latency(samples):
    return f"{samples[-1]['p50_ms']:.1f} / {samples[-1]['p95_ms']:.1f} ms" if samples else ""


def row(c):
    print("| " + " | ".join(c) + " |")


def mb(n):
    return f"{n / 1e6:.1f} MB"


def med(samples, key):
    v = [s.get("server", {}).get(key, 0) for s in samples if "server" in s]
    return statistics.median(v) if v else 0


def kubo_secs(samples):
    v = [sum(c.get("secs", 0) for c in s["server"].get("kubo", {}).values() if isinstance(c, dict)) for s in samples if "server" in s]
    return statistics.median(v) if v else 0


def main():
    data = load()
    for repo in A.repos.split(","):
        runs = {l: r[repo] for l, r in data.items() if repo in r}
        if not runs:
            continue
        print(f"\n### {repo.capitalize()}\n")
        cells = sorted({c for r in runs.values() for c in r["ops"] if c != "git"}, key=lambda c: (["public", "private", "owner", "share"].index(c.split("/")[0]), c))
        # The newest run of git: the same day and harness as the last column.
        git = max((r for r in runs.values() if "git" in r["ops"]), key=lambda r: r["started"], default=None)
        if A.what == "disk":
            row(["", "After first publish", "After all operations"])
            row(["---", "---:", "---:"])
            if git:
                g = git["git"]
                row(["working tree", mb(g["working_tree"]["apparent"]), ""])
                row(["git: `.git` of the author", mb(g["dot_git"]["allocated"]), ""])
                row(["git: server repository", mb(g["server_repo_after_publish"]["allocated"]), mb(g["server_repo_after_all"]["allocated"])])
            for l, r in runs.items():
                for c, d in sorted(r.get("disk", {}).items()):
                    def parts(x):
                        return "" if not x else f"{mb(x['total_allocated'])} (blocks {mb(x['store']['allocated'])}, index {mb(x['index_bytes'])}, Kubo {mb(x.get('kubo_allocated', 0))})"
                    row([f"{l}, {c}", parts(d.get("after_publish")), parts(d.get("after_all"))])
            continue
        if A.what == "times":
            for title, group in GROUPS:
                cols = [(l, c) for l, r in runs.items() for c in cells if c in r["ops"] and c.split("/")[0] in group]
                if not cols:
                    continue
                print(f"\n**{title}**, median (fastest–slowest)\n")
                row(["Operation", "git"] + [", ".join([l] + [x for x in c.split("/") if x not in ("public", "private")]) for l, c in cols])
                row(["---", "---:"] + ["---:"] * len(cols))
                for op, name in OPS:
                    g = git["ops"]["git"].get("push10" if op == "update10" else op) if git else None
                    row([name, cell(g)] + [cell(runs[l]["ops"][c].get(op)) for l, c in cols])
                for op, name in LAT:
                    row([name + ", 50th / 95th", ""] + [latency(runs[l]["ops"][c].get(op)) for l, c in cols])
            continue
        row(["Run", "Operation", "Client CPU", "Server CPU", "Kubo CPU", "In Kubo calls", "Server peak memory", "Requests"])
        row(["---", "---"] + ["---:"] * 6)
        for l, r in runs.items():
            for c in ["git"] + cells if r is git else cells:
                for op, name in OPS:
                    s = [x for x in r["ops"].get(c, {}).get(op, []) if "secs" in x]
                    if not s:
                        continue
                    peak = max(x.get("server", {}).get("peak_kib", 0) for x in s)
                    row([c if c == "git" else f"{l}, {c}", name, f"{statistics.median(x['client_cpu_secs'] for x in s):.2f} s", f"{med(s, 'cpu_secs'):.2f} s",
                         "" if c == "git" else f"{med(s, 'kubo_cpu_secs'):.2f} s", "" if c == "git" else f"{kubo_secs(s):.2f} s",
                         f"{peak / 1024:.0f} MiB" if peak else "", f"{med(s, 'requests'):.0f}"])


main()
