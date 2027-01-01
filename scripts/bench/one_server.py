"""Tables of docs/performance.md from the samples in target/bench/one-server."""
import json, os, sys

def load(name):
    out = {}
    for l in open(os.path.join("target/bench/one-server", name)):
        d = json.loads(l)
        out[("mix" if "," in d["mix"] else "one", d["what"], d["clients"])] = d
    return out

base, now = load("base.jsonl"), load("final.jsonl")
cell = lambda d: "" if d is None else f"{d['per_sec']:,.0f} ({d['p95_ms']:,.0f} ms)"
print("| | 1 client | | 16 clients | | 128 clients | |\n| --- | ---: | ---: | ---: | ---: | ---: | ---: |\n| | before | after | before | after | before | after |")
names = {"publish": "Publish", "update": "Update", "link": "Read by link", "block": "Read a block", "info": "A pin's versions", "share": "Make a link", "unpin": "Unpin"}
for w, name in names.items():
    print(f"| {name} | " + " | ".join(cell(t.get(("one", w, c))) for c in (1, 16, 128) for t in (base, now)) + " |")
print("\n| Everything mixed | before | after |\n| --- | ---: | ---: |")
for c in (1, 16, 64, 256):
    print(f"| {c} clients | {cell(base.get(('mix', 'all', c)))} | {cell(now.get(('mix', 'all', c)))} |")
    print(f"| of these, unpin | {cell(base.get(('mix', 'unpin', c)))} | {cell(now.get(('mix', 'unpin', c)))} |")
peak = max(d.get("server_peak_mib", 0) for d in now.values())
print(f"\npeak {peak:.0f} MiB; failed: {sorted({k for d in now.values() for k in d['failed']})}", file=sys.stderr)
