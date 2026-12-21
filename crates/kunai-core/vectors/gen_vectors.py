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

# Public pin, version 1
pub_text = b"# hello kunai\n"
pub_content_cid = cid_bytes(0x55, pub_text)
pub_meta = {"title": "hello", "mime": "text/markdown", "lang": None}
pv = {"schema": 1, "pin": pub, "n": 1, "content": link(pub_content_cid), "prev": None, "created": CREATED,
      "meta": pub_meta, "enc": None, "author": None}
_, pv_bytes, pv_cid, pv_msg = signed(sk, D_VERSION, pv)
ph = {"schema": 1, "pin": pub, "seq": 1, "head": link(pv_cid), "generation": None, "keys": None}
_, ph_bytes, ph_cid, _ = signed(sk, D_HEAD, ph)
v["public"] = {
    "text": H(pub_text), "content_cid": cid_str(pub_content_cid),
    "version_signing_bytes": H(pv_msg), "version_bytes": H(pv_bytes), "version_cid": cid_str(pv_cid),
    "head_bytes": H(ph_bytes), "head_cid": cid_str(ph_cid),
}

# Private pin, version 1, epoch 0, generation 0
NONCE_CONTENT, NONCE_META = bytes([0x11]) * 24, bytes([0x22]) * 24
NONCE_WRAP = lambda e, g: bytes([0x30 + 2 * g + e]) * 24
priv_text = b"fn secret() {}\n"
priv_meta = {"title": "s", "mime": "text/plain", "lang": "rust"}
sealed_content = seal(ck0, NONCE_CONTENT, ad_content, priv_text)
sealed_meta = seal(ck0, NONCE_META, ad_meta, dagcbor(priv_meta))
c_cid = cid_bytes(0x55, sealed_content)
qv = {"schema": 1, "pin": pub, "n": 1, "content": link(c_cid), "prev": None, "created": CREATED, "meta": None,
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

json.dump(v, sys.stdout, indent=2)
print()
