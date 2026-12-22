#!/usr/bin/env python3
"""How the cost of an unpin grows with what the node already pins.

  python3 -I scripts/bench/unpin_cost.py --bin target/release --out docs/bench/unpin/after.json

Starts a fresh kunai-server and a fresh offline Kubo, fills the node with
pins of small distinct repositories, and at each size in --sizes publishes,
updates and unpins a few more pins of the same shape, recording the time and
the time spent in Kubo calls.
"""
import argparse
import json
import os
import shutil
import statistics
import subprocess
import time
import urllib.request

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
ap = argparse.ArgumentParser()
ap.add_argument("--bin", default=os.path.join(ROOT, "target/release"))
ap.add_argument("--out", required=True)
ap.add_argument("--work", required=True, help="working directory, emptied first")
ap.add_argument("--sizes", default="20,200", help="pins on the node when measuring")
ap.add_argument("--files", type=int, default=200, help="files per repository")
ap.add_argument("--runs", type=int, default=5)
A = ap.parse_args()
PORT = 18472
BASE = f"http://127.0.0.1:{PORT}"
BIN = os.path.abspath(A.bin)
WORK = os.path.abspath(A.work)
ENV = {k: v for k, v in os.environ.items() if not k.startswith("KUNAI_")}
ENV.update(NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
serial = 0


def stats():
    op = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    return json.load(op.open(BASE + "/api/v1/stats", timeout=60))


def tree():
    """A directory of files no other tree has, 20 to a directory."""
    global serial
    serial += 1
    d = os.path.join(WORK, "tree")
    shutil.rmtree(d, ignore_errors=True)
    for i in range(A.files):
        p = os.path.join(d, f"d{i // 20}")
        os.makedirs(p, exist_ok=True)
        with open(os.path.join(p, f"f{i}.txt"), "w") as f:
            f.write(f"tree {serial} file {i}\n" * 20)
    return d


def kunai(*args):
    env = dict(ENV, KUNAI_INSTANCE=BASE, KUNAI_CONFIG_DIR=os.path.join(WORK, "cli"))
    a, t = stats(), time.perf_counter()
    r = subprocess.run([os.path.join(BIN, "kunai"), "--json", *args], env=env, capture_output=True, text=True)
    secs = time.perf_counter() - t
    if r.returncode:
        raise RuntimeError(f"kunai {args}: {r.stderr[-2000:]}")
    # Work left running after the answer.
    while True:
        b = stats()
        time.sleep(0.3)
        if stats()["kubo_calls"] == b["kubo_calls"]:
            break
    calls = {k: {"calls": v["calls"] - a["kubo"].get(k, {}).get("calls", 0), "secs": round(v["secs"] - a["kubo"].get(k, {}).get("secs", 0), 4)} for k, v in b["kubo"].items()}
    return json.loads(r.stdout), {"secs": round(secs, 4), "kubo": {k: v for k, v in calls.items() if v["calls"]}}


def main():
    shutil.rmtree(WORK, ignore_errors=True)
    os.makedirs(WORK)
    subprocess.run([os.path.join(ROOT, "scripts/kubo-offline.sh"), "start"], check=True, stdout=subprocess.DEVNULL)
    big = {f"KUNAI_RATE_{w}_{k}": "100000000000" for w in ("IP", "PIN") for k in ("BURST", "PER_MIN", "BYTES_BURST", "BYTES_PER_MIN")}
    env = dict(ENV, **big, KUNAI_RATE_IP_UPLOAD_BURST="100000000000", KUNAI_RATE_IP_UPLOAD_PER_HOUR="100000000000", KUNAI_DATA=os.path.join(WORK, "data"),
               KUNAI_BIND=f"127.0.0.1:{PORT}", KUNAI_PUBLIC_URL=BASE, KUNAI_STATS="true", RUST_LOG="warn", KUNAI_KUBO_API="http://127.0.0.1:5001", KUNAI_KUBO_OFFLINE="true")
    log = open(os.path.join(WORK, "server.log"), "wb")
    srv = subprocess.Popen([os.path.join(BIN, "kunai-server"), "serve"], env=env, stdout=log, stderr=log)
    out = {"files_per_repository": A.files, "runs": A.runs, "started": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "sizes": {}}
    try:
        for _ in range(100):
            try:
                stats()
                break
            except OSError:
                time.sleep(0.1)
        have = 0
        for size in map(int, A.sizes.split(",")):
            while have < size:
                kunai("publish", "--public", tree())
                have += 1
            res = out["sizes"][str(size)] = {"publish": [], "update": [], "unpin_pin": []}
            for _ in range(A.runs):
                d = tree()
                pin, s = kunai("publish", "--public", d)
                res["publish"].append(s)
                with open(os.path.join(d, "d0/f0.txt"), "a") as f:
                    f.write("changed\n")
                res["update"].append(kunai("update", pin["pin"], d)[1])
                res["unpin_pin"].append(kunai("unpin", pin["pin"])[1])
            for op, s in res.items():
                k = statistics.median(sum(v["secs"] for v in x["kubo"].values()) for x in s)
                rm = statistics.median(x["kubo"].get("block/rm", {}).get("calls", 0) for x in s)
                print(f"{size:5} pins  {op:10} {statistics.median(x['secs'] for x in s):.3f} s, in Kubo {k:.3f} s, {rm:.0f} block/rm calls", flush=True)
    finally:
        srv.terminate()
        srv.wait()
        subprocess.run([os.path.join(ROOT, "scripts/kubo-offline.sh"), "stop"], check=False)
    os.makedirs(os.path.dirname(os.path.abspath(A.out)), exist_ok=True)
    with open(A.out, "w") as f:
        json.dump(out, f, indent=1, sort_keys=True)
        f.write("\n")


main()
