#!/usr/bin/env python3
"""Check v4.json (docs/protocol.md, "Layout 4") without kunai's code.

The compressed bytes are kunai's own: only one version of zstd writes them.
What this shows is that each block opens under the key and label the
specification says, with the nonce it says, to a zstd frame that Python's
libzstd reads as the text of the recipe; and that a second implementation cuts
large files at the same places. The blocks of the file that does not compress
are computed here from nothing, down to the CID of its piece list.

    venv/bin/pip install pynacl cbor2 zstandard
    venv/bin/python check_v4.py [v4.json]
"""
import base64, hashlib, hmac, json, os, struct, sys

import cbor2, zstandard
from nacl.bindings import (
    crypto_aead_xchacha20poly1305_ietf_decrypt as xopen,
    crypto_aead_xchacha20poly1305_ietf_encrypt as xseal,
)
from nacl.signing import SigningKey

HERE = os.path.dirname(os.path.abspath(__file__))
CHUNK = 2**20 - 40
M32, M64 = 2**32 - 1, 2**64 - 1


def hkdf(ikm, info, n=32):
    prk = hmac.new(b"\0" * 32, ikm, hashlib.sha256).digest()
    out, t, c = b"", b"", 1
    while len(out) < n:
        t = hmac.new(prk, t + info.encode() + bytes([c]), hashlib.sha256).digest()
        out, c = out + t, c + 1
    return out[:n]


def cid(codec, data):
    return bytes([1, codec, 0x12, 0x20]) + hashlib.sha256(data).digest()


def cid_str(c):
    return "b" + base64.b32encode(c).decode().lower().rstrip("=")


def nonce(key, ad, pt):
    k = hmac.new(key, b"kunai/v2/nonce-key", hashlib.sha256).digest()
    return hmac.new(k, ad + pt, hashlib.sha256).digest()[:24]


def seal(key, ad, pt):
    n = nonce(key, ad, pt)
    return n + xseal(pt, ad, n, key)


def open_det(key, ad, block):
    pt = xopen(block[24:], ad, block[:24], key)
    assert nonce(key, ad, pt) == block[:24], "another nonce"
    return pt


def recipe(v, r):
    if r["kind"] == "text":
        return r["text"].encode()
    x, out, size = r["start"], bytearray(), r["size"]
    words = [w.encode() for w in v["words"]]
    while len(out) < size:
        x = (x * 6364136223846793005 + 1442695040888963407) & M64
        if r["kind"] == "noise":
            out += (x >> 32).to_bytes(4, "big")
        else:
            out += words[(x >> 33) % len(words)] + (b"\n" if x >> 61 == 0 else b" ")
    return bytes(out[:size])


def hchacha20(key, inp):
    s = list(struct.unpack("<16I", b"expand 32-byte k" + key + inp))
    rot = lambda v, n: ((v << n) | (v >> (32 - n))) & M32

    def quarter(a, b, c, d):
        for n, m in ((16, 12), (8, 7)):
            s[a] = (s[a] + s[b]) & M32
            s[d] = rot(s[d] ^ s[a], n)
            s[c] = (s[c] + s[d]) & M32
            s[b] = rot(s[b] ^ s[c], m)

    for _ in range(10):
        for i in range(4):
            quarter(i, 4 + i, 8 + i, 12 + i)
        for i in range(4):
            quarter(i, 4 + (i + 1) % 4, 8 + (i + 2) % 4, 12 + (i + 3) % 4)
    return struct.pack("<8I", *s[:4], *s[12:])


def cuts(key, data):
    table = struct.unpack("<256Q", hkdf(key, "kunai/v4/cut/table", 2048))
    k = hkdf(key, "kunai/v4/cut/key")
    marks, h = [], 0
    for p, b in enumerate(data, 1):
        h = (2 * h + table[b]) & M64
        if h >> 56 == 0:
            r = hchacha20(k, struct.pack("<QQ", h, 0))
            rank, far = struct.unpack_from("<QI", r)
            marks.append((rank, p + far % 262144))
    ends, s = [], 0
    while len(data) - s > CHUNK:
        _, s = min((m for m in marks if s + 524288 < m[1] <= s + CHUNK), default=(0, s + CHUNK))
        ends.append(s)
    return ends + [len(data)]


v = json.load(open(sys.argv[1] if len(sys.argv) > 1 else HERE + "/v4.json"))
seed = bytes.fromhex(v["seed"])
pub = bytes(SigningKey(hkdf(seed, f"kunai/v2/pin/{v['index']}")).verify_key)
root = hkdf(seed, f"kunai/v2/enc/{v['index']}/0")
sealing = lambda key: hkdf(key, "kunai/v2/seal")
child = lambda name: hkdf(root, f"kunai/v2/node/0/{name}")
words = zstandard.ZstdCompressionDict(open(HERE + "/../src/words/zstd-1.dict", "rb").read(), dict_type=zstandard.DICT_TYPE_RAWCONTENT)


def expand(b):
    assert b[0] == 1, "the form"
    frame = b[1:]
    p = zstandard.get_frame_parameters(frame)
    assert p.dict_id == 0 and not p.has_checksum and p.content_size <= 2**20
    d = zstandard.ZstdDecompressor(dict_data=words).decompressobj()
    out = d.decompress(frame)
    assert d.eof and not d.unused_data and len(out) == p.content_size, "one frame"
    return out


small = 0
for f in v["files"]:
    text, block, key = recipe(v, f), base64.b64decode(f["block"]), sealing(child(f["name"]))
    assert len(text) == f["size"] and cid_str(cid(0x55, block)) == f["cid"], f["name"]
    if f["kind"] == "noise":
        assert block == seal(key, b"kunai/v2/file" + pub, text), f["name"]
    else:
        b = open_det(key, b"kunai/v4/file" + pub, block)
        assert expand(b) == text and len(b) < len(text), f["name"]
        small += 1

both = []
for what, label in (("dir", b"kunai/v4/tree"), ("dir_plain", b"kunai/v2/tree")):
    block = base64.b64decode(v[what]["block"])
    assert cid_str(cid(0x71, block)) == v[what]["cid"], what
    b = cbor2.loads(block)
    entries = open_det(sealing(root), label + pub, b["sealed"])
    entries = expand(entries) if what == "dir" else entries
    links = [cid_str(t.value[1:]) for t in b["links"]]
    names = [e["name"] for e in cbor2.loads(entries)]
    assert dict(zip(names, links)) == {f["name"]: f["cid"] for f in v["files"]}, what
    both.append((entries, len(block)))
assert both[0][0] == both[1][0] and both[0][1] < both[1][1]

for f in v["large"]:
    text, key = recipe(v, f), child(f["name"])
    ends = cuts(key, text)
    assert ends == f["ends"], (f["name"], ends)
    if f["kind"] != "noise":
        continue
    starts = [0] + ends[:-1]
    pieces = [cid(0x55, seal(sealing(key), b"kunai/v2/file" + pub, text[a:b])) for a, b in zip(starts, ends)]
    sizes = b"".join((b - a).to_bytes(8, "big") for a, b in zip(starts, ends))
    inner = cbor2.dumps({"cut": "keyed", "sizes": sizes}, canonical=True)
    lst = {"pieces": [cbor2.CBORTag(42, b"\0" + c) for c in pieces], "sealed": seal(sealing(key), b"kunai/v4/pieces" + pub, inner)}
    assert cid_str(cid(0x71, cbor2.dumps(lst, canonical=True))) == f["cid"], f["name"]

print(f"v4.json: {small} compressed files, {len(v['files']) - small} not, 2 folders and {len(v['large'])} cut files are as docs/protocol.md says")
