#!/usr/bin/env python3
"""How the cost of an unpin grows with what the node already pins.

  python3 -I scripts/bench/unpin_cost.py --bin target/release --out docs/bench/unpin/after.json

Starts a fresh kunai-server and a fresh offline Kubo, fills the node with
pins of small distinct repositories, and at each size in --sizes publishes,
updates and unpins a few more pins of the same shape, recording the time and
the time spent in Kubo calls. It also times Kubo's block/rm on its own, with no
timeout, for 1, 10 and 100 blocks nothing pins, and Kubo's repo/gc on the same
node with as many garbage blocks, together with how long other Kubo calls
take when they are made just after a collection starts.

The runs in docs/bench/unpin and unpin-queue are of protocol 1's public pins;
now every pin is encrypted. KUNAI_KUBO_CONTAINER, KUNAI_KUBO_RPC_PORT and
KUNAI_KUBO_GW_PORT move Kubo, as in scripts/kubo-offline.sh.
"""
import argparse
import json
import os
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import threading
import time
import urllib.request

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
ap = argparse.ArgumentParser()
ap.add_argument("--bin", default=os.path.join(ROOT, "target/release"))
ap.add_argument("--out", required=True)
ap.add_argument("--work", required=True, help="working directory, emptied first")
ap.add_argument("--sizes", default="20,100", help="pins on the node when measuring")
ap.add_argument("--files", type=int, default=200, help="files per repository")
ap.add_argument("--runs", type=int, default=3)
ap.add_argument("--only-kubo", action="store_true", help="only Kubo's block/rm and repo/gc")
A = ap.parse_args()
PORT = 18472
BASE = f"http://127.0.0.1:{PORT}"
KUBO = "http://127.0.0.1:" + os.environ.get("KUNAI_KUBO_RPC_PORT", "5001")
BIN = os.path.abspath(A.bin)
WORK = os.path.abspath(A.work)
ENV = {k: v for k, v in os.environ.items() if not k.startswith("KUNAI_")}
ENV.update(NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
serial = 0


def stats():
    op = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    return json.load(op.open(BASE + "/api/v1/stats", timeout=60))


def health():
    op = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    return json.load(op.open(BASE + "/healthz", timeout=60))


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


def kunai(*args, wait=True):
    env = dict(ENV, KUNAI_INSTANCE=BASE, KUNAI_CONFIG_DIR=os.path.join(WORK, "cli"))
    a, t = stats(), time.perf_counter()
    r = subprocess.run([os.path.join(BIN, "kunai"), "--json", *args], env=env, capture_output=True, text=True)
    secs = time.perf_counter() - t
    if r.returncode:
        raise RuntimeError(f"kunai {args}: {r.stderr[-2000:]}")
    if not wait:
        return json.loads(r.stdout), None
    # Work left running after the answer. A server with a queue for Kubo
    # says when it is empty, and when the removed blocks were collected.
    # Without one: until Kubo has been quiet for a while.
    h = health()
    if "kubo_queue" in h:
        while h["kubo_queue"]["depth"]:
            time.sleep(0.02)
            h = health()
        done = time.perf_counter() - t
        while h["kubo_gc"]["oldest_removal_secs"] is not None:
            time.sleep(0.02)
            h = health()
        collected = round(time.perf_counter() - t, 4)
        b = stats()
        calls = {k: {"calls": v["calls"] - a["kubo"].get(k, {}).get("calls", 0), "secs": round(v["secs"] - a["kubo"].get(k, {}).get("secs", 0), 4)} for k, v in b["kubo"].items()}
        return json.loads(r.stdout), {"secs": round(secs, 4), "until_kubo_done": round(max(done, secs), 4), "until_collected": collected, "kubo": {k: v for k, v in calls.items() if v["calls"]}}
    b, since = stats(), time.perf_counter()
    while time.perf_counter() - since < 1.5:
        time.sleep(0.05)
        n = stats()
        if n["kubo_calls"] != b["kubo_calls"]:
            b, since = n, time.perf_counter()
    done = since - t
    calls = {k: {"calls": v["calls"] - a["kubo"].get(k, {}).get("calls", 0), "secs": round(v["secs"] - a["kubo"].get(k, {}).get("secs", 0), 4)} for k, v in b["kubo"].items()}
    return json.loads(r.stdout), {"secs": round(secs, 4), "until_kubo_done": round(max(done, secs), 4), "kubo": {k: v for k, v in calls.items() if v["calls"]}}


def kubo_rm(count):
    """Seconds block/rm takes for this many fresh, unpinned blocks."""
    global serial
    cids = []
    for _ in range(count):
        serial += 1
        cids.append(subprocess.run(["curl", "-sf", "--noproxy", "*", "-X", "POST", "-F", f"data=block {serial};type=application/octet-stream",
                                    KUBO + "/api/v0/block/put?cid-codec=raw"], check=True, capture_output=True, text=True).stdout)
    q = "&".join("arg=" + json.loads(c)["Key"] for c in cids)
    t = time.perf_counter()
    subprocess.run(["curl", "-sf", "--noproxy", "*", "-X", "POST", f"{KUBO}/api/v0/block/rm?force=true&{q}"], check=True, capture_output=True)
    return round(time.perf_counter() - t, 4)


def rpc(path, data=None):
    """One Kubo call: its answer and the seconds it took."""
    body, headers = None, {}
    if data is not None:
        body = b'--b\r\nContent-Disposition: form-data; name="file"; filename="data"\r\nContent-Type: application/octet-stream\r\n\r\n' + data + b"\r\n--b--\r\n"
        headers = {"Content-Type": "multipart/form-data; boundary=b"}
    op = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    t = time.perf_counter()
    r = op.open(urllib.request.Request(KUBO + "/api/v0/" + path, data=body or b"", headers=headers, method="POST"), timeout=3600).read()
    return r, time.perf_counter() - t


def put(pin=False):
    """A fresh block of one small file."""
    global serial
    serial += 1
    k = json.loads(rpc("block/put?cid-codec=raw", b"block %d" % serial)[0])["Key"]
    if pin:
        rpc(f"pin/add?recursive=false&arg={k}")
    return k


def probes(delay):
    """Seconds each kind of call takes, each on its own thread, `delay` after now."""
    kept, extra, root = put(True), put(True), put()
    serial_data = b"probe %d" % time.time_ns()
    calls = {
        "block/put": lambda: rpc("block/put?cid-codec=raw", serial_data),
        "pin/add": lambda: rpc(f"pin/add?recursive=false&arg={root}"),
        "pin/rm": lambda: rpc(f"pin/rm?arg={extra}"),
        "pin/ls": lambda: rpc(f"pin/ls?type=direct&arg={kept}"),
        "block/get": lambda: rpc(f"block/get?offline=true&arg={kept}"),
    }
    out = {}

    def one(name, f):
        time.sleep(delay)
        t = time.perf_counter()
        try:
            f()
            out[name] = round(time.perf_counter() - t, 4)
        except OSError as e:
            out[name] = f"failed after {time.perf_counter() - t:.4f} s: {e}"
    ts = [threading.Thread(target=one, args=c) for c in calls.items()]
    return ts, out


def kubo_gc(count):
    """repo/gc with `count` garbage blocks, and other calls made meanwhile."""
    # `root` of the last probes may be garbage too: start from a clean node.
    rpc("repo/gc")
    idle_t, idle = probes(0)
    for t in idle_t:
        t.start()
    for t in idle_t:
        t.join()
    rpc("repo/gc")
    ts, during = probes(0.02)
    for _ in range(count):
        put()
    for t in ts:
        t.start()
    r, secs = rpc("repo/gc")
    for t in ts:
        t.join()
    return {"secs": round(secs, 4), "removed": len(r.splitlines()), "other_calls_idle": idle, "other_calls_during": during}


def main():
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))  # clean up all the same
    shutil.rmtree(WORK, ignore_errors=True)
    os.makedirs(WORK)
    subprocess.run([os.path.join(ROOT, "scripts/kubo-offline.sh"), "start"], check=True, stdout=subprocess.DEVNULL)
    big = {f"KUNAI_RATE_{w}_{k}": "100000000000" for w in ("IP", "PIN") for k in ("BURST", "PER_MIN", "BYTES_BURST", "BYTES_PER_MIN")}
    env = dict(ENV, **big, KUNAI_RATE_IP_UPLOAD_BURST="100000000000", KUNAI_RATE_IP_UPLOAD_PER_HOUR="100000000000", KUNAI_DATA=os.path.join(WORK, "data"),
               KUNAI_BIND=f"127.0.0.1:{PORT}", KUNAI_PUBLIC_URL=BASE, KUNAI_STATS="true", RUST_LOG="warn", KUNAI_KUBO_API=KUBO, KUNAI_KUBO_OFFLINE="true",
               # A collection after every operation, to time each one.
               KUNAI_KUBO_GC_MIN_GAP_SECS="0")
    # A server left over from another run would answer in place of ours.
    with socket.socket() as probe:
        if probe.connect_ex(("127.0.0.1", PORT)) == 0:
            sys.exit(f"port {PORT} is in use")
    log = open(os.path.join(WORK, "server.log"), "wb")
    srv = subprocess.Popen([os.path.join(BIN, "kunai-server"), "serve"], env=env, stdout=log, stderr=log)
    out = {"queue": None, "files_per_repository": A.files, "runs": A.runs, "started": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "sizes": {}}
    try:
        for _ in range(100):
            try:
                stats()
                break
            except OSError:
                time.sleep(0.1)
        out["queue"] = "kubo_queue" in health()
        have = 0
        for size in map(int, A.sizes.split(",")):
            while have < size:
                have += 1
                kunai("publish", tree(), wait=have == size)
            res = out["sizes"][str(size)] = {"publish": [], "update": [], "unpin_pin": []}
            for _ in range(0 if A.only_kubo else A.runs):
                d = tree()
                pin, s = kunai("publish", d)
                res["publish"].append(s)
                with open(os.path.join(d, "d0/f0.txt"), "a") as f:
                    f.write("changed\n")
                res["update"].append(kunai("update", pin["pin"], d)[1])
                res["unpin_pin"].append(kunai("unpin", pin["pin"])[1])
            raw = out.setdefault("kubo_block_rm", {})[str(size)] = {str(n): [kubo_rm(n) for _ in range(3 if n < 100 else 1)] for n in (1, 10, 100) if n * size <= 10000}
            print(f"{size:5} pins  Kubo block/rm alone, blocks: seconds  {raw}", flush=True)
            stat = json.loads(rpc("repo/stat")[0])
            gc = out.setdefault("kubo_gc", {})[str(size)] = {"blocks_on_node": stat["NumObjects"], **{str(n): [kubo_gc(n) for _ in range(3)] for n in (0, 1, 100, 1000)}}
            for n in ("0", "1", "100", "1000"):
                print(f"{size:5} pins  {stat['NumObjects']} blocks, repo/gc of {n}: {[x['secs'] for x in gc[n]]}  meanwhile {gc[n][1]['other_calls_during']}  idle {gc[n][1]['other_calls_idle']}", flush=True)
            for op, s in res.items():
                if not s:
                    continue
                k = statistics.median(sum(v["secs"] for v in x["kubo"].values()) for x in s)
                rm = statistics.median(x["kubo"].get("block/rm", {}).get("calls", 0) for x in s)
                print(f"{size:5} pins  {op:10} {statistics.median(x['secs'] for x in s):.3f} s, all done {statistics.median(x['until_kubo_done'] for x in s):.3f} s, in Kubo {k:.3f} s, {rm:.0f} block/rm calls, collected {statistics.median(x.get('until_collected', 0) for x in s):.3f} s", flush=True)
    finally:
        srv.terminate()
        srv.wait()
        subprocess.run([os.path.join(ROOT, "scripts/kubo-offline.sh"), "stop"], check=False)
    os.makedirs(os.path.dirname(os.path.abspath(A.out)), exist_ok=True)
    with open(A.out, "w") as f:
        json.dump(out, f, indent=1, sort_keys=True)
        f.write("\n")


main()
