#!/usr/bin/env python3
"""Independent reference implementation of the kunai protocol 2 encoding rules.

Generates v2.json, the test vectors kunai-core must reproduce. It uses
PyNaCl (libsodium) for Ed25519 and XChaCha20-Poly1305, Python's hmac for
HKDF and cbor2 (canonical mode) for DAG-CBOR, so a vector passing in Rust
means two unrelated implementations agree byte for byte.

    python3 -m venv venv && venv/bin/pip install pynacl cbor2
    venv/bin/python gen_vectors.py > v2.json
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
D_VERSION = b"kunai/v2/version-record\0"
D_HEAD = b"kunai/v2/head-record\0"
D_COMMAND = b"kunai/v2/command\0"
D_GRANT = b"kunai/v2/grant\0"
ALG = "xchacha20poly1305"

v = {"seed": H(SEED), "index": INDEX, "created": CREATED}

# Key derivation
v["hkdf"] = {info: H(hkdf(SEED, info)) for info in [
    f"kunai/v2/pin/{INDEX}", f"kunai/v2/enc/{INDEX}/0", f"kunai/v2/enc/{INDEX}/1",
    f"kunai/v2/own/{INDEX}", "kunai/v2/profile"]}

sk = SigningKey(hkdf(SEED, f"kunai/v2/pin/{INDEX}"))
pub = bytes(sk.verify_key)
pid = pin_id(pub)
v["pin_public"] = H(pub)
v["pin_id"] = pid
v["pin_id_len"] = len(pid)

# Node keys: a key per path, derived downwards
root0 = hkdf(SEED, f"kunai/v2/enc/{INDEX}/0")
root1 = hkdf(SEED, f"kunai/v2/enc/{INDEX}/1")
own = hkdf(SEED, f"kunai/v2/own/{INDEX}")
node = lambda k, name, epoch=0: hkdf(k, f"kunai/v2/node/{epoch}/{name}")
seal_key = lambda k: hkdf(k, "kunai/v2/seal")
tag = lambda k: hkdf(k, "kunai/v2/tag")[:8]
meta_key = lambda k: hkdf(k, "kunai/v2/meta")
v["nodes"] = {
    "src": H(node(root0, "src")), "src/main.rs": H(node(node(root0, "src"), "main.rs")),
    "src_epoch3": H(node(root0, "src", 3)), "caf\u00e9": H(node(root0, "caf\u00e9")),
    "root_seal": H(seal_key(root0)), "root_meta": H(meta_key(root0)), "src_tag": H(tag(node(root0, "src"))),
}

# Associated data
ad_meta = b"kunai/v2/meta" + pub + u64(1)
ad_own = b"kunai/v2/own" + pub + u64(1)
ad_file = b"kunai/v2/file" + pub
ad_symlink = b"kunai/v2/symlink" + pub
ad_tree = b"kunai/v2/tree" + pub
v["ad"] = {"meta_n1": H(ad_meta), "own_n1": H(ad_own), "file": H(ad_file), "symlink": H(ad_symlink), "tree": H(ad_tree)}

def nonce_det(key, ad, pt):
    nk = hmac.new(key, b"kunai/v2/nonce-key", hashlib.sha256).digest()
    return hmac.new(nk, ad + pt, hashlib.sha256).digest()[:24]

def seal_det(key, ad, pt):
    return seal(key, nonce_det(key, ad, pt), ad, pt)

def pad(pt):
    b = len(pt).to_bytes(4, "big") + pt
    return b + bytes(-len(b) % 512)

v["det_nonce"] = H(nonce_det(seal_key(root0), ad_file, b"hello"))
v["pad"] = {"in": H(b"hello"), "out": H(pad(b"hello")), "len_508": len(pad(bytes(508))), "len_509": len(pad(bytes(509)))}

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

# A single-file pin, version 1
NONCE_META, NONCE_OWN = bytes([0x22]) * 24, bytes([0x33]) * 24
text = b"fn secret() {}\n"
meta = {"title": "s", "mime": "text/plain", "lang": "rust"}
s_tree, s_commit = single_commit(meta, text, CREATED)
meta["git"] = git_meta(s_commit)
note = {"findings": [{"n": 1, "path": "", "line": 3, "kind": "AWS access key ID"}]}

def enc(meta, note, root=root0, epoch=0):
    return {"alg": ALG, "epoch": epoch, "meta": seal(meta_key(root), NONCE_META, ad_meta, dagcbor(meta)),
            "own": seal(own, NONCE_OWN, ad_own, pad(dagcbor(note)))}

content = seal_det(seal_key(root0), ad_file, text)
c_cid = cid_bytes(0x55, content)
rec1 = {"schema": 2, "pin": pub, "n": 1, "content": link(c_cid), "tree": None, "origin": None, "parents": None,
        "prev": None, "created": CREATED, "enc": enc(meta, note), "author": None}
_, v_bytes, v_cid, v_msg = signed(sk, D_VERSION, rec1)
head = {"schema": 2, "pin": pub, "seq": 1, "head": link(v_cid)}
_, h_bytes, h_cid, _ = signed(sk, D_HEAD, head)
v["single"] = {
    "text": H(text), "meta_cbor": H(dagcbor(meta)), "note_cbor": H(dagcbor(note)),
    "nonce_meta": H(NONCE_META), "nonce_own": H(NONCE_OWN),
    "sealed_content": H(content), "content_cid": cid_str(c_cid), "sealed_meta": H(rec1["enc"]["meta"]), "sealed_own": H(rec1["enc"]["own"]),
    "version_signing_bytes": H(v_msg), "version_bytes": H(v_bytes), "version_cid": cid_str(v_cid),
    "head_bytes": H(h_bytes), "head_cid": cid_str(h_cid),
    "git_file": "pin.rs", "git_tree": H(s_tree), "git_commit": H(s_commit),
}

# IPNS record pointing at the head, V1+V2 signatures
value = ("/ipfs/" + cid_str(h_cid)).encode()
validity = datetime.datetime.fromtimestamp(EOL, datetime.UTC).strftime("%Y-%m-%dT%H:%M:%S.000000000Z").encode()
data = dagcbor({"Value": value, "Validity": validity, "ValidityType": 0, "Sequence": 1, "TTL": TTL})
sig2 = sk.sign(b"ipns-signature:" + data).signature
sig1 = sk.sign(value + validity + b"EOL").signature
def pbb(f, b): return varint(f << 3 | 2) + varint(len(b)) + b
def pbv(f, n): return varint(f << 3) + varint(n)
rec = pbb(1, value) + pbb(2, sig1) + pbv(3, 0) + pbb(4, validity) + pbv(5, 1) + pbv(6, TTL) + pbb(8, sig2) + pbb(9, data)
v["ipns"] = {"eol": EOL, "ttl": TTL, "validity": validity.decode(), "data": H(data), "record": H(rec),
             "routing_key": H(b"/ipns/" + bytes([0x00, 0x24, 0x08, 0x01, 0x12, 0x20]) + pub)}

# Publish body
v["publish_body"] = H(dagcbor({"schema": 2, "content": content, "version": v_bytes, "head": h_bytes, "ipns": rec}))

# Unpin command
cmd = {"schema": 2, "op": "unpin", "origin": "https://kunai.example", "pin": pub, "target": link(v_cid), "ts": CREATED}
_, cmd_bytes, _, _ = signed(sk, D_COMMAND, cmd)
v["command_bytes"] = H(cmd_bytes)
v["command_body"] = H(dagcbor({"schema": 2, "command": cmd_bytes}))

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

class Builder:
    """Builds a repository bottom-up. Every function takes the node's own key."""
    def __init__(self, chunk=None, fanout=FANOUT):
        self.fanout = fanout
        self.chunk = chunk or MAX_BLOCK - 40
        self.blocks = {}

    def put(self, codec, data):
        c = cid_bytes(codec, data)
        self.blocks[c] = data
        return c

    def leaf(self, k, pt, ad=None):
        return self.put(0x55, seal_det(seal_key(k), ad or ad_file, pt))

    def entry(self, name, kind, size, exe, git, epoch=0):
        return {"name": name, "kind": kind, "size": size, "exec": exe, "git": git, "epoch": epoch}

    def lists(self, leaves, size):
        n = len(leaves)
        if n <= self.fanout:
            chunks = leaves
        else:
            span = self.fanout
            while span * self.fanout < n:
                span *= self.fanout
            under = span * self.chunk
            chunks = [self.lists(leaves[i:i + span], min(under, size - i // span * under)) for i in range(0, n, span)]
        return self.put(0x71, dagcbor({"chunks": [link(c) for c in chunks], "size": size}))

    # A child is (entry, cid, key).
    def file(self, k, name, data, exe=False, epoch=0):
        g = blob_id(data)
        if len(data) <= self.chunk:
            return self.entry(name, "file", len(data), exe, g, epoch), self.leaf(k, data), k
        leaves = [self.leaf(k, data[i:i + self.chunk]) for i in range(0, len(data), self.chunk)]
        return self.entry(name, "chunked", len(data), exe, g, epoch), self.lists(leaves, len(data)), k

    def symlink(self, k, name, target):
        return self.entry(name, "symlink", len(target), False, blob_id(target)), self.leaf(k, target, ad_symlink), k

    def node(self, key, children):
        links = [link(c) for _, c, _ in children]
        tags = b"".join(bytes(8) if e["kind"] == "part" else tag(k) for e, _, k in children)
        entries = [e for e, _, _ in children]
        return dagcbor({"links": links, "tags": tags, "sealed": seal_det(seal_key(key), ad_tree, dagcbor(entries))})

    def split(self, key, children):
        parts, cur, size = [], [], 0
        def close():
            c = self.put(0x71, self.node(key, cur))
            parts.append((self.entry(cur[0][0]["name"], "part", sum(e["size"] for e, _, _ in cur), False, bytes(20)), c, key))
            cur.clear()
        for e, c, k in children:
            cost = len(dagcbor(e)) + len(dagcbor(link(c))) + 8
            if cur and size + cost > PART_TARGET:
                close(); size = 0
            cur.append((e, c, k)); size += cost
            h = hashlib.sha256(e["name"].encode()).digest()
            if h[0] == 0 and h[1] < 64:
                close(); size = 0
        if cur:
            close()
        return parts

    def dir(self, key, name, children, epoch=0):
        children = sorted(children, key=lambda ec: ec[0]["name"].encode())
        git = tree_id([(mode(e["kind"], e["exec"]), e["name"].encode(), e["git"]) for e, _, _ in children])
        size = sum(e["size"] for e, _, _ in children)
        level = children
        while True:
            b = self.node(key, level)
            if len(b) <= MAX_BLOCK:
                return self.entry(name, "dir", size, False, git, epoch), self.put(0x71, b), key
            level = self.split(key, level)

def demo_tree(b):
    r = root0
    big = bytes((i * 7 + 3) % 251 for i in range(MAX_BLOCK + 1000))
    src_k, bin_k, data_k = node(r, "src"), node(r, "bin"), node(r, "data")
    lib_k = node(src_k, "lib")
    lib = b.dir(lib_k, "lib", [b.file(node(lib_k, "mod.rs"), "mod.rs", b"pub mod x;\n")])
    src = b.dir(src_k, "src", [b.file(node(src_k, "main.rs"), "main.rs", b"fn main() {}\n"), lib])
    bin_ = b.dir(bin_k, "bin", [b.file(node(bin_k, "run.sh"), "run.sh", b"#!/bin/sh\necho hi\n", True)])
    data = b.dir(data_k, "data", [b.file(node(data_k, "big.bin"), "big.bin", big)])
    top = [b.file(node(r, n), n, d) for n, d in [("README.md", b"# demo\n"), ("B.txt", b"upper\n"), ("a.txt", b""), ("caf\u00e9.txt", b"caf\xc3\xa9\n")]]
    root = b.dir(r, "", top + [b.symlink(node(r, "link"), "link", b"README.md"), bin_, src, data])
    return root, {"src": src, "src/lib": lib, "bin": bin_, "data": data}

tb = Builder()
(root_e, root_c, _), dirs = demo_tree(tb)
t_commit = commit_id(root_e["git"], [], *synth(CREATED, "demo"))
t_meta = {"title": "demo", "mime": "inode/directory", "lang": None, "git": git_meta(t_commit)}
t_rec = {"schema": 2, "pin": pub, "n": 1, "content": None, "tree": link(root_c), "origin": None, "parents": None,
         "prev": None, "created": CREATED, "author": None, "enc": enc(t_meta, {"findings": []})}
_, tr_bytes, tr_cid, _ = signed(sk, D_VERSION, t_rec)
v["tree"] = {
    "root_cid": cid_str(root_c), "root_git": H(root_e["git"]), "root_size": root_e["size"],
    "dirs": {k: {"cid": cid_str(c), "git": H(e["git"])} for k, (e, c, _) in dirs.items()},
    "blocks": {cid_str(c): H(d) if len(d) < 4096 else "sha256:" + H(hashlib.sha256(d).digest())
               for c, d in sorted(tb.blocks.items())},
    "commit": H(t_commit), "meta_cbor": H(dagcbor(t_meta)), "version_bytes": H(tr_bytes), "version_cid": cid_str(tr_cid),
}

# A folder re-keyed to epoch 1: the entry says so, and everything below has new blocks
eb = Builder()
d1 = node(root0, "d", 1)
re = eb.dir(root0, "", [eb.dir(d1, "d", [eb.file(node(d1, "x.txt"), "x.txt", b"same bytes\n")], epoch=1),
                        eb.file(node(root0, "y.txt"), "y.txt", b"new\n")])
v["rekeyed"] = {"root": cid_str(re[1]), "d_key": H(d1)}

# Chunk-list shape, with a small chunk size and fanout
sb = Builder(chunk=4, fanout=3)
se, sc, _ = sb.file(node(root0, "s"), "s", bytes(range(50)))
v["chunk_shape"] = {"chunk": 4, "fanout": 3, "data_len": 50, "kind": se["kind"], "top": cid_str(sc), "lists": sum(1 for c in sb.blocks if c[1] == 0x71)}

# A directory too large for one block, split into parts
lb = Builder()
many = []
for i in range(6000):
    n = f"{i:05d}-" + "x" * 150
    many.append(lb.file(node(root0, n), n, b""))
le, lc, _ = lb.dir(root0, "", many)
v["large_dir"] = {"entries": 6000, "name_suffix": 150, "root": cid_str(lc), "git": H(le["git"]),
                  "parts": len(cbor2.loads(lb.blocks[lc])["links"])}

# ---------------------------------------------------------------- share links
TOKEN = bytes(range(100, 132))
lookup = hkdf(TOKEN, "kunai/v2/grant/lookup")
wrap = hkdf(TOKEN, "kunai/v2/grant/wrap")
NONCE_BODY, NONCE_NOTE = bytes([0x55]) * 24, bytes([0x66]) * 24
ad_body = b"kunai/v2/grant/body" + pub + lookup
ad_note = b"kunai/v2/grant/own" + pub + lookup
src_k = node(root0, "src")
lib_k = node(src_k, "lib")
g_body = {"key": lib_k, "epoch": 0, "name": "lib", "route": [tag(src_k), tag(lib_k)]}
g_own = {"path": "src/lib", "label": "for Sam"}
grant = {"schema": 2, "origin": "https://kunai.example", "pin": pub, "lookup": lookup, "version": None,
         "body": seal(wrap, NONCE_BODY, ad_body, pad(dagcbor(g_body))),
         "own": seal(own, NONCE_NOTE, ad_note, pad(dagcbor(g_own))),
         "expires": CREATED + 604800, "window": 600, "created": CREATED}
_, g_bytes, g_cid, _ = signed(sk, D_GRANT, grant)
v["grant"] = {"token": b64u(TOKEN), "lookup": H(lookup), "wrap": H(wrap), "record": H(g_bytes), "cid": cid_str(g_cid),
              "body": H(dagcbor({"schema": 2, "grant": g_bytes}))}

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
D_CLAIM = b"kunai/v2/claim\0"
stage_cids = [c_cid, v_cid]
target = cid_bytes(0x71, dagcbor([link(c) for c in stage_cids]))
scmd = {"schema": 2, "op": "stage", "origin": ORIGIN, "pin": pub, "target": link(target), "ts": CREATED}
_, scmd_bytes, _, _ = signed(sk, D_COMMAND, scmd)
hcmd = {"schema": 2, "op": "have", "origin": ORIGIN, "pin": pub, "target": link(target), "ts": CREATED}
_, hcmd_bytes, _, _ = signed(sk, D_COMMAND, hcmd)
ak = SigningKey(hkdf(SEED, "kunai/v2/profile"))
apub = bytes(ak.verify_key)
claim = {"schema": 2, "op": "claim", "origin": ORIGIN, "pin": pub, "account": apub, "ts": CREATED}
cmsg = D_CLAIM + dagcbor(claim)
claim_signed = dict(claim, sig=sk.sign(cmsg).signature, account_sig=ak.sign(cmsg).signature)
ucmd = {"schema": 2, "op": "usage", "origin": ORIGIN, "pin": apub, "target": None, "ts": CREATED}
_, ucmd_bytes, _, _ = signed(ak, D_COMMAND, ucmd)
v["staging"] = {
    "origin": ORIGIN, "account_id": pin_id(apub),
    "batch_target": cid_str(target),
    "stage_command": H(scmd_bytes),
    "stage_body": H(dagcbor({"schema": 2, "command": scmd_bytes, "cids": [link(c) for c in stage_cids], "blocks": [content, v_bytes]})),
    "have_body": H(dagcbor({"schema": 2, "command": hcmd_bytes, "cids": [link(c) for c in stage_cids]})),
    "claim_signing_bytes": H(cmsg),
    "claim_body": H(dagcbor({"schema": 2, "claim": dagcbor(claim_signed)})),
    "usage_body": H(dagcbor({"schema": 2, "command": ucmd_bytes})),
}

# Schema 3: a merge, the head record with its names, a submodule, a link that
# follows a branch.
def ref_handle(name): return hkdf(root0, f"kunai/v3/ref/{name}")[:16]
def cid_of_n(i): return cid_bytes(0x71, dagcbor({"n": i}))
c1, c2, c3 = cid_of_n(1), cid_of_n(2), cid_of_n(3)
_, merge, merge_cid, _ = signed(sk, D_VERSION, {"schema": 3, "pin": pub, "n": 9, "content": None, "tree": link(c1), "origin": None,
    "parents": [link(c2), link(c3), link(c2)], "prev": link(c1), "created": CREATED,
    "enc": {"alg": ALG, "epoch": 0, "meta": b"m", "own": b"o"}, "author": None})
tagged = bytes([0x22] * 20)
tag_body = b"object " + tagged.hex().encode() + b"\ntype commit\ntag v1\ntagger T <t@t> 1 +0000\n\nhi\n"
tag_id = git_obj("tag", tag_body)
names = {"default": "refs/heads/main", "refs": [
    {"name": "refs/heads/dev", "id": bytes([0x33] * 20), "tags": [], "what": None},
    {"name": "refs/heads/main", "id": bytes([0x11] * 20), "tags": [], "what": None},
    {"name": "refs/tags/v1", "id": tag_id, "tags": [tag_body], "what": None}]}
at = {"refs/heads/dev": c2, "refs/heads/main": c1, "refs/tags/v1": c3}
n_names, n_own = bytes([5] * 24), bytes([6] * 24)
own_names = {"rekeyed": [{"path": "src", "epoch": 2}]}
_, h3, h3_cid, _ = signed(sk, D_HEAD, {"schema": 3, "pin": pub, "seq": 4, "head": link(c1), "names": {
    "replaces": link(c3), "last": 9, "epoch": 0,
    "refs": [[h, link(c)] for h, c in sorted((ref_handle(n), c) for n, c in at.items())],
    "kept": [link(merge_cid)],
    "sealed": seal(hkdf(root0, "kunai/v3/names"), n_names, b"kunai/v3/names" + pub, pad(dagcbor(names))),
    "own": seal(own, n_own, b"kunai/v3/names-own" + pub, pad(dagcbor(own_names)))}})
# A version whose parents are under an older key says what their commits are.
after = dict(t_meta, git=dict(git_meta(t_commit), parents=[bytes([0x44] * 20), bytes([0x55] * 20)]))
dep = hkdf(root0, "kunai/v2/node/0/dep")
v["graph"] = {"handles": {n: H(ref_handle(n)) for n in at}, "merge": H(merge), "merge_cid": cid_str(merge_cid),
    "head": H(h3), "head_cid": cid_str(h3_cid), "tag_id": H(tag_id), "versions": {n: cid_str(c) for n, c in at.items()},
    "gitlink": H(seal_det(hkdf(dep, "kunai/v2/seal"), b"kunai/v3/gitlink" + pub, tagged)), "gitlink_commit": H(tagged),
    "meta_after_rekey": H(dagcbor(after))}

json.dump(v, sys.stdout, indent=2)
print()
