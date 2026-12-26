"""The measurements behind scripts/net-bench.sh, which starts this."""
import argparse, json, os, random, shutil, signal, socket, sqlite3, statistics, subprocess, sys, tempfile, time, urllib.request

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
ap = argparse.ArgumentParser()
ap.add_argument("--label", required=True)
ap.add_argument("--dir", required=True)
ap.add_argument("--bin", default=os.path.join(ROOT, "target/release"), help="kunai, git-remote-kunai, kunai-server and many-pins to measure")
ap.add_argument("--prepare-with", help="another build's programs, for what is not measured: a kunai before session 12 needs more than six minutes for an index of 10,000 pins")
ap.add_argument("--parts", default="pins,go,flask,big,load,panel")
ap.add_argument("--more", action="store_true", help="add to what was measured before, for builds that take turns")
ap.add_argument("--profiles", default="0,20,80", help="round trips in ms")
ap.add_argument("--stores", default="local,s3")
ap.add_argument("--runs", type=int, default=3)
ap.add_argument("--pins", default="100,10000", help="how many pins the panel has")
ap.add_argument("--server-env", action="append", default=[])
A = ap.parse_args()
TOOLS = os.path.join(ROOT, "target/release")
LOAD = next(p for p in (os.path.join(d, "kunai-load") for d in (A.bin, TOOLS)) if os.path.exists(p))
OUT = os.path.join(ROOT, "docs/bench/session-12", A.label + ".json")
WORK = tempfile.mkdtemp(prefix="net-", dir=os.path.join(A.dir, "work"))
PORT, FAR, S3, S3_FAR = 18500, 18510, 9100, 18520
MIB = 1 << 20
signal.signal(signal.SIGTERM, lambda *_: sys.exit("stopped"))  # so that what was started is ended
LIVE = []  # processes to end, whatever happens


def log(*a):
    print(time.strftime("%H:%M:%S"), *a, file=sys.stderr, flush=True)


def spawn(args, **kw):
    p = subprocess.Popen(args, stdin=subprocess.DEVNULL, **kw)
    LIVE.append(p)
    return p


def end(p):
    if p and p.poll() is None:
        p.send_signal(signal.SIGTERM)
        p.wait()


def waits(port, what, p):
    for _ in range(200):
        with socket.socket() as s:
            if s.connect_ex(("127.0.0.1", port)) == 0:
                return
        if p.poll() is not None:
            break
        time.sleep(0.05)
    raise SystemExit(f"{what} did not start")


def far(listen, target, ms):
    p = spawn([os.path.join(TOOLS, "kunai-far"), f"127.0.0.1:{listen}", f"127.0.0.1:{target}", str(ms)])
    waits(listen, "kunai-far", p)
    return p


def base_env(**more):
    e = {k: v for k, v in os.environ.items() if not k.startswith(("KUNAI_", "GIT_"))}
    e.update(PATH=A.bin + ":" + os.environ["PATH"], NO_PROXY="127.0.0.1,localhost", no_proxy="127.0.0.1,localhost", HOME=os.path.join(WORK, "home"),
             GIT_CONFIG_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0", GIT_AUTHOR_NAME="b", GIT_AUTHOR_EMAIL="b@example.test", GIT_COMMITTER_NAME="b",
             GIT_COMMITTER_EMAIL="b@example.test", GIT_CONFIG_COUNT="2", GIT_CONFIG_KEY_0="gc.auto", GIT_CONFIG_VALUE_0="0",
             GIT_CONFIG_KEY_1="maintenance.auto", GIT_CONFIG_VALUE_1="false", **more)
    return e


def cmd(args, env=None, cwd=None):
    """(output, seconds, peak MiB of the largest process, CPU seconds)"""
    with tempfile.TemporaryFile(dir=WORK) as o, tempfile.TemporaryFile(dir=WORK) as er:
        t = time.perf_counter()
        p = subprocess.Popen(args, env=env or base_env(), cwd=cwd, stdin=subprocess.DEVNULL, stdout=o, stderr=er)
        _, st, ru = os.wait4(p.pid, 0)
        wall = time.perf_counter() - t
        p.returncode = os.waitstatus_to_exitcode(st)
        o.seek(0), er.seek(0)
        out, err = o.read().decode("utf-8", "replace"), er.read().decode("utf-8", "replace")
    if p.returncode:
        raise SystemExit(f"{' '.join(args)[:300]} ended with {p.returncode}: {err[-3000:]}")
    return out, wall, ru.ru_maxrss // 1024, ru.ru_utime + ru.ru_stime


RATES = {f"KUNAI_RATE_{w}_{k}": "1000000000000" for w in ("IP", "PIN") for k in ("BURST", "PER_MIN", "BYTES_BURST", "BYTES_PER_MIN")}
RATES |= {f"KUNAI_RATE_{k}": "1000000000000" for k in ("IP_UPLOAD_BURST", "IP_UPLOAD_PER_HOUR", "LINK_BURST", "LINK_PER_MIN", "LINK_MISS_BURST", "LINK_MISS_PER_MIN")}
PLANS = """default = "bench"
[plans.bench]
file_size = "1 TiB"
files_per_version = 1000000000
bytes_per_version = "1000 TiB"
live_bytes_per_pin = "1000 TiB"
live_bytes_per_account = "1000 TiB"
upload_burst = "1000 TiB"
upload_per_hour = "1000 TiB"
grants_per_pin = 1000000000
[unclaimed]
pins_per_address_per_day = "unlimited"
bytes_per_address_per_day = "unlimited"
total_bytes = "unlimited"
unopened_days = "unlimited"
accounts_per_address_per_day = "unlimited"
"""


class Server:
    """A new instance on the given store, a round trip of `ms` away and its store as far from it."""
    made = 0

    def __init__(self, store, ms, base=None):
        Server.made += 1
        self.data, self.store, self.far = os.path.join(WORK, f"data{Server.made}"), store, []
        self.direct = f"http://127.0.0.1:{PORT}"
        self.base = base or (f"http://127.0.0.1:{FAR}" if ms else self.direct)
        os.makedirs(self.data)
        with open(os.path.join(WORK, "plans.toml"), "w") as f:
            f.write(PLANS)
        self.env = base_env(**RATES, KUNAI_DATA=self.data, KUNAI_BIND=f"127.0.0.1:{PORT}", KUNAI_OPERATOR_BIND=f"127.0.0.1:{PORT + 1}", KUNAI_PUBLIC_URL=self.base,
                            KUNAI_PLANS=os.path.join(WORK, "plans.toml"), KUNAI_STATS="true", RUST_LOG="warn", KUNAI_MAX_CONNECTIONS="4096",
                            KUNAI_MAX_CONNECTIONS_PER_IP="4096", KUNAI_MAX_STREAMS="1000", KUNAI_DISK_HIGH_WATER_PCT="99", KUNAI_REQUEST_TIMEOUT_SECS="600")
        if store == "s3":
            e = os.environ | {"AWS_ACCESS_KEY_ID": "kunaitest", "AWS_SECRET_ACCESS_KEY": "kunaitestsecret", "AWS_REGION": "us-east-1"}
            self.bucket = f"net{os.getpid()}-{Server.made}"
            subprocess.run([sys.executable, "-I", os.path.join(ROOT, "scripts/s3-bucket.py"), f"http://127.0.0.1:{S3}", self.bucket], env=e, check=True)
            if ms:
                self.far.append(far(S3_FAR, S3, ms))
            self.env.update({k: e[k] for k in ("AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_REGION")}, KUNAI_BLOCKSTORE="s3", KUNAI_S3_BUCKET=self.bucket,
                            KUNAI_S3_ENDPOINT=f"http://127.0.0.1:{S3_FAR if ms else S3}")
        self.env.update(kv.split("=", 1) for kv in A.server_env)
        self.log = open(os.path.join(WORK, "server.log"), "ab")
        self.p = spawn([os.path.join(A.bin, "kunai-server"), "serve"], env=self.env, stdout=self.log, stderr=self.log)
        waits(PORT, "kunai-server", self.p)
        if ms and not base:
            self.far.append(far(FAR, PORT, ms))

    def stats(self):
        o = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        return json.load(o.open(self.direct + "/api/v1/stats", timeout=60))

    def peak(self):
        with open(f"/proc/{self.p.pid}/status") as f:
            return next(int(l.split()[1]) // 1024 for l in f if l.startswith("VmHWM"))

    def stop(self):
        end(self.p)
        for p in self.far:
            end(p)
        shutil.rmtree(self.data, ignore_errors=True)
        if self.store == "s3":
            # A bucket of MinIO on this machine is a directory.
            shutil.rmtree(os.path.join(MINIO_DATA, self.bucket), ignore_errors=True)


MINIO_DATA = os.path.join(os.environ.get("TMPDIR", "/tmp"), "kunai-minio-test-9100", "data")
RESULT = {"label": A.label, "cells": {}}
if os.path.exists(OUT):
    with open(OUT) as f:
        RESULT = json.load(f)
RESULT.update(cpus=os.cpu_count(), git_version=subprocess.run(["git", "--version"], capture_output=True, text=True).stdout.strip())


def note(part, store, ms, what, sample):
    RESULT["cells"].setdefault(f"{store}/{ms}", {}).setdefault(part, {}).setdefault(what, []).append(sample)
    log(f"{store}/{ms:<3} {part:6} {what:16}", json.dumps(sample))


def save():
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT + ".tmp", "w") as f:
        json.dump(RESULT, f, indent=1, sort_keys=True)
        f.write("\n")
    os.replace(OUT + ".tmp", OUT)


def measure(s, part, store, ms, what, args, env=None, cwd=None):
    os.sync()
    time.sleep(0.3)
    a = s.stats()
    out, wall, peak, cpu = cmd(args, env, cwd)
    b = s.stats()
    note(part, store, ms, what, {"secs": round(wall, 3), "requests": b["requests"] - a["requests"], "up": b["bytes_in"] - a["bytes_in"],
                                 "down": b["bytes_out"] - a["bytes_out"], "client_mib": peak, "client_cpu": round(cpu, 2), "server_mib": s.peak()})
    return out


def fresh(name):
    d = os.path.join(WORK, name)
    shutil.rmtree(d, ignore_errors=True)
    return d


def cli(s):
    return base_env(KUNAI_INSTANCE=s.base, KUNAI_CONFIG_DIR=fresh("cli")), [os.path.join(A.bin, "kunai"), "--json"]


def stored(s):
    c = sqlite3.connect(os.path.join(s.data, "kunai.db"), timeout=30)
    n, size = c.execute("SELECT count(*), sum(size) FROM held").fetchone()
    c.close()
    root = os.path.join(MINIO_DATA, s.bucket) if s.store == "s3" else os.path.join(s.data, "store")
    disk = int(subprocess.run(["du", "-sk", root], capture_output=True, text=True).stdout.split()[0]) * 1024
    objects = 0
    for d, ds, fs in os.walk(root):
        objects += sum(1 for f in fs if f == "xl.meta") if s.store == "s3" else len(fs)
    return {"blocks": n, "bytes": size, "disk": disk, "objects": objects}


# ------------------------------------------------------------------- the parts

def pins(store, ms):
    s = Server(store, ms)
    env, kunai = cli(s)
    f = os.path.join(WORK, "note.md")
    for i in range(5 * A.runs):
        with open(f, "w") as h:
            h.write(f"# Note {i}\n\nA small text of a few lines.\n" * 10)
        out = measure(s, "pins", store, ms, "publish", [*kunai, "publish", f], env)
    a = json.loads(out)["address"]
    for i in range(A.runs):
        measure(s, "pins", store, ms, "get", [*kunai, "get", a], env)
    s.stop()


def text_files(root):
    out = []
    for d, dirs, files in os.walk(root):
        dirs.sort()
        for f in sorted(files):
            p = os.path.join(d, f)
            if os.path.islink(p) or not 200 < os.path.getsize(p) < 200_000:
                continue
            with open(p, "rb") as h:
                if b"\0" not in h.read(4096):
                    out.append(os.path.relpath(p, root))
    return out


def go(store, ms):
    src = os.path.join(A.dir, "snap/medium/files")
    files = text_files(src)
    s = None
    for i in range(A.runs if ms == 0 else 1):
        if s:
            s.stop()
        s = Server(store, ms)
        env, kunai = cli(s)
        out = measure(s, "go", store, ms, "publish", [*kunai, "publish", "--include-all", src], env)
    p = json.loads(out)
    note("go", store, ms, "stored", stored(s))
    for i in range(A.runs):
        measure(s, "go", store, ms, "get", [*kunai, "get", "-o", fresh("got"), p["address"]], env)
    if subprocess.run(["diff", "-r", "--no-dereference", src, os.path.join(WORK, "got")]).returncode:
        raise SystemExit("the files came back different")
    seed = cmd([*kunai, "key", "export"], env)[0].strip()
    for i in range(A.runs):
        measure(s, "go", store, ms, "clone", ["git", "clone", "-q", f"kunai::{s.base}/{p['pin']}", fresh("got")], env | {"KUNAI_SEED": seed})
    tree = fresh("tree")
    shutil.copytree(src, tree, symlinks=True)
    for i in range(A.runs):
        for q in random.Random(f"s12:{i}").sample(files, 10):
            with open(os.path.join(tree, q), "ab") as f:
                f.write(f"\nbenchmark edit {i}\n".encode())
        measure(s, "go", store, ms, "update10", [*kunai, "update", "--include-all", p["address"], tree], env)
    s.stop()
    fresh("got"), fresh("tree")


def flask(store, ms):
    bare = os.path.join(A.dir, "flask.git")
    shutil.rmtree(os.path.join(bare, "kunai"), ignore_errors=True)  # what the helper remembered of the run before
    s = Server(store, ms)
    env, _ = cli(s)
    kunai = os.path.join(A.bin, "kunai")
    cmd([kunai, "key", "new"], env)
    env["KUNAI_SEED"] = cmd([kunai, "key", "export"], env)[0].strip()
    url = cmd([kunai, "new"], env)[0].strip()
    measure(s, "flask", store, ms, "import", ["git", "--git-dir", bare, "push", "-q", url, "refs/heads/*:refs/heads/*", "refs/tags/*:refs/tags/*"], env)
    at = stored(s)
    raw = sqlite3.connect(os.path.join(s.data, "kunai.db"), timeout=30).execute("SELECT coalesce(sum(size), 0) FROM held WHERE cid LIKE 'bafkr%'").fetchone()[0]
    git = sum(os.path.getsize(os.path.join(bare, "objects/pack", f)) for f in os.listdir(os.path.join(bare, "objects/pack")) if f.endswith(".pack"))
    note("flask", store, ms, "stored", at | {"files": raw, "git": git, "times": round(at["bytes"] / git, 2)})
    for i in range(A.runs):
        measure(s, "flask", store, ms, "clone", ["git", "clone", "-q", "--mirror", url, fresh("mine")], env)
        measure(s, "flask", store, ms, "git clone", ["git", "clone", "-q", "--mirror", "file://" + bare, fresh("theirs")], env)
    refs = [subprocess.run(["git", "--git-dir", d, "show-ref"], capture_output=True, text=True).stdout for d in (os.path.join(WORK, "mine"), os.path.join(WORK, "theirs"))]
    if sorted(refs[0].split()) != sorted(refs[1].split()):
        raise SystemExit("the refs differ")
    for i in range(A.runs):
        measure(s, "flask", store, ms, "shallow", ["git", "clone", "-q", "--depth", "1", url, fresh("mine")], env)
    s.stop()
    fresh("mine"), fresh("theirs")


def big(store, ms):
    f = os.path.join(A.dir, "big.bin")
    if not os.path.exists(f) or os.path.getsize(f) != 1 << 30:
        r = random.Random(12)
        with open(f, "wb") as h:
            for _ in range(1024):
                h.write(r.randbytes(MIB))
    with open(f + ".new", "wb") as h, open(f, "rb") as o:
        h.write(o.read(5000)), h.write(random.Random(13).randbytes(1024))
        shutil.copyfileobj(o, h, 16 * MIB)
    s = Server(store, ms)
    env, kunai = cli(s)
    at = json.loads(measure(s, "big", store, ms, "publish", [*kunai, "publish", f], env))["address"]
    measure(s, "big", store, ms, "get", [*kunai, "get", f"{at}/files/big.bin", "-o", os.path.join(WORK, "got.bin")], env)
    if subprocess.run(["cmp", f, os.path.join(WORK, "got.bin")]).returncode:
        raise SystemExit("the file came back different")
    for i in range(A.runs):
        measure(s, "big", store, ms, "range 1 MiB", [*kunai, "get", f"{at}/files/big.bin", "--range", f"{(300 + i) * MIB + 17}-{(301 + i) * MIB + 16}", "-o", os.path.join(WORK, "got.bin")], env)
    d = fresh("one")
    os.makedirs(d)
    os.rename(f + ".new", os.path.join(d, "big.bin"))
    measure(s, "big", store, ms, "insert 1 KiB", [*kunai, "update", at, os.path.join(d, "big.bin")], env)
    s.stop()
    os.remove(os.path.join(WORK, "got.bin")), fresh("one")


def load(store, ms):
    for mix, clients in (("publish=1", "1,64"), ("link=1", "64"), ("link=60,block=20,publish=8,update=5,info=2,share=3,unpin=2", "256")):
        s = Server(store, ms)
        j = os.path.join(WORK, "load.json")
        cmd([LOAD, "--base", s.base, "--clients", clients, "--secs", "8", "--pins", "50", "--mix", mix, "--pid", str(s.p.pid), "--json", j, *(["--prepared", "34000"] if mix == "publish=1" else [])], base_env())
        for line in open(j):
            v = json.loads(line)
            if v["what"] in ("publish", "link", "unpin", "all"):
                if v["failed"]:
                    log("FAILED REQUESTS", v["failed"])
                name = f"{v['what']} x{v['clients']}" + (" mixed" if "," in mix else "")
                note("load", store, ms, name, {k: round(v[k], 1) for k in ("per_sec", "p50_ms", "p99_ms")} | {"failed": v["failed"]})
        os.remove(j)
        s.stop()


def panel(store, ms_list):
    """The app in a browser: the same instance at every distance."""
    for n in map(int, A.pins.split(",")):
        base = f"http://localhost:{FAR}"
        s = Server(store, 0, base=base)
        near = far(FAR, PORT, 0)
        env, kunai = cli(s)
        cmd([os.path.join(A.bin, "many-pins"), base, "0", str(n)], env)
        cmd([os.path.join(A.prepare_with or A.bin, "kunai"), *kunai[1:], "pins", "--rebuild"], env)
        with open(os.path.join(WORK, "read.md"), "w") as f:
            f.write("# A note to read\n\nWith `code` and **words**.\n" * 20)
        pin = json.loads(cmd([*kunai, "publish", os.path.join(WORK, "read.md")], env)[0])["address"]
        link = json.loads(cmd([*kunai, "share", "--expires", "never", pin], env)[0])["link"]
        end(near)
        for ms in ms_list:
            p = far(FAR, PORT, ms)
            time.sleep(1)
            out = cmd(["node", os.path.join(ROOT, "scripts/bench/panel.cjs"), base, os.path.join(WORK, "cli/seed"), link, str(A.runs)], base_env(NODE_PATH=os.environ["NODE_PATH"], PLAYWRIGHT_BROWSERS_PATH=os.environ.get("PLAYWRIGHT_BROWSERS_PATH", "")))[0]
            for line in out.splitlines():
                v = json.loads(line)
                note("panel", store, ms, v.pop("what") + ("" if v.pop("one", False) else f", {n} pins"), v)
            end(p)
        s.stop()
        save()


def main():
    parts, profiles, stores = A.parts.split(","), [int(x) for x in A.profiles.split(",")], A.stores.split(",")
    if "s3" in stores:
        subprocess.run([os.path.join(ROOT, "scripts/minio.sh"), "start"], check=True)
    os.makedirs(os.path.join(WORK, "home"))
    try:
        # A part that is measured again replaces what there was, but with --more.
        for store in stores:
            for ms in profiles:
                for part in parts if not A.more else []:
                    RESULT["cells"].setdefault(f"{store}/{ms}", {}).pop(part, None)
                for part in parts:
                    if part != "panel":
                        t = time.time()
                        {"pins": pins, "go": go, "flask": flask, "big": big, "load": load}[part](store, ms)
                        log(f"-- {part} on {store}/{ms}: {time.time() - t:.0f} s")
                        save()
        if "panel" in parts:
            panel(stores[0], profiles)
    finally:
        for p in LIVE:
            end(p)
        if "s3" in stores:
            subprocess.run([os.path.join(ROOT, "scripts/minio.sh"), "stop"])
        if sys.exc_info()[0]:
            with open(os.path.join(WORK, "server.log"), "rb") as f:
                sys.stderr.write(f.read()[-3000:].decode("utf-8", "replace"))
        shutil.rmtree(WORK, ignore_errors=True)


main()
