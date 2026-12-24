"""One large file through kunai: see scripts/big-load.sh, which runs this."""
import concurrent.futures, json, os, random, signal, sqlite3, subprocess, sys, threading, time, urllib.error, urllib.request

WORK, GIB, STORE = sys.argv[1], float(sys.argv[2]), sys.argv[3]
SIZE = int(GIB * (1 << 30)) + 12_345
MIB = 1 << 20
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
KUNAI, SERVER = (os.path.join(ROOT, "target/release", n) for n in ("kunai", "kunai-server"))
PORT = int(os.environ.get("KUNAI_BIG_PORT", "8790"))
BASE = f"http://127.0.0.1:{PORT}"
DATA, FILE = os.path.join(WORK, "data"), os.path.join(WORK, "weights.bin")
MINIO = os.environ.get("KUNAI_MINIO_CONTAINER", "kunai-minio-test")
OUT, FAILED = {"file_bytes": SIZE, "store": STORE, "cpus": os.cpu_count()}, []


def say(*a):
    print(time.strftime("%H:%M:%S"), *a, file=sys.stderr, flush=True)


def env(**more):
    e = {k: v for k, v in os.environ.items() if not k.startswith("KUNAI_")}
    e.update(NO_PROXY="127.0.0.1", KUNAI_INSTANCE=BASE, KUNAI_CONFIG_DIR=os.path.join(WORK, "cli"), **more)
    return e


def ps(pid, what):
    return subprocess.run(["ps", "-o", what + "=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()


def cpu(pid):
    t = 0.0
    for part in (ps(pid, "time") or "0").replace("-", ":").split(":"):
        t = t * 60 + float(part)
    return t


def disk(path):
    return sum(os.lstat(os.path.join(d, f)).st_blocks * 512 for d, _, fs in os.walk(path) for f in fs)


def stats():
    return json.load(urllib.request.urlopen(BASE + "/api/v1/stats", timeout=30))


class Memory(threading.Thread):
    """The most memory the server had while this ran, looked at ten times a second."""

    def __init__(self, pid):
        super().__init__(daemon=True)
        self.pid, self.most, self.stop = pid, 0, threading.Event()
        self.was, self.first, self.last = stats()["bytes_in"], None, None
        self.start()

    def run(self):
        while not self.stop.wait(0.1):
            self.most = max(self.most, int(ps(self.pid, "rss") or 0) * 1024)
            now, t = stats()["bytes_in"], time.perf_counter()
            if now > self.was + MIB:
                self.first = self.first or t
                self.last = t
            self.was = now if self.first else self.was

    def peak(self):
        self.stop.set()
        self.join()
        return self.most


def minio_cpu():
    if STORE != "s3":
        return 0
    o = subprocess.run(["docker", "exec", MINIO, "cat", "/sys/fs/cgroup/cpu.stat"], capture_output=True, text=True).stdout.split()
    return int(o[1]) / 1e6 if len(o) > 1 else 0


def step(name, args, server, moved, out=subprocess.DEVNULL):
    """Run one command to its end; time, memory, CPU and traffic of everybody."""
    before, cs, cm, mem = stats(), cpu(server.pid), minio_cpu(), Memory(server.pid)
    t = time.perf_counter()
    p = subprocess.Popen(args, env=env(), stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.PIPE, cwd=WORK)
    err = p.stderr.read().decode()
    _, st, ru = os.wait4(p.pid, 0)
    wall = time.perf_counter() - t
    if st:
        raise SystemExit(f"{args}: {err}")
    after = stats()
    r = OUT[name] = {
        "secs": round(wall, 2), "mib_per_sec": round(moved / MIB / wall, 1),
        "server_received": after["bytes_in"] - before["bytes_in"], "server_sent": after["bytes_out"] - before["bytes_out"],
        "server_cpu_secs": round(cpu(server.pid) - cs, 1), "client_cpu_secs": round(ru.ru_utime + ru.ru_stime, 1), "store_cpu_secs": round(minio_cpu() - cm, 1),
        "server_peak_mib": round(mem.peak() / MIB, 1), "client_peak_mib": round(ru.ru_maxrss / (MIB if sys.platform == "darwin" else 1024), 1),
    }
    if mem.first:  # an upload: what came before the first block is reading and hashing
        r["secs_before_first_block"] = round(mem.first - t, 1)
        r["received_mib_per_sec"] = round(r["server_received"] / MIB / max(mem.last - mem.first, 0.1), 1)
    say(name, r)
    return r


def check(what, value, limit, unit=""):
    ok = value < limit
    OUT.setdefault("targets", {})[what] = {"value": value, "under": limit, "met": ok}
    say("met   " if ok else "MISSED", f"{what}: {value} {unit}(target: under {limit})")
    if not ok:
        FAILED.append(what)


def main():
    say(f"writing {SIZE} random bytes")
    with open(FILE, "wb") as f:
        left = SIZE
        while left:
            left -= f.write(os.urandom(min(left, 16 * MIB)))
    plans = os.path.join(WORK, "plans.toml")
    open(plans, "w").write('default = "any"\n[plans.any]\n[unclaimed]\nbytes_per_address_per_day = "unlimited"\ntotal_bytes = "unlimited"\n')
    e = env(KUNAI_DATA=DATA, KUNAI_BIND=f"127.0.0.1:{PORT}", KUNAI_PUBLIC_URL=BASE, KUNAI_PLANS=plans, KUNAI_STATS="true", RUST_LOG="warn",
            KUNAI_RATE_IP_UPLOAD_BURST="1e13", KUNAI_RATE_IP_UPLOAD_PER_HOUR="1e13", KUNAI_RATE_IP_BURST="100000", KUNAI_RATE_IP_PER_MIN="100000",
            KUNAI_RATE_IP_BYTES_BURST="1e13", KUNAI_RATE_IP_BYTES_PER_MIN="1e13", KUNAI_RATE_PIN_BYTES_BURST="1e13", KUNAI_RATE_PIN_BYTES_PER_MIN="1e13",
            KUNAI_RATE_PIN_BURST="100000", KUNAI_RATE_PIN_PER_MIN="100000", KUNAI_DISK_HIGH_WATER_PCT="99.5")
    if STORE == "s3":
        at = os.environ["KUNAI_TEST_S3"]
        e.update(KUNAI_BLOCKSTORE="s3", KUNAI_S3_BUCKET="big", KUNAI_S3_ENDPOINT=at, KUNAI_BLOCK_URL=at.replace("127.0.0.1", "big.localhost"))
    server = subprocess.Popen([SERVER, "serve"], env=e)
    try:
        for _ in range(100):
            try:
                stats()
                break
            except OSError:
                time.sleep(0.1)
        run(server)
    finally:
        server.send_signal(signal.SIGTERM)
        server.wait()
    print(json.dumps(OUT, indent=1))
    if FAILED:
        raise SystemExit("missed: " + ", ".join(FAILED))


def run(server):
    before = disk(DATA)
    # Cut in the middle, then the same command again.
    p = subprocess.Popen([KUNAI, "publish", FILE], env=env(), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    t = time.perf_counter()
    while stats()["bytes_in"] < SIZE * 0.4:
        if p.poll() is not None:
            raise SystemExit("the upload ended before it could be cut")
        time.sleep(0.02)
    p.send_signal(signal.SIGKILL)
    p.wait()
    last = -1
    while stats()["bytes_in"] != last:
        last = stats()["bytes_in"]
        time.sleep(1)
    held = staged()
    say(f"killed after {time.perf_counter() - t:.1f} s: {last} bytes received, {held} stored")
    r = step("resumed_upload", [KUNAI, "--json", "publish", FILE], server, SIZE - held, out=open(os.path.join(WORK, "first.json"), "wb"))
    again = r["server_received"] - (SIZE - held)
    OUT["resume"] = {"stored_at_kill": held, "sent_again": again}
    check("bytes sent again by a resumed upload, % of what was stored", round(100 * max(again, 0) / held, 3), 1)
    pin = json.load(open(os.path.join(WORK, "first.json")))["address"]

    # A whole upload, of the same bytes to a new pin: other keys, other blocks.
    OUT["unpin"] = unpin(pin)
    r = step("upload", [KUNAI, "--json", "publish", FILE], server, SIZE, out=open(os.path.join(WORK, "second.json"), "wb"))
    pin = json.load(open(os.path.join(WORK, "second.json")))["address"]
    link = f"{pin}/files/weights.bin"
    peaks = [r["server_peak_mib"]]

    r = step("download", [KUNAI, "get", link, "-o", os.path.join(WORK, "got.bin")], server, SIZE)
    same = subprocess.run(["cmp", FILE, os.path.join(WORK, "got.bin")]).returncode == 0
    OUT["download"]["identical"] = same
    if not same:
        FAILED.append("the file came back different")
    os.remove(os.path.join(WORK, "got.bin"))
    peaks.append(r["server_peak_mib"])
    if STORE == "s3":
        check("bytes the server sent for a kunai get, % of the file", round(100 * r["server_sent"] / SIZE, 4), 1)
        check("server disk growth, % of the file", round(100 * (disk(DATA) - before) / SIZE, 4), 1)
    check("server memory, MiB", max(peaks + [OUT["resumed_upload"]["server_peak_mib"]]), 512)

    random.seed(8)
    times = []
    with open(FILE, "rb") as f:
        for _ in range(30):
            at = random.randrange(SIZE - MIB)
            t = time.perf_counter()
            o = subprocess.run([KUNAI, "get", link, "--range", f"{at}-{at + MIB - 1}"], env=env(), capture_output=True)
            times.append(time.perf_counter() - t)
            f.seek(at)
            if o.stdout != f.read(MIB):
                raise SystemExit(f"wrong bytes at {at}: {o.stderr.decode()}")
    times.sort()
    OUT["range_secs"] = {"median": round(times[15], 3), "most": round(times[-1], 3)}
    check("1 MiB at a random offset, seconds (slowest of 30)", round(times[-1], 3), 1)


def unpin(link):
    """Remove a pin; how long until the block address serves none of its blocks."""
    pin = link.rsplit("/", 1)[1]
    c = sqlite3.connect(f"file:{DATA}/kunai.db?mode=ro", uri=True)
    cids = [r[0] for r in c.execute("SELECT cid FROM held WHERE pin = ?", (pin,))]
    c.close()
    at = os.environ["KUNAI_TEST_S3"].replace("127.0.0.1", "big.localhost") if STORE == "s3" else BASE

    def served(cid):
        try:
            return urllib.request.urlopen(urllib.request.Request(f"{at}/ipfs/{cid}", method="HEAD"), timeout=30).status == 200
        except urllib.error.HTTPError:
            return False

    if not cids or not all(map(served, cids[:20])):
        raise SystemExit("the pin's blocks are not served before the unpin")
    t = time.perf_counter()
    subprocess.run([KUNAI, "unpin", link], env=env(), check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    answered = time.perf_counter() - t
    # Blocks go in no order that is promised: ask for all, drop what is gone.
    with concurrent.futures.ThreadPoolExecutor(16) as pool:
        left, first = cids, None
        while left:
            left = [c for c, on in zip(left, pool.map(served, left)) if on]
            first = len(left) if first is None else first
    r = {"blocks": len(cids), "answered_secs": round(answered, 2), "served_just_after": first, "none_served_after_secs": round(time.perf_counter() - t, 2)}
    say("unpin", r)
    return r


def staged():
    """Bytes in the staged table: what the next `have` will report."""
    return index("SELECT coalesce(sum(size), 0) FROM staged")


def index(sql):
    c = sqlite3.connect(f"file:{DATA}/kunai.db?mode=ro", uri=True)
    try:
        return c.execute(sql).fetchone()[0]
    finally:
        c.close()


main()
