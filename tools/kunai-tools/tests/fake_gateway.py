"""A gateway with known, deliberate faults, for checking that
kunai-ipns-measure reports what really happened.

It forwards IPNS record requests to a real (offline) Kubo gateway, with a
behaviour chosen by the first path segment:

  /good/...        pass through
  /lag<S>/...      serve a new record only S seconds after it first appears
  /flaky/...       every second request for a pin fails with 502
  /slow<MS>/...    wait MS milliseconds, then pass through
  /corrupt/...     flip one byte of the record (bad signature)
  /down/...        always 503

Both /<mode>/ipns/<name>?format=ipns-record (gateway) and
/<mode>/routing/v1/ipns/<name> (delegated routing) are served. GET /health
answers 200.

Every response is logged to <log> as CSV (ts_ms, mode, name, status,
handle_ms), the ground truth that the tool's numbers are checked against.

Usage: python3 -I fake_gateway.py <port> <upstream gateway URL> <log>
Standard library only.
"""
import re
import sys
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(sys.argv[1])
UPSTREAM = sys.argv[2].rstrip("/")
LOG = open(sys.argv[3], "a", buffering=1)
lock = threading.Lock()
lag_state = {}  # (mode, name) -> {"served": bytes, "pending": (bytes, first_seen)}
counters = {}  # (mode, name) -> requests seen


def upstream(name):
    req = urllib.request.Request(
        f"{UPSTREAM}/ipns/{name}?format=ipns-record",
        headers={"Accept": "application/vnd.ipfs.ipns-record"},
    )
    with urllib.request.urlopen(req, timeout=10) as r:
        return r.read()


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def send(self, code, body=b"", ctype="text/plain"):
        if getattr(self, "key", None):
            ms = int((time.monotonic() - self.t0) * 1000)
            with lock:
                LOG.write(f"{int(time.time() * 1000)},{self.key[0]},{self.key[1]},{code},{ms}\n")
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.t0 = time.monotonic()
        self.key = None
        if self.path == "/health":
            return self.send(200, b"ok\n")
        m = re.match(r"^/([a-z]+)(\d*)/(?:ipns|routing/v1/ipns)/([a-z0-9]+)", self.path)
        if not m:
            return self.send(404, b"no such path\n")
        mode, arg, name = m.group(1), m.group(2), m.group(3)
        key = (mode + arg, name)
        self.key = key
        with lock:
            counters[key] = counters.get(key, 0) + 1
            count = counters[key]
        if mode == "down":
            return self.send(503, b"down\n")
        if mode == "flaky" and count % 2 == 0:
            return self.send(502, b"flaky\n")
        if mode == "slow":
            time.sleep(int(arg) / 1000)
        try:
            rec = upstream(name)
        except Exception as e:  # upstream has no record yet, or is down
            return self.send(502, f"upstream: {e}\n".encode())
        if mode == "corrupt":
            rec = rec[:-1] + bytes([rec[-1] ^ 1])
        if mode == "lag":
            delay = int(arg)
            now = time.monotonic()
            with lock:
                st = lag_state.setdefault(key, {"served": rec, "pending": None})
                if rec != st["served"]:
                    if st["pending"] is None or st["pending"][0] != rec:
                        st["pending"] = (rec, now)
                    if now - st["pending"][1] >= delay:
                        st["served"], st["pending"] = rec, None
                rec = st["served"]
        self.send(200, rec, "application/vnd.ipfs.ipns-record")


class Server(ThreadingHTTPServer):
    # The default listen backlog (5) drops connections when the tool probes
    # every target at once; the client's SYN retry then adds 1 s or 3 s,
    # which would be the fake's fault, not the network's.
    request_queue_size = 256
    daemon_threads = True


Server(("127.0.0.1", PORT), H).serve_forever()
