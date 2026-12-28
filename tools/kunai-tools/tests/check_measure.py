"""Checks for scripts/ipns-measure-test.sh: compare kunai-ipns-measure's summary and
CSV with the fake gateway's log of what it actually served.

Usage: python3 -I check_measure.py <summary.json> <ipns-measure.csv> <fake.log>
"""
import csv
import json
import statistics
import sys

summary = json.load(open(sys.argv[1]))
rows = list(csv.DictReader(open(sys.argv[2])))
fake = [dict(zip(["ts", "mode", "name", "status", "ms"], l.strip().split(","))) for l in open(sys.argv[3]) if l.strip()]

def short(target):  # "gateway:http://127.0.0.1:8099/lag4" -> "gateway:lag4"
    kind, url = target.split(":", 1)
    return kind + ":" + url.rsplit("/", 1)[1]

t = {short(x["target"]): x for x in summary["targets"]}
probes = [r for r in rows if r["kind"] in ("probe", "followup")]
by = {}
for r in probes:
    by.setdefault(short(r["target"]), []).append(r)
# The fake serves gateway and delegated requests for a mode from one path;
# "good" is used by both kinds of target.
fake_by = {}
for f in fake:
    fake_by.setdefault(f["mode"], []).append(f)

fails = []
def check(name, cond, got):
    print(("ok  " if cond else "FAIL") + f" {name}: {got}")
    if not cond:
        fails.append(name)

# 1. Exact agreement with the fake's log.
for mode, targets in [("good", ["gateway:good", "delegated:good"]), ("lag4", ["gateway:lag4"]), ("flaky", ["gateway:flaky"]),
                      ("slow300", ["gateway:slow300"]), ("corrupt", ["gateway:corrupt"]), ("down", ["delegated:down"])]:
    served = fake_by.get(mode, [])
    tool = [r for tg in targets for r in by.get(tg, [])]
    check(f"{mode}: one tool row per request the fake answered", len(tool) == len(served), (len(tool), len(served)))
    ok200 = sum(f["status"] == "200" for f in served)
    tool_ok = sum(r["ok"] == "1" for r in tool)
    if mode == "corrupt":
        check("corrupt: every record served was rejected", tool_ok == 0 and ok200 == len(tool), (tool_ok, ok200))
    else:
        check(f"{mode}: tool successes == 200s served", tool_ok == ok200, (tool_ok, ok200))
    for code in ("502", "503"):
        n = sum(f["status"] == code for f in served)
        m = sum(r["error"] == f"http {code}" for r in tool)
        if n or m:
            check(f"{mode}: tool 'http {code}' rows == {code}s served", n == m, (m, n))

# 2. Latency: what the tool measured is the fake's handling time plus a
# little transport, never less.
for mode, tg in [("slow300", "gateway:slow300"), ("lag4", "gateway:lag4")]:
    tool_ms = statistics.median(int(r["latency_ms"]) for r in by[tg] if r["ok"] == "1")
    fake_ms = statistics.median(int(f["ms"]) for f in fake_by[mode] if f["status"] == "200")
    check(f"{mode}: tool median latency = fake median + 0-150 ms", fake_ms <= tool_ms <= fake_ms + 150, (tool_ms, fake_ms))
check("slow300: fake really waited 300 ms", min(int(f["ms"]) for f in fake_by["slow300"]) >= 300, min(int(f["ms"]) for f in fake_by["slow300"]))

# 3. The summary reports each fault.
g, l, c, d = t["gateway:good"], t["gateway:lag4"], t["gateway:corrupt"], t["delegated:down"]
check("good: everything resolves", g["resolved_pct"] == 100.0, g["resolved_pct"])
check("good: every regular probe is fresh", g["fresh_pct"] == 100.0, g["fresh_pct"])
check("good: all 6 updates seen", (g["updates"], g["updates_never_seen"]) == (6, 0), (g["updates"], g["updates_never_seen"]))
check("good: propagation within the first follow-ups (<= 2.5 s)", g["propagation_max_ms"] <= 2500, g["propagation_max_ms"])
check("lag4: still resolves", l["resolved_pct"] == 100.0, l["resolved_pct"])
# The fake starts its 4 s clock when it first sees the new record (at the
# first follow-up, about 1 s after the update), and the tool notices at the
# next probe (1 s spacing): 5-7 s, 8 s allowed for a slow round.
check("lag4: propagation 4-8 s and well above good's", 4000 <= l["propagation_p50_ms"] and l["propagation_max_ms"] <= 8000
      and l["propagation_p50_ms"] > g["propagation_max_ms"] + 2000,
      (l["propagation_p50_ms"], l["propagation_max_ms"]))
check("lag4: regular probes during the lag are counted as stale", l["fresh_pct"] < 100.0, l["fresh_pct"])
flaky_regular = [r for r in by["gateway:flaky"] if r["kind"] == "probe"]
expect = 100.0 * sum(r["ok"] == "1" for r in flaky_regular) / len(flaky_regular)
check("flaky: resolved % matches its regular rows", abs(t["gateway:flaky"]["resolved_pct"] - expect) < 1e-9 and 0 < expect < 100, (t["gateway:flaky"]["resolved_pct"], expect))
check("corrupt: nothing resolves, rejected as invalid", c["resolved_pct"] == 0.0 and all(k.startswith("invalid record") for k in c["errors"]), list(c["errors"]))
check("corrupt: updates never seen", c["updates_never_seen"] == c["updates"] == 6, c["updates_never_seen"])
check("down: nothing resolves, all http 503", d["resolved_pct"] == 0.0 and list(d["errors"]) == ["http 503"], d["errors"])
check("publishes counted, none failed", (summary["publishes"], summary["failed_publishes"]) == (6, 0), (summary["publishes"], summary["failed_publishes"]))
check("republishes happened, none failed", summary["republishes"] >= 3 and summary["failed_republishes"] == 0, (summary["republishes"], summary["failed_republishes"]))
# 4. Regular rounds kept their schedule through the follow-up windows: a
# 34 s run with a 4 s interval has rounds at 0, 4, ..., 32 s, so 9 rounds,
# each probing 3 pins.
n_regular = sum(1 for r in by["gateway:good"] if r["kind"] == "probe")
check("9 regular rounds x 3 pins, follow-ups did not pause them", n_regular == 27 and g["probes"] == 27, (n_regular, g["probes"]))
sys.exit(1 if fails else 0)
