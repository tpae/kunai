#!/usr/bin/env python3
"""Independent reference implementation of the kunai v1 encoding rules.

Generates v1.json, the test vectors kunai-core must reproduce. It uses
PyNaCl (libsodium) for Ed25519 and XChaCha20-Poly1305, Python's hmac for
HKDF and cbor2 (canonical mode) for DAG-CBOR, so a vector passing in Rust
means two unrelated implementations agree byte for byte.

    python3 -m venv venv && venv/bin/pip install pynacl cbor2
    venv/bin/python gen_vectors.py > v1.json
"""
import base64, datetime, hashlib, hmac, json, sys

import cbor2
from nacl.bindings import crypto_aead_xchacha20poly1305_ietf_encrypt as xseal
from nacl.signing import SigningKey

def hkdf(ikm, info, n=32):
    prk = hmac.new(b"\0" * 32, ikm, hashlib.sha256).digest()
    out, t, c = b"", b"", 1
    while len(out) < n:
        t = hmac.new(prk, t + info.encode() + bytes([c]), hashlib.sha256).digest()
        out += t
        c += 1
    return out[:n]

def varint(v):
    out = bytearray()
    while True:
        b = v & 0x7F
        v >>= 7
        if v:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)

def b36(b):
    n = int.from_bytes(b, "big")
    a = "0123456789abcdefghijklmnopqrstuvwxyz"
    s = ""
    while n:
        n, r = divmod(n, 36)
        s = a[r] + s
    return s

def b32(b):
    return base64.b32encode(b).decode().lower().rstrip("=")

def b64u(b):
    return base64.urlsafe_b64encode(b).decode().rstrip("=")

def cid_bytes(codec, data):
    return varint(1) + varint(codec) + bytes([0x12, 0x20]) + hashlib.sha256(data).digest()

def cid_str(cb):
    return "b" + b32(cb)

def link(cb):
    return cbor2.CBORTag(42, b"\0" + cb)

def dagcbor(obj):
    return cbor2.dumps(obj, canonical=True)

def u64(n):
    return n.to_bytes(8, "big")

def pin_id(pub):
    proto = bytes([0x08, 0x01, 0x12, 0x20]) + pub
    cid = bytes([0x01, 0x72, 0x00, len(proto)]) + proto
    return "k" + b36(cid)

def seal(key, nonce, ad, pt):
    return nonce + xseal(pt, ad, nonce, key)

def signed(sk, domain, rec):
    unsigned = dict(rec)
    msg = domain + dagcbor(unsigned)
    rec = dict(rec)
    rec["sig"] = sk.sign(msg).signature
    enc = dagcbor(rec)
    return rec, enc, cid_bytes(0x71, enc), msg

H = lambda b: b.hex()

SEED = bytes(range(32))
INDEX = 7
CREATED = 1798761600  # 2027-01-01T00:00:00Z
EOL = CREATED + 100 * 365 * 24 * 3600
TTL = 300 * 10**9
D_VERSION = b"kunai/v1/version-record\0"
D_HEAD = b"kunai/v1/head-record\0"
D_COMMAND = b"kunai/v1/command\0"

v = {"seed": H(SEED), "index": INDEX, "created": CREATED}

# Key derivation
v["hkdf"] = {info: H(hkdf(SEED, info)) for info in [
    f"kunai/v1/pin/{INDEX}", f"kunai/v1/enc/{INDEX}/0", f"kunai/v1/enc/{INDEX}/1",
    f"kunai/v1/link/{INDEX}/0", f"kunai/v1/link/{INDEX}/1", "kunai/v1/profile"]}

sk = SigningKey(hkdf(SEED, f"kunai/v1/pin/{INDEX}"))
pub = bytes(sk.verify_key)
pid = pin_id(pub)
v["pin_public"] = H(pub)
v["pin_id"] = pid
v["pin_id_len"] = len(pid)

# Keys in URLs
lk0 = hkdf(SEED, f"kunai/v1/link/{INDEX}/0")
lk1 = hkdf(SEED, f"kunai/v1/link/{INDEX}/1")
ck0 = hkdf(SEED, f"kunai/v1/enc/{INDEX}/0")
ck1 = hkdf(SEED, f"kunai/v1/enc/{INDEX}/1")
v["link_key_b64url"] = b64u(lk0)

# Associated data
ad_content = b"kunai/v1/content" + pub + u64(1)
ad_meta = b"kunai/v1/meta" + pub + u64(1)
ad_wrap = lambda e, g: b"kunai/v1/wrap" + pub + u64(e) + u64(g)
v["ad"] = {"content_n1": H(ad_content), "meta_n1": H(ad_meta), "wrap_e0_g0": H(ad_wrap(0, 0)), "wrap_e1_g1": H(ad_wrap(1, 1))}

# Git object IDs (hashlib.sha1, git's object encoding)
def git_obj(kind, body):
    return hashlib.sha1(f"{kind} {len(body)}\0".encode() + body).digest()

def blob_id(b):
    return git_obj("blob", b)

def tree_id(entries):  # [(mode, name bytes, id)]
    key = lambda e: e[1] + (b"/" if e[0] == "40000" else b"")
    return git_obj("tree", b"".join(m.encode() + b" " + n + b"\0" + i for m, n, i in sorted(entries, key=key)))

def commit_id(tree, parents, author, committer, headers, message):
    body = b"tree " + tree.hex().encode() + b"\n"
    for p in parents:
        body += b"parent " + p.hex().encode() + b"\n"
    body += b"author " + author + b"\ncommitter " + committer + b"\n" + headers + b"\n" + message
    return git_obj("commit", body)

def synth(created, title):
    ident = f"kunai <{pid}@kunai> {created} +0000".encode()
    return ident, ident, b"", ((title + "\n") if title else "kunai\n").encode()

EXT = {"markdown": "md", "text": "txt", "rust": "rs", "python": "py", "javascript": "js", "typescript": "ts", "go": "go",
       "json": "json", "yaml": "yaml", "toml": "toml", "shell": "sh", "html": "html", "css": "css", "sql": "sql",
       "diff": "diff", "c": "c", "cpp": "cpp", "java": "java", "ruby": "rb"}

def single_commit(meta, text, created, parent=None):
    lang = "markdown" if meta["mime"] == "text/markdown" else (meta["lang"] or "text")
    name = ("pin." + EXT.get(lang, "txt")).encode()
    tree = tree_id([("100644", name, blob_id(text))])
    return tree, commit_id(tree, [parent] if parent else [], *synth(created, meta["title"]))

def git_meta(cid20):
    return {"id": cid20, "author": None, "committer": None, "headers": None, "message": None}

# Public pin, version 1
pub_text = b"# hello kunai\n"
pub_content_cid = cid_bytes(0x55, pub_text)
pub_meta = {"title": "hello", "mime": "text/markdown", "lang": None}
pub_tree, pub_commit = single_commit(pub_meta, pub_text, CREATED)
pub_meta["git"] = git_meta(pub_commit)
pv = {"schema": 1, "pin": pub, "n": 1, "content": link(pub_content_cid), "tree": None, "origin": None, "parents": None,
      "prev": None, "created": CREATED, "meta": pub_meta, "enc": None, "author": None}
_, pv_bytes, pv_cid, pv_msg = signed(sk, D_VERSION, pv)
ph = {"schema": 1, "pin": pub, "seq": 1, "head": link(pv_cid), "generation": None, "keys": None}
_, ph_bytes, ph_cid, _ = signed(sk, D_HEAD, ph)
v["public"] = {
    "text": H(pub_text), "content_cid": cid_str(pub_content_cid),
    "version_signing_bytes": H(pv_msg), "version_bytes": H(pv_bytes), "version_cid": cid_str(pv_cid),
    "head_bytes": H(ph_bytes), "head_cid": cid_str(ph_cid),
    "git_file": "pin.md", "git_tree": H(pub_tree), "git_commit": H(pub_commit),
}

# Private pin, version 1, epoch 0, generation 0
NONCE_CONTENT, NONCE_META = bytes([0x11]) * 24, bytes([0x22]) * 24
NONCE_WRAP = lambda e, g: bytes([0x30 + 2 * g + e]) * 24
priv_text = b"fn secret() {}\n"
priv_meta = {"title": "s", "mime": "text/plain", "lang": "rust"}
priv_tree, priv_commit = single_commit(priv_meta, priv_text, CREATED)
priv_meta["git"] = git_meta(priv_commit)
sealed_content = seal(ck0, NONCE_CONTENT, ad_content, priv_text)
sealed_meta = seal(ck0, NONCE_META, ad_meta, dagcbor(priv_meta))
c_cid = cid_bytes(0x55, sealed_content)
qv = {"schema": 1, "pin": pub, "n": 1, "content": link(c_cid), "tree": None, "origin": None, "parents": None,
      "prev": None, "created": CREATED, "meta": None,
      "enc": {"alg": "xchacha20poly1305", "epoch": 0, "meta": sealed_meta}, "author": None}
_, qv_bytes, qv_cid, _ = signed(sk, D_VERSION, qv)
w00 = seal(lk0, NONCE_WRAP(0, 0), ad_wrap(0, 0), ck0)
qh = {"schema": 1, "pin": pub, "seq": 1, "head": link(qv_cid), "generation": 0, "keys": [{"epoch": 0, "key": w00}]}
_, qh_bytes, qh_cid, _ = signed(sk, D_HEAD, qh)
# Revoked: generation 1, epochs 0 and 1 wrapped under link key 1
w01 = seal(lk1, NONCE_WRAP(0, 1), ad_wrap(0, 1), ck0)
w11 = seal(lk1, NONCE_WRAP(1, 1), ad_wrap(1, 1), ck1)
rh = {"schema": 1, "pin": pub, "seq": 2, "head": link(qv_cid), "generation": 1,
      "keys": [{"epoch": 0, "key": w01}, {"epoch": 1, "key": w11}]}
_, rh_bytes, rh_cid, _ = signed(sk, D_HEAD, rh)
v["private"] = {
    "text": H(priv_text), "meta_cbor": H(dagcbor(priv_meta)),
    "git_tree": H(priv_tree), "git_commit": H(priv_commit),
    "nonce_content": H(NONCE_CONTENT), "nonce_meta": H(NONCE_META),
    "sealed_content": H(sealed_content), "content_cid": cid_str(c_cid), "sealed_meta": H(sealed_meta),
    "version_bytes": H(qv_bytes), "version_cid": cid_str(qv_cid),
    "wrap_e0_g0": H(w00), "head_bytes": H(qh_bytes), "head_cid": cid_str(qh_cid),
    "wrap_e0_g1": H(w01), "wrap_e1_g1": H(w11), "revoked_head_bytes": H(rh_bytes), "revoked_head_cid": cid_str(rh_cid),
}

# IPNS record pointing at the public head, V1+V2 signatures
value = ("/ipfs/" + cid_str(ph_cid)).encode()
validity = datetime.datetime.fromtimestamp(EOL, datetime.UTC).strftime("%Y-%m-%dT%H:%M:%S.000000000Z").encode()
data = dagcbor({"Value": value, "Validity": validity, "ValidityType": 0, "Sequence": 1, "TTL": TTL})
sig2 = sk.sign(b"ipns-signature:" + data).signature
sig1 = sk.sign(value + validity + b"EOL").signature
def pbb(f, b): return varint(f << 3 | 2) + varint(len(b)) + b
def pbv(f, n): return varint(f << 3) + varint(n)
rec = pbb(1, value) + pbb(2, sig1) + pbv(3, 0) + pbb(4, validity) + pbv(5, 1) + pbv(6, TTL) + pbb(8, sig2) + pbb(9, data)
v["ipns"] = {"eol": EOL, "ttl": TTL, "validity": validity.decode(), "data": H(data), "record": H(rec),
             "routing_key": H(b"/ipns/" + bytes([0x00, 0x24, 0x08, 0x01, 0x12, 0x20]) + pub)}

# Publish and revoke bodies
v["publish_body"] = H(dagcbor({"schema": 1, "content": pub_text, "version": pv_bytes, "head": ph_bytes, "ipns": rec}))
v["revoke_body"] = H(dagcbor({"schema": 1, "content": None, "version": None, "head": rh_bytes, "ipns": rec}))

# Unpin command
cmd = {"schema": 1, "op": "unpin", "origin": "https://kunai.example", "pin": pub, "target": link(pv_cid), "ts": CREATED}
_, cmd_bytes, _, _ = signed(sk, D_COMMAND, cmd)
v["command_bytes"] = H(cmd_bytes)
v["command_body"] = H(dagcbor({"schema": 1, "command": cmd_bytes}))

# ---------------------------------------------------------------- repositories
import unicodedata

MAX_BLOCK = 1 << 20
FANOUT = 16384
PART_TARGET = 768 * 1024
MODES = {"dir": "40000", "symlink": "120000", "gitlink": "160000"}

def mode(kind, exe):
    if kind in ("file", "chunked"):
        return "100755" if exe else "100644"
    return MODES[kind]

def nonce_det(key, ad, pt):
    nk = hmac.new(key, b"kunai/v1/nonce-key", hashlib.sha256).digest()
    return hmac.new(nk, ad + pt, hashlib.sha256).digest()[:24]

ad_file = lambda e: b"kunai/v1/file" + pub + u64(e)
ad_tree = lambda e: b"kunai/v1/tree" + pub + u64(e)

class Builder:
    """Builds a repository bottom-up. key=None for a public pin."""
    def __init__(self, key=None, epoch=None, chunk=None, fanout=FANOUT):
        self.key, self.epoch, self.fanout = key, epoch, fanout
        self.chunk = chunk or (MAX_BLOCK if key is None else MAX_BLOCK - 40)
        self.blocks = {}

    def put(self, codec, data):
        c = cid_bytes(codec, data)
        self.blocks[c] = data
        return c

    def leaf(self, pt):
        if self.key is None:
            return self.put(0x55, pt)
        ad = ad_file(self.epoch)
        return self.put(0x55, seal(self.key, nonce_det(self.key, ad, pt), ad, pt))

    def entry(self, name, kind, size, exe, git):
        return {"name": name, "kind": kind, "size": size, "exec": exe, "git": git,
                "epoch": None if self.key is None else self.epoch}

    def lists(self, leaves):
        n = len(leaves)
        if n <= self.fanout:
            chunks = leaves
        else:
            span = self.fanout
            while span * self.fanout < n:
                span *= self.fanout
            chunks = [self.lists(leaves[i:i + span]) for i in range(0, n, span)]
        return self.put(0x71, dagcbor({"chunks": [link(c) for c in chunks]}))

    def file(self, name, data, exe=False):
        g = blob_id(data)
        if len(data) <= self.chunk:
            return self.entry(name, "file", len(data), exe, g), self.leaf(data)
        leaves = [self.leaf(data[i:i + self.chunk]) for i in range(0, len(data), self.chunk)]
        return self.entry(name, "chunked", len(data), exe, g), self.lists(leaves)

    def symlink(self, name, target):
        return self.entry(name, "symlink", len(target), False, blob_id(target)), self.leaf(target)

    def node(self, children):
        links = [link(c) for _, c in children]
        entries = [e for e, _ in children]
        if self.key is None:
            blk = {"links": links, "entries": entries, "sealed": None}
        else:
            ad, pt = ad_tree(self.epoch), dagcbor(entries)
            blk = {"links": links, "entries": None, "sealed": seal(self.key, nonce_det(self.key, ad, pt), ad, pt)}
        return dagcbor(blk)

    def split(self, children):
        parts, cur, size = [], [], 0
        def close():
            c = self.put(0x71, self.node(cur))
            parts.append((self.entry(cur[0][0]["name"], "part", sum(e["size"] for e, _ in cur), False, bytes(20)), c))
            cur.clear()
        for e, c in children:
            cost = len(dagcbor(e)) + len(dagcbor(link(c)))
            if cur and size + cost > PART_TARGET:
                close(); size = 0
            cur.append((e, c)); size += cost
            h = hashlib.sha256(e["name"].encode()).digest()
            if h[0] == 0 and h[1] < 64:
                close(); size = 0
        if cur:
            close()
        return parts

    def dir(self, name, children):
        children = sorted(children, key=lambda ec: ec[0]["name"].encode())
        git = tree_id([(mode(e["kind"], e["exec"]), e["name"].encode(), e["git"]) for e, _ in children])
        size = sum(e["size"] for e, _ in children)
        level = children
        while True:
            b = self.node(level)
            if len(b) <= MAX_BLOCK:
                return self.entry(name, "dir", size, False, git), self.put(0x71, b)
            level = self.split(level)

def demo_tree(b):
    big = bytes((i * 7 + 3) % 251 for i in range(MAX_BLOCK + 1000))
    lib = b.dir("lib", [b.file("mod.rs", b"pub mod x;\n")])
    src = b.dir("src", [b.file("main.rs", b"fn main() {}\n"), lib])
    bin_ = b.dir("bin", [b.file("run.sh", b"#!/bin/sh\necho hi\n", True)])
    data = b.dir("data", [b.file("big.bin", big)])
    root = b.dir("", [b.file("README.md", b"# demo\n"), b.file("B.txt", b"upper\n"), b.file("a.txt", b""),
                      b.file("caf\u00e9.txt", b"caf\xc3\xa9\n"), b.symlink("link", b"README.md"), bin_, src, data])
    return root, {"src": src, "src/lib": lib, "bin": bin_, "data": data}

def tree_vectors(b, rec_extra):
    (root_e, root_c), dirs = demo_tree(b)
    title = "demo"
    commit = commit_id(root_e["git"], [], *synth(CREATED, title))
    meta = {"title": title, "mime": "inode/directory", "lang": None, "git": git_meta(commit)}
    rec = {"schema": 1, "pin": pub, "n": 1, "content": None, "tree": link(root_c), "origin": None, "parents": None,
           "prev": None, "created": CREATED, "author": None}
    rec.update(rec_extra(meta))
    _, rb, rc, _ = signed(sk, D_VERSION, rec)
    return {
        "root_cid": cid_str(root_c), "root_git": H(root_e["git"]), "root_size": root_e["size"],
        "dirs": {k: {"cid": cid_str(c), "git": H(e["git"])} for k, (e, c) in dirs.items()},
        "blocks": {cid_str(c): H(d) if len(d) < 4096 else "sha256:" + H(hashlib.sha256(d).digest())
                   for c, d in sorted(b.blocks.items())},
        "commit": H(commit), "meta_cbor": H(dagcbor(meta)), "version_bytes": H(rb), "version_cid": cid_str(rc),
    }

pt = Builder()
v["tree_public"] = tree_vectors(pt, lambda m: {"meta": m, "enc": None})
NONCE_TREE_META = bytes([0x44]) * 24
qt = Builder(ck0, 0)
v["tree_private"] = tree_vectors(qt, lambda m: {"meta": None, "enc": {"alg": "xchacha20poly1305", "epoch": 0,
    "meta": seal(ck0, NONCE_TREE_META, ad_meta, dagcbor(m))}})
v["tree_private"]["nonce_meta"] = H(NONCE_TREE_META)
v["ad"]["file_e0"] = H(ad_file(0))
v["ad"]["tree_e1"] = H(ad_tree(1))
v["det_nonce"] = H(nonce_det(ck0, ad_file(0), b"hello"))

# A private file re-sealed under epoch 1 after a revocation, and unchanged under epoch 0
q1 = Builder(ck1, 1)
e1, c1 = q1.file("x.txt", b"same bytes\n")
q0 = Builder(ck0, 0)
e0, c0 = q0.file("x.txt", b"same bytes\n")
mixed = q1.dir("", [(e0, c0), q1.file("y.txt", b"new\n")])
v["tree_epochs"] = {"x_e0": cid_str(c0), "x_e1": cid_str(c1), "root_e1": cid_str(mixed[1])}

# Chunk-list shape, with a small chunk size and fanout
sb = Builder(chunk=4, fanout=3)
se, sc = sb.file("s", bytes(range(50)))
v["chunk_shape"] = {"chunk": 4, "fanout": 3, "data_len": 50, "kind": se["kind"], "top": cid_str(sc), "lists": sum(1 for c in sb.blocks if c[1] == 0x71)}

# A directory too large for one block, split into parts
lb = Builder()
empty = lb.file("x", b"")[1]
many = [(lb.entry(f"{i:05d}-" + "x" * 150, "file", 0, False, blob_id(b"")), empty) for i in range(6000)]
le, lc = lb.dir("", many)
v["large_dir"] = {"entries": 6000, "name_suffix": 150, "root": cid_str(lc), "git": H(le["git"]),
                  "parts": len(dagcbor_load := cbor2.loads(lb.blocks[lc])["links"])}

# Git commits beyond the synthesized rule
v["git"] = {
    "blob_hello": H(blob_id(b"hello\n")),
    "empty_tree": H(tree_id([])),
    "commit_parent": H(commit_id(bytes(range(20)), [bytes([9] * 20)], *synth(CREATED, None))),
    "commit_given": H(commit_id(bytes(range(20)), [], b"A U Thor <a@example.com> 1700000000 +0100",
                              b"C O Mitter <c@example.com> 1700000001 -0500", b"encoding ISO-8859-1\n",
                              b"subject\n\nbody\n")),
}

# Name rules: valid and invalid names
def name_ok(n):
    b = n.encode()
    return (0 < len(b) <= 255 and "/" not in n and "\0" not in n and n not in (".", "..")
            and n.lower() != ".git" and unicodedata.is_normalized("NFC", n))
v["names"] = {n: name_ok(n) for n in ["a", "README.md", "caf\u00e9", "cafe\u0301", ".", "..", ".git", ".GIT", ".gitignore",
              "a/b", "x" * 255, "x" * 256, "\u00e9" * 127, "\u00e9" * 128, "", "nul\0", " space ", "\u212b"]}


# ---------------------------------------------------------------- staging, claims, usage
ORIGIN = "https://kunai.example"
D_CLAIM = b"kunai/v1/claim\0"
stage_cids = [pub_content_cid, pv_cid]
target = cid_bytes(0x71, dagcbor([link(c) for c in stage_cids]))
scmd = {"schema": 1, "op": "stage", "origin": ORIGIN, "pin": pub, "target": link(target), "ts": CREATED}
_, scmd_bytes, _, _ = signed(sk, D_COMMAND, scmd)
hcmd = {"schema": 1, "op": "have", "origin": ORIGIN, "pin": pub, "target": link(target), "ts": CREATED}
_, hcmd_bytes, _, _ = signed(sk, D_COMMAND, hcmd)
ak = SigningKey(hkdf(SEED, "kunai/v1/profile"))
apub = bytes(ak.verify_key)
claim = {"schema": 1, "op": "claim", "origin": ORIGIN, "pin": pub, "account": apub, "ts": CREATED}
cmsg = D_CLAIM + dagcbor(claim)
claim_signed = dict(claim, sig=sk.sign(cmsg).signature, account_sig=ak.sign(cmsg).signature)
ucmd = {"schema": 1, "op": "usage", "origin": ORIGIN, "pin": apub, "target": None, "ts": CREATED}
_, ucmd_bytes, _, _ = signed(ak, D_COMMAND, ucmd)
v["staging"] = {
    "origin": ORIGIN, "account_id": pin_id(apub),
    "batch_target": cid_str(target),
    "stage_command": H(scmd_bytes),
    "stage_body": H(dagcbor({"schema": 1, "command": scmd_bytes, "cids": [link(c) for c in stage_cids], "blocks": [pub_text, pv_bytes]})),
    "have_body": H(dagcbor({"schema": 1, "command": hcmd_bytes, "cids": [link(c) for c in stage_cids]})),
    "claim_signing_bytes": H(cmsg),
    "claim_body": H(dagcbor({"schema": 1, "claim": dagcbor(claim_signed)})),
    "usage_body": H(dagcbor({"schema": 1, "command": ucmd_bytes})),
}

json.dump(v, sys.stdout, indent=2)
print()
