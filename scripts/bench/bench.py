#!/usr/bin/env python3
"""The benchmark harness behind scripts/bench.sh. It runs every operation
of docs/performance.md several times through the real binaries (kunai, git
with git-remote-kunai, kunai-server) and writes one JSON file per
repository: every sample, not only the summary.

Run it through scripts/bench.sh, which builds the binaries and fetches the
snapshots. Files of the snapshots are only ever read and copied.

There is one kind of pin (protocol 2), so an operation is measured for whoever
does it. The cell `owner` has every operation, done with the seed that made the
pin. The cell `share` has the ones somebody with a share link can do (clone,
fetch, get and the two page latencies), on a machine with no seed. Results of
sessions 3 and 4 have the cells `public` and `private` of protocol 1; `owner`
is what compares with `private`.

KUNAI_KUBO_CONTAINER, KUNAI_KUBO_RPC_PORT and KUNAI_KUBO_GW_PORT move Kubo, as
in scripts/kubo-offline.sh.
"""
import argparse
import json
import os
import random
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.request

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
TICK = os.sysconf("SC_CLK_TCK")

ap = argparse.ArgumentParser()
ap.add_argument("--snapshot", required=True, help="directory with the snapshot's files (no .git)")
ap.add_argument("--name", required=True)
ap.add_argument("--source", default="", help="URL@commit, recorded in the result")
ap.add_argument("--out", required=True, help="JSON file to write")
ap.add_argument("--label", default="run")
ap.add_argument("--runs", type=int, default=5)
ap.add_argument("--latency-runs", type=int, default=200)
ap.add_argument("--no-share", action="store_true", help="leave out reading through a share link")
ap.add_argument("--transfers", default="default", help="comma-separated: default, stream, per-block")
ap.add_argument("--skip-git", action="store_true", help="leave out the git baseline")
ap.add_argument("--only", default="", help="comma-separated operations to run")
ap.add_argument("--no-kubo", action="store_true")
ap.add_argument("--instance", default="", help="measure this running instance instead of starting one (no server-side numbers)")
ap.add_argument("--bin", default="", help="directory of the binaries to measure (default: target/release)")
ap.add_argument("--server-env", action="append", default=[], help="KEY=VALUE for the server; repeatable")
ap.add_argument("--work", default="", help="working directory (default: a temporary one)")
A = ap.parse_args()
BIN = os.path.abspath(A.bin) if A.bin else os.path.join(ROOT, "target/release")
ONLY = set(filter(None, A.only.split(",")))
KUBO = not A.no_kubo and not A.instance
WORK = tempfile.mkdtemp(prefix="kunai-bench-", dir=A.work or None)
PORT, GIT_PORT = 18470, 18471
KUBO_NAME = os.environ.get("KUNAI_KUBO_CONTAINER", "kunai-kubo-test")
KUBO_RPC = "http://127.0.0.1:" + os.environ.get("KUNAI_KUBO_RPC_PORT", "5001")


def want(op):
    return not ONLY or op in ONLY


def log(*a):
    print(time.strftime("%H:%M:%S"), *a, file=sys.stderr, flush=True)


# ---------------------------------------------------------------- processes

GIT_ENV = {
    "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_TERMINAL_PROMPT": "0",
    "GIT_AUTHOR_NAME": "bench", "GIT_AUTHOR_EMAIL": "bench@example.test",
    "GIT_COMMITTER_NAME": "bench", "GIT_COMMITTER_EMAIL": "bench@example.test",
    # No background maintenance during or after a measured command.
    "GIT_CONFIG_COUNT": "2", "GIT_CONFIG_KEY_0": "gc.auto", "GIT_CONFIG_VALUE_0": "0",
    "GIT_CONFIG_KEY_1": "maintenance.auto", "GIT_CONFIG_VALUE_1": "false",
}


def base_env():
    e = {k: v for k, v in os.environ.items() if not k.startswith(("KUNAI_", "GIT_"))}
    e.update(GIT_ENV, PATH=BIN + ":" + os.environ["PATH"], KUNAI_CONFIG_DIR=os.path.join(WORK, "cli"))
    # Loopback requests never go through a proxy.
    e["NO_PROXY"] = e["no_proxy"] = "127.0.0.1,localhost"
    return e


def run(args, cwd=None, env=None, check=True):
    """Run a command; returns (stdout, wall seconds, client CPU seconds, client peak KiB)."""
    with tempfile.TemporaryFile(dir=WORK) as o, tempfile.TemporaryFile(dir=WORK) as er:
        t = time.perf_counter()
        p = subprocess.Popen(args, cwd=cwd, env=env or base_env(), stdin=subprocess.DEVNULL, stdout=o, stderr=er)
        _, st, ru = os.wait4(p.pid, 0)
        wall = time.perf_counter() - t
        p.returncode = os.waitstatus_to_exitcode(st)
        o.seek(0)
        er.seek(0)
        out, err = o.read().decode("utf-8", "replace"), er.read().decode("utf-8", "replace")
    if check and p.returncode != 0:
        raise RuntimeError(f"{' '.join(args)[:300]} exited {p.returncode}:\n{err[-3000:]}")
    return out, wall, ru.ru_utime + ru.ru_stime, ru.ru_maxrss // (1024 if sys.platform == "darwin" else 1)


def git(cwd, *args):
    return run(["git", *args], cwd=cwd)[0].strip()


def ps(pid, what):
    return subprocess.run(["ps", "-o", what + "=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()


# Without /proc (macOS) CPU time comes from ps, the peak is the memory at the
# moment it is asked for, and what runs in Docker's machine is not seen.
PROC = os.path.isdir("/proc/self")


def proc_cpu(pid):
    if not PROC:
        t = 0.0
        for part in (ps(pid, "time") or "0").replace("-", ":").split(":"):
            t = t * 60 + float(part)
        return t
    with open(f"/proc/{pid}/stat") as f:
        v = f.read().rsplit(")", 1)[1].split()
    return (int(v[11]) + int(v[12])) / TICK


def proc_peak(pid):
    if not PROC:
        return int(ps(pid, "rss") or 0)
    with open(f"/proc/{pid}/status") as f:
        for line in f:
            if line.startswith("VmHWM"):
                return int(line.split()[1])
    return 0


def reset_peak(pid):
    if not PROC:
        return
    with open(f"/proc/{pid}/clear_refs", "w") as f:
        f.write("5")


def get_json(url):
    op = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    return json.load(op.open(url, timeout=30))


def du(path):
    """(allocated bytes, apparent bytes, files) below a path."""
    alloc = size = n = 0
    for d, _, files in os.walk(path):
        for f in files:
            st = os.lstat(os.path.join(d, f))
            alloc += st.st_blocks * 512
            size += st.st_size
            n += 1
    return {"allocated": alloc, "apparent": size, "files": n}


# ---------------------------------------------------------------- the instance

# Limits are raised by configuration, not switched off: the defaults pace a
# client over minutes, and this harness repeats each operation back to back
# from one address. docs/performance.md reports what the defaults cost.
SERVER_CONFIG = {
    "KUNAI_RATE_IP_BURST": "1000000", "KUNAI_RATE_IP_PER_MIN": "1000000",
    "KUNAI_RATE_PIN_BURST": "1000000", "KUNAI_RATE_PIN_PER_MIN": "1000000",
    "KUNAI_RATE_IP_BYTES_BURST": "10000000000", "KUNAI_RATE_IP_BYTES_PER_MIN": "10000000000",
    "KUNAI_RATE_PIN_BYTES_BURST": "10000000000", "KUNAI_RATE_PIN_BYTES_PER_MIN": "10000000000",
    "KUNAI_RATE_IP_UPLOAD_BURST": "100000000000", "KUNAI_RATE_IP_UPLOAD_PER_HOUR": "100000000000",
    "KUNAI_RATE_LINK_BURST": "1000000", "KUNAI_RATE_LINK_PER_MIN": "1000000",
    "KUNAI_REQUEST_TIMEOUT_SECS": "60",
}
PLANS = """default = "bench"
[plans.bench]
file_size = "1 GiB"
files_per_version = 200000
bytes_per_version = "8 GiB"
live_bytes_per_pin = "64 GiB"
upload_burst = "64 GiB"
upload_per_hour = "64 GiB"
[unclaimed]
pins_per_address_per_day = "unlimited"
bytes_per_address_per_day = "unlimited"
total_bytes = "unlimited"
"""


class Server:
    """A fresh instance (and a fresh offline Kubo) in its own directory."""

    def __init__(self):
        self.p = None
        self.base = A.instance or f"http://127.0.0.1:{PORT}"
        self.kubo_pid = None
        self.data = os.path.join(WORK, "data")
        if A.instance:
            return
        if KUBO:
            subprocess.run([os.path.join(ROOT, "scripts/kubo-offline.sh"), "start"], check=True, stdout=subprocess.DEVNULL)
            o = subprocess.run(["docker", "inspect", "-f", "{{.State.Pid}}", KUBO_NAME], check=True, capture_output=True, text=True).stdout
            self.kubo_pid = self.ipfs_pid(int(o)) if PROC else -1
        shutil.rmtree(self.data, ignore_errors=True)
        plans = os.path.join(WORK, "plans.toml")
        with open(plans, "w") as f:
            f.write(PLANS)
        e = base_env()
        e.update(SERVER_CONFIG, KUNAI_DATA=self.data, KUNAI_BIND=f"127.0.0.1:{PORT}", KUNAI_OPERATOR_BIND=f"127.0.0.1:{PORT + 1}",
                 KUNAI_PUBLIC_URL=self.base,
                 KUNAI_PLANS=plans, KUNAI_STATS="true", RUST_LOG="warn")
        if KUBO:
            e.update(KUNAI_KUBO_API=KUBO_RPC, KUNAI_KUBO_OFFLINE="true")
        with socket.socket() as probe:  # a server left over would answer in place of ours
            if probe.connect_ex(("127.0.0.1", PORT)) == 0:
                raise RuntimeError(f"port {PORT} is in use")
        e.update(kv.split("=", 1) for kv in A.server_env)
        self.logf = open(os.path.join(WORK, "server.log"), "ab")
        self.p = subprocess.Popen([os.path.join(BIN, "kunai-server"), "serve"], env=e, stdout=self.logf, stderr=self.logf)
        for _ in range(100):
            try:
                get_json(self.base + "/healthz")
                return
            except OSError:
                time.sleep(0.1)
        raise RuntimeError("kunai-server did not start")

    @staticmethod
    def ipfs_pid(pid):
        """The daemon itself: the container's first process is tini."""
        try:
            with open(f"/proc/{pid}/task/{pid}/children") as f:
                kids = f.read().split()
            return int(kids[0]) if kids else pid
        except OSError:
            return pid

    def stop(self):
        if self.p:
            self.p.send_signal(signal.SIGTERM)
            self.p.wait()
            self.logf.close()
            self.p = None

    def snap(self):
        if not self.p:
            return None
        s = get_json(self.base + "/api/v1/stats")
        s["cpu_secs"] = proc_cpu(self.p.pid)
        s["kubo_cpu_secs"] = proc_cpu(self.kubo_pid) if (self.kubo_pid or 0) > 0 else 0
        return s

    def owed(self):
        """Operations queued for Kubo (servers before the queue: none)."""
        if not self.kubo_pid:
            return 0
        try:
            h = get_json(f"http://127.0.0.1:{PORT + 1}/healthz")
        except OSError:  # a server from before the operator's address
            h = get_json(self.base + "/healthz")
        return h.get("kubo_queue", {}).get("depth", 0)

    def disk(self):
        if A.instance:
            return None
        while self.owed():
            time.sleep(0.1)
        out = {"store": du(os.path.join(self.data, "store")), "index_bytes": sum(
            os.path.getsize(os.path.join(self.data, f)) for f in os.listdir(self.data) if f.startswith("kunai.db"))}
        if self.kubo_pid:
            o = subprocess.run(["docker", "exec", KUBO_NAME, "du", "-sk", "/data/ipfs"], capture_output=True, text=True, check=True).stdout
            out["kubo_allocated"] = int(o.split()[0]) * 1024
        out["total_allocated"] = out["store"]["allocated"] + out["index_bytes"] + out.get("kubo_allocated", 0)
        return out


class GitServer:
    def __init__(self):
        self.root = os.path.join(WORK, "git-server")
        os.makedirs(self.root, exist_ok=True)
        self.p = subprocess.Popen([sys.executable, "-I", os.path.join(ROOT, "scripts/bench/git_http.py"), str(GIT_PORT), self.root], env=base_env())
        self.base = f"http://127.0.0.1:{GIT_PORT}"
        for _ in range(100):
            try:
                self.snap()
                return
            except OSError:
                time.sleep(0.05)
        raise RuntimeError("the git server did not start")

    def fresh(self, name):
        d = os.path.join(self.root, name)
        shutil.rmtree(d, ignore_errors=True)
        git(None, "init", "-q", "--bare", "-b", "main", d)
        git(d, "config", "http.receivepack", "true")
        return f"{self.base}/{name}"

    def snap(self):
        return get_json(self.base + "/__stats")

    def stop(self):
        self.p.terminate()
        self.p.wait()


# ---------------------------------------------------------------- measuring

RESULT = {
    "protocol": 2, "name": A.name, "label": A.label, "source": A.source, "runs": A.runs, "kubo": KUBO, "instance": A.instance or "local",
    "commit": subprocess.run(["git", "describe", "--always", "--dirty", "--abbrev=12", "--exclude=*"], cwd=ROOT, capture_output=True, text=True).stdout.strip(),
    "cpus": os.cpu_count(), "git_version": subprocess.run(["git", "--version"], capture_output=True, text=True).stdout.strip(),
    "started": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "server_config": {**SERVER_CONFIG, **dict(kv.split("=", 1) for kv in A.server_env)}, "ops": {},
}


def record(cell, op, sample):
    RESULT["ops"].setdefault(cell, {}).setdefault(op, []).append(sample)


def save():
    os.makedirs(os.path.dirname(os.path.abspath(A.out)), exist_ok=True)
    with open(A.out + ".tmp", "w") as f:
        json.dump(RESULT, f, indent=1, sort_keys=True)
        f.write("\n")
    os.replace(A.out + ".tmp", A.out)


def settle(srv):
    """Wait for work an operation left running after its answer (the IPNS
    announcement, freed blocks) so the next one does not pay for it."""
    if not getattr(srv, "p", None) or not isinstance(srv, Server):
        return
    last = proc_cpu(srv.p.pid)
    for _ in range(100):
        time.sleep(0.15)
        cur = proc_cpu(srv.p.pid)
        if cur - last < 0.02:
            return
        last = cur


def diff(a, b):
    if isinstance(b, dict):
        return {k: diff((a or {}).get(k), v) for k, v in b.items() if diff((a or {}).get(k), v) not in (0, {}, None)}
    if isinstance(b, (int, float)) and not isinstance(b, bool):
        return round(b - (a or 0), 4)
    return None


def measure(srv, cell, op, args, cwd=None, env=None):
    settle(srv)
    before = srv.snap()
    owed = srv.owed() if isinstance(srv, Server) else 0
    if isinstance(srv, Server) and srv.p:
        reset_peak(srv.p.pid)
    try:
        out, wall, ccpu, cpeak = run(args, cwd=cwd, env=env)
    except RuntimeError as e:
        log(f"  {cell:22} {op:22} FAILED: {str(e)[-400:]}")
        record(cell, op, {"failed": str(e)[-1500:]})
        save()
        raise
    s = {"secs": round(wall, 4), "client_cpu_secs": round(ccpu, 3), "client_peak_kib": cpeak}
    if before is not None:
        peak = proc_peak(srv.p.pid) if isinstance(srv, Server) else None
        t = time.perf_counter()
        settle(srv)
        measure.settled = round(time.perf_counter() - t, 3)
        s["server"] = diff(before, srv.snap())
        s["server"].pop("max_rss_kib", None)
        # An operation starts whether or not Kubo has caught up with the
        # one before, as it would for a user.
        s["kubo_queue"] = {"before": owed, "after": srv.owed() if isinstance(srv, Server) else 0}
        if peak is not None:
            s["server"]["peak_kib"] = peak
    record(cell, op, s)
    sv = s.get("server", {})
    log(f"  {cell:22} {op:22} {wall:8.2f} s  client cpu {ccpu:6.2f}  server cpu {sv.get('cpu_secs', 0):6.2f}  requests {sv.get('requests', 0)}")
    save()
    return out


def summary(samples):
    v = [s["secs"] for s in samples if "secs" in s]
    return f"{statistics.median(v):.2f} s ({min(v):.2f} to {max(v):.2f}, {len(v)} runs)" if v else "failed"


# ---------------------------------------------------------------- the repository

def text_files(root):
    out = []
    for d, dirs, files in os.walk(root):
        dirs[:] = sorted(x for x in dirs if x != ".git")
        for f in sorted(files):
            p = os.path.join(d, f)
            if os.path.islink(p) or not 200 < os.path.getsize(p) < 200_000:
                continue
            with open(p, "rb") as h:
                if b"\0" in h.read(4096):
                    continue
            out.append(os.path.relpath(p, root))
    return out


def deep_directory(root):
    """The deepest directory; of several, the one with most entries."""
    best = (0, 0, "")
    for d, dirs, files in os.walk(root):
        dirs[:] = sorted(x for x in dirs if x != ".git")
        rel = os.path.relpath(d, root)
        depth = 0 if rel == "." else rel.count("/") + 1
        best = max(best, (depth, len(dirs) + len(files), rel))
    return best


def edit10(root, files, seed, count=10):
    rng = random.Random(f"{A.name}:{seed}")
    for p in rng.sample(files, count):
        with open(os.path.join(root, p), "ab") as f:
            f.write(f"\nbenchmark edit {seed}\n".encode())


def fresh_dir(name):
    d = os.path.join(WORK, name)
    if os.path.lexists(d):
        shutil.rmtree(d)
    return d


def raw_bytes(d):
    """Keep .gitattributes of the snapshot from converting line endings: an
    edit of ten files must be a change of ten files."""
    os.makedirs(os.path.join(d, ".git/info"), exist_ok=True)
    with open(os.path.join(d, ".git/info/attributes"), "w") as f:
        f.write("* -text -eol -ident -filter -working-tree-encoding\n")


def git_repo(name):
    """The snapshot as a git repository with one commit, packed."""
    d = fresh_dir(name)
    shutil.copytree(A.snapshot, d, symlinks=True)
    git(d, "init", "-q", "-b", "main")
    raw_bytes(d)
    git(d, "add", "-A", "-f")
    git(d, "commit", "-q", "-m", "snapshot")
    git(d, "repack", "-q", "-a", "-d")
    return d


def bench_git(files):
    gs = GitServer()
    try:
        src = git_repo("git-src")
        RESULT["git"] = {"working_tree": {"apparent": tree_bytes(src), "files": len(git(src, "ls-files").splitlines())}, "dot_git": du(os.path.join(src, ".git"))}
        for i in range(A.runs):
            url = gs.fresh("r.git")
            measure(gs, "git", "publish", ["git", "push", "-q", url, "main"], cwd=src)
        RESULT["git"]["server_repo_after_publish"] = du(os.path.join(gs.root, "r.git"))
        for i in range(A.runs):
            measure(gs, "git", "clone", ["git", "clone", "-q", "--depth", "1", url, fresh_dir("git-c")])
        git(src, "remote", "add", "origin", url)
        for i in range(A.runs):
            edit10(src, files, f"git{i}")
            git(src, "commit", "-q", "-a", "-m", f"edit {i}")
            measure(gs, "git", "push10", ["git", "push", "-q", "origin", "main"], cwd=src)
            measure(gs, "git", "fetch10", ["git", "fetch", "-q"], cwd=os.path.join(WORK, "git-c"))
        for i in range(A.runs):
            for k in range(10):
                edit10(src, files, f"gitmany{i}.{k}", 1)
                git(src, "commit", "-q", "-a", "-m", f"edit {i}.{k}")
            measure(gs, "git", "pushmany", ["git", "push", "-q", "origin", "main"], cwd=src)
        RESULT["git"]["server_repo_after_all"] = du(os.path.join(gs.root, "r.git"))
        shutil.rmtree(src)
        fresh_dir("git-c")
    finally:
        gs.stop()


def tree_bytes(root):
    return sum(os.lstat(os.path.join(d, f)).st_size for d, dirs, fs in os.walk(root) if "/.git" not in d[len(root):] for f in fs)


def bench_kunai(transfer, files, deep):
    cell, shared = [c if transfer == "default" else f"{c}/{transfer}" for c in ("owner", "share")]
    env = base_env()
    if transfer != "default":
        env["KUNAI_TRANSFER"] = transfer
    kunai = [os.path.join(BIN, "kunai"), "--json"]
    # Every file but .git, as in the runs of protocol 1. The secret scan runs
    # in full; what it finds is a warning.
    publish = [*kunai, "publish", "--include-all"]
    # Somebody with a link and no seed.
    guest = dict(env, KUNAI_CONFIG_DIR=os.path.join(WORK, "guest"))
    tree = fresh_dir("tree")
    shutil.copytree(A.snapshot, tree, symlinks=True)
    srv = None
    try:
        for i in range(A.runs if want("publish") else 1):
            if srv:
                srv.stop()
            srv = Server()
            env["KUNAI_INSTANCE"] = srv.base
            guest["KUNAI_INSTANCE"] = srv.base
            out = measure(srv, cell, "publish", [*publish, tree], env=env)
            if srv.kubo_pid:  # how far behind Kubo is, after the answer
                t = time.perf_counter()
                while srv.owed():
                    time.sleep(0.02)
                waited = RESULT["ops"][cell]["publish"][-1]["kubo_behind_secs"] = {"settling": measure.settled, "then": round(time.perf_counter() - t, 3)}
                log(f"  {cell:22} Kubo caught up {sum(waited.values()):.2f} s after the answer")
        p = json.loads(out)
        address, pin = p["address"], p["pin"]

        def share(pin):
            # The repositories hold test keys, which stop a link otherwise.
            return None if A.no_share else json.loads(run([*kunai, "share", "--expires", "never", "--allow-secrets", pin], env=env)[0])["link"]

        link = share(pin)
        settle(srv)
        RESULT.setdefault("disk", {})[cell] = {"after_publish": srv.disk()}
        if want("get"):
            for i in range(A.runs):
                measure(srv, cell, "get", [*kunai, "get", "-o", fresh_dir("got"), address], env=env)
                if link:
                    measure(srv, shared, "get", [*kunai, "get", "-o", fresh_dir("got"), link], env=guest)
            fresh_dir("got")
        if want("listing"):
            settle(srv)
            for c, l, e in ((cell, address, env), (shared, link, guest)):
                for what, path in (("page", ""), ("listing", deep)) if l else ():
                    a = [os.path.join(BIN, "kunai-latency"), "--link", l, "--path", path, "--what", what, "-n", str(A.latency_runs)]
                    r = json.loads(run(a, env=e)[0])
                    record(c, what, r)
                    log(f"  {c:22} {what:22} p50 {r['p50_ms']:.2f} ms  p95 {r['p95_ms']:.2f} ms  ({r['requests_each']} requests each)")
            save()
        # The CLI's update of a directory, before any clone: each update is
        # the whole directory again with ten more files changed.
        if want("update10"):
            for i in range(A.runs):
                edit10(tree, files, f"cli{i}")
                measure(srv, cell, "update10", [*kunai, "update", "--include-all", address, tree], env=env)
            # Back to a pin with one version for the clone.
            pin = json.loads(run([*publish, A.snapshot], env=env)[0])["pin"]
            link = share(pin)
        url = "kunai::" + srv.base + "/" + pin
        e = dict(env, KUNAI_SEED=run([*kunai, "key", "export"], env=env)[0].strip())
        a, b, c = (os.path.join(WORK, d) for d in ("k-a", "k-b", "k-c"))
        if want("clone") or want("push10") or want("fetch10") or want("pushmany"):
            for i in range(A.runs if want("clone") else 1):
                measure(srv, cell, "clone", ["git", "clone", "-q", url, fresh_dir("k-b")], env=e)
                if link:
                    measure(srv, shared, "clone", ["git", "clone", "-q", "kunai::" + link, fresh_dir("k-c")], env=guest)
        if want("push10") or want("fetch10") or want("pushmany"):
            fresh_dir("k-a")
            shutil.copytree(b, a, symlinks=True)
            raw_bytes(a)
            git(a, "update-index", "-q", "--refresh")
            for i in range(A.runs if want("push10") or want("fetch10") else 0):
                edit10(a, files, f"push{i}")
                git(a, "commit", "-q", "-a", "-m", f"edit {i}")
                measure(srv, cell, "push10", ["git", "push", "-q", "origin", "main"], cwd=a, env=e)
                measure(srv, cell, "fetch10", ["git", "fetch", "-q"], cwd=b, env=e)
                if link:
                    measure(srv, shared, "fetch10", ["git", "fetch", "-q"], cwd=c, env=guest)
            if (want("push10") or want("fetch10")) and any(git(a, "rev-parse", "HEAD") != git(d, "rev-parse", "origin/main") for d in ([b, c] if link else [b])):
                raise RuntimeError("the fetched commit is not the pushed one")
            for i in range(A.runs if want("pushmany") else 0):
                for k in range(10):
                    edit10(a, files, f"many{i}.{k}", 1)
                    git(a, "commit", "-q", "-a", "-m", f"edit {i}.{k}")
                measure(srv, cell, "pushmany", ["git", "push", "-q", "origin", "main"], cwd=a, env=e)
        settle(srv)
        RESULT["disk"][cell]["after_all"] = srv.disk()
        for d in ("k-a", "k-b", "k-c", "tree"):
            fresh_dir(d)
    finally:
        if srv:
            srv.stop()


def main():
    files = text_files(A.snapshot)
    depth, entries, deep = deep_directory(A.snapshot)
    n = sum(len(f) for _, _, f in os.walk(A.snapshot))
    RESULT["snapshot"] = {"files": n, "bytes": tree_bytes(A.snapshot), "deep_directory": {"path": deep, "depth": depth, "entries": entries}}
    log(f"{A.name}: {n} files, {RESULT['snapshot']['bytes'] / 1e6:.1f} MB; deep directory {deep} ({entries} entries)")
    failed = False
    try:
        if not A.skip_git:
            bench_git(files)
        for tr in A.transfers.split(","):
            try:
                bench_kunai(tr, files, deep)
            except RuntimeError as e:
                failed = True
                log(f"{tr} stopped: {e}")
    finally:
        RESULT["finished"] = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        save()
        if KUBO:
            subprocess.run([os.path.join(ROOT, "scripts/kubo-offline.sh"), "stop"], stdout=subprocess.DEVNULL)
        shutil.rmtree(WORK, ignore_errors=True)
    for cell, ops in RESULT["ops"].items():
        for op, s in ops.items():
            print(f"{A.name:8} {cell:20} {op:10} " + (summary(s) if op not in ("page", "listing") else f"p50 {s[0]['p50_ms']:.2f} ms, p95 {s[0]['p95_ms']:.2f} ms"))
    sys.exit(failed)


main()
