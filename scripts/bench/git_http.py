#!/usr/bin/env python3
"""A local git server over HTTP for the benchmark's git baseline: every
request is handed to git's own `git http-backend` (CGI). It listens on
loopback only and needs no other package. GET /__stats answers the request
count, bytes both ways, and the CPU time and peak memory of the git
processes it ran.

usage: git_http.py <port> <directory of bare repositories>
"""
import http.server
import json
import os
import resource
import subprocess
import sys
import threading

ROOT = os.path.abspath(sys.argv[2])
STATS = {"requests": 0, "bytes_in": 0, "bytes_out": 0}
LOCK = threading.Lock()


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    wbufsize = 1 << 16

    def log_message(self, *a):
        pass

    def body(self):
        """The request body, piece by piece."""
        if "chunked" in self.headers.get("Transfer-Encoding", "").lower():
            while True:
                n = int(self.rfile.readline().split(b";")[0], 16)
                if n == 0:
                    while self.rfile.readline().strip():
                        pass
                    return
                while n:
                    b = self.rfile.read(min(n, 1 << 16))
                    if not b:
                        return
                    n -= len(b)
                    yield b
                self.rfile.readline()
        else:
            n = int(self.headers.get("Content-Length") or 0)
            while n:
                b = self.rfile.read(min(n, 1 << 16))
                if not b:
                    return
                n -= len(b)
                yield b

    def stats(self):
        ru = resource.getrusage(resource.RUSAGE_CHILDREN)
        with LOCK:
            out = dict(STATS, cpu_secs=ru.ru_utime + ru.ru_stime, max_rss_kib=ru.ru_maxrss)
        b = json.dumps(out).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def run(self):
        path, _, query = self.path.partition("?")
        if path == "/__stats":
            return self.stats()
        env = {
            "PATH": os.environ["PATH"],
            "GIT_PROJECT_ROOT": ROOT,
            "GIT_HTTP_EXPORT_ALL": "1",
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": "/dev/null",
            "REMOTE_USER": "bench",
            "REMOTE_ADDR": "127.0.0.1",
            "REQUEST_METHOD": self.command,
            "PATH_INFO": path,
            "QUERY_STRING": query,
            "CONTENT_TYPE": self.headers.get("Content-Type", ""),
        }
        if self.headers.get("Content-Length"):
            env["CONTENT_LENGTH"] = self.headers["Content-Length"]
        if self.headers.get("Content-Encoding"):
            env["HTTP_CONTENT_ENCODING"] = self.headers["Content-Encoding"]
        if self.headers.get("Git-Protocol"):
            env["GIT_PROTOCOL"] = self.headers["Git-Protocol"]
        p = subprocess.Popen(["git", "http-backend"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        sent = [0]

        def feed():
            try:
                for b in self.body():
                    sent[0] += len(b)
                    p.stdin.write(b)
            except BrokenPipeError:
                pass
            finally:
                try:
                    p.stdin.close()
                except BrokenPipeError:
                    pass

        t = threading.Thread(target=feed)
        t.start()
        status, headers = 200, []
        while True:
            line = p.stdout.readline().strip()
            if not line:
                break
            k, _, v = line.decode("latin-1").partition(":")
            if k.lower() == "status":
                status = int(v.split()[0])
            else:
                headers.append((k, v.strip()))
        self.send_response(status)
        for k, v in headers:
            self.send_header(k, v)
        self.send_header("Transfer-Encoding", "chunked")
        self.end_headers()
        out = 0
        while True:
            b = p.stdout.read1(1 << 16)
            if not b:
                break
            out += len(b)
            self.wfile.write(b"%x\r\n" % len(b) + b + b"\r\n")
        self.wfile.write(b"0\r\n\r\n")
        self.wfile.flush()
        t.join()
        p.wait()
        with LOCK:
            STATS["requests"] += 1
            STATS["bytes_in"] += sent[0]
            STATS["bytes_out"] += out

    do_GET = do_POST = run


http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
