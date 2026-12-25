"""The table of docs/bench/session-12: one row for each measurement in each
profile, one column for each label.
   python3 scripts/bench/net-table.py base final [--part go]
A cell is the median of its samples; with two labels or more, the last column
is the last label over the first."""
import argparse, json, os, statistics

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
ap = argparse.ArgumentParser()
ap.add_argument("labels", nargs="+")
ap.add_argument("--part")
A = ap.parse_args()
runs = [json.load(open(os.path.join(ROOT, "docs/bench/session-12", l + ".json")))["cells"] for l in A.labels]
UNITS = {"stored": ("bytes", "MB"), "load": ("per_sec", "/s"), "panel": ("ms", "ms")}
ORDER = ["pins", "go", "flask", "big", "load", "panel"]


def cells(run, profile, part, what):
    """(name, value, unit) for each number worth a row."""
    l = run.get(profile, {}).get(part, {}).get(what)
    if not l:
        return {}
    med = lambda k: statistics.median(x[k] for x in l)
    if what == "stored":
        out = {"stored": (med("bytes") / 1e6, "MB"), "objects": (med("objects"), "")}
        if "times" in l[0]:
            out["stored / git"] = (med("times"), "x")
        return out
    if part == "load":
        return {what: (med("per_sec"), "/s"), what + ", p99": (med("p99_ms"), "ms")}
    if part == "panel":
        out = {what: (med("ms"), "ms")}
        if "requests" in l[0]:
            out |= {what + ", requests": (med("requests"), ""), what + ", bytes": (med("bytes") / 1e3, "kB")}
        return out
    out = {what: (med("secs"), "s")}
    if part == "big" or what.startswith(("clone", "update", "import")):
        out[what + ", sent and received"] = ((med("up") + med("down")) / 1e6, "MB")
    return out


def show(v):
    if v is None:
        return "-"
    n, u = v
    d = 0 if abs(n) >= 1000 or n == int(n) else 1 if abs(n) >= 100 else 2 if abs(n) >= 1 else 3
    return f"{n:,.{d}f} {u}".rstrip()


ratio = len(A.labels) > 1
print("| store, round trip | what | " + " | ".join(A.labels) + (" | ratio |" if ratio else " |"))
print("| --- | --- |" + " ---: |" * (len(A.labels) + ratio))
profiles = sorted({p for r in runs for p in r}, key=lambda p: (p.split("/")[0], int(p.split("/")[1])))
for part in ORDER:
    if A.part and part != A.part:
        continue
    for profile in profiles:
        whats = list(dict.fromkeys(w for r in runs for w in r.get(profile, {}).get(part, {})))
        for what in whats:
            got = [cells(r, profile, part, what) for r in runs]
            for name in dict.fromkeys(n for g in got for n in g):
                vs = [g.get(name) for g in got]
                store, ms = profile.split("/")
                line = f"| {store}, {ms} ms | {part}: {name} | " + " | ".join(map(show, vs)) + " |"
                if ratio:
                    line += f" {vs[-1][0] / vs[0][0]:.2f} |" if vs[0] and vs[-1] and vs[0][0] else " - |"
                print(line)
