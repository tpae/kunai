#!/usr/bin/env python3
"""Make schema4.json (docs/protocol.md, "Schema 4, the v1 candidate"), written from the specification and
without kunai's code: sealing that commits to its key, an agent's seed, the
block of a proof, and one signed version, head and grant with every field that
schema 4 added. Under "refused" are the same three with another number of
signatures than one. Nonces are fixed here; real ones are random.

    venv/bin/pip install pynacl cbor2
    venv/bin/python gen_schema4.py > schema4.json
"""
import base64, hashlib, hmac, json

import cbor2
from nacl.bindings import crypto_aead_xchacha20poly1305_ietf_encrypt as xseal
from nacl.exceptions import BadSignatureError
from nacl.signing import SigningKey, VerifyKey

H = lambda b: b.hex()
CREATED = 1798761600
ALG = "xchacha20poly1305"


def hkdf(ikm, info, n=32):
    info = info.encode() if isinstance(info, str) else info
    prk = hmac.new(b"\0" * 32, ikm, hashlib.sha256).digest()
    out, t, c = b"", b"", 1
    while len(out) < n:
        t = hmac.new(prk, t + info + bytes([c]), hashlib.sha256).digest()
        out, c = out + t, c + 1
    return out[:n]


def cid(codec, data):
    return bytes([1, codec, 0x12, 0x20]) + hashlib.sha256(data).digest()


def cid_str(c):
    return "b" + base64.b32encode(c).decode().lower().rstrip("=")


def link(c):
    return cbor2.CBORTag(42, b"\0" + c)


def cbor(obj):
    return cbor2.dumps(obj, canonical=True)


def u64(n):
    return n.to_bytes(8, "big")


def pad(pt):
    b = len(pt).to_bytes(4, "big") + pt
    return b + bytes(-len(b) % 512)


def committed(key, nonce, ad, pt):
    both = hkdf(key, b"kunai/v4/commit" + nonce + ad, 64)
    return nonce + both[:32] + xseal(pt, ad, nonce, both[32:])


def seal_det(key, ad, pt):
    nk = hmac.new(key, b"kunai/v2/nonce-key", hashlib.sha256).digest()
    nonce = hmac.new(nk, ad + pt, hashlib.sha256).digest()[:24]
    return nonce + xseal(pt, ad, nonce, key)


def signed(sk, domain, rec):
    sig = sk.sign(domain + cbor(rec)).signature
    return cbor({**rec, "sigs": [{"alg": "ed25519", "sig": sig}]})


class Refused(Exception):
    pass


def read(domain, block):
    """A record as a reader takes it: `sigs` is one Ed25519 entry by its pin."""
    rec = cbor2.loads(block)
    if cbor(rec) != block:
        raise Refused("not canonical")
    sigs = rec.pop("sigs", [])
    if len(sigs) != 1 or set(sigs[0]) != {"alg", "sig"} or sigs[0]["alg"] != "ed25519":
        raise Refused("needs_newer_kunai" if rec.get("crit") else "not_one_signature")
    try:
        VerifyKey(rec["pin"]).verify(domain + cbor(rec), sigs[0]["sig"])
    except BadSignatureError:
        raise Refused("signature")
    if rec.get("crit"):
        raise Refused("needs_newer_kunai")
    return rec


def nonce(n):
    return bytes([n]) * 24


SEED, INDEX, TOKEN = bytes(range(32)), 7, bytes(range(32, 64))
v = {"seed": H(SEED), "index": INDEX, "token": H(TOKEN), "created": CREATED}

v["agents"] = {n: H(hkdf(SEED, f"kunai/v4/agent/{n}")) for n in ["reviewer", "ci-1", "0"]}
v["commit"] = [
    {"key": H(k), "ad": H(ad), "text": H(pt), "sealed": H(committed(k, nonce(9), ad, pt))}
    for k, ad, pt in [(bytes([1]) * 32, b"", b""), (bytes([2]) * 32, b"ad", b"text"), (hkdf(SEED, "x"), b"a" * 200, b"t" * 1000)]
]

sk = SigningKey(hkdf(SEED, f"kunai/v2/pin/{INDEX}"))
pub = bytes(sk.verify_key)
root = hkdf(SEED, f"kunai/v2/enc/{INDEX}/0")
own = hkdf(SEED, f"kunai/v2/own/{INDEX}")
other = bytes(SigningKey(bytes([5]) * 32).verify_key)
v["pin"], v["other"] = H(pub), H(other)

text = b"schema four\n"
sealing = hkdf(root, "kunai/v2/seal")
content = seal_det(sealing, b"kunai/v2/file" + pub, text)
before = cid(0x71, b"a record of the other pin")
origin = {"pin": other, "version": link(before)}
meta = {
    "title": "Plan", "mime": "text/plain", "lang": None,
    "git": {"id": bytes([1]) * 20, "author": None, "committer": None, "headers": None, "message": None},
    "sources": [origin, {**origin, "content": bytes([2]) * 20}],
    "forked": origin,
}
version = signed(sk, b"kunai/v2/version-record\0", {
    "schema": 4, "pin": pub, "n": 1, "content": link(cid(0x55, content)), "tree": None, "origin": None, "parents": None, "prev": None,
    "created": CREATED, "author": None, "after": {"height": 900123, "hash": bytes([3]) * 32}, "ext": {"color": "blue"},
    "enc": {
        "alg": ALG, "epoch": 0,
        "meta": committed(hkdf(root, "kunai/v2/meta"), nonce(1), b"kunai/v2/meta" + pub + u64(1), cbor(meta)),
        "own": committed(own, nonce(2), b"kunai/v2/own" + pub + u64(1), pad(cbor({"findings": []}))),
    },
})
v["version"] = {"record": H(version), "cid": cid_str(cid(0x71, version)), "content": H(content), "text": H(text), "before": cid_str(before)}

proof = b"the bytes of a proof"
proof_block = seal_det(sealing, b"kunai/v4/proof" + pub, pad(proof))
v["proof"] = {"text": H(proof), "block": H(proof_block), "cid": cid_str(cid(0x55, proof_block))}

handle = lambda name: hkdf(root, f"kunai/v3/ref/{name}")[:16]
names = {
    "default": "refs/heads/main",
    "refs": [{"name": "refs/heads/main", "id": bytes([1]) * 20, "tags": [], "what": None}],
    "forked": origin,
    "proofs": [[link(cid(0x71, version)), link(cid(0x55, proof_block))]],
}
head = signed(sk, b"kunai/v2/head-record\0", {
    "schema": 4, "pin": pub, "seq": 1, "head": link(cid(0x71, version)),
    "names": {
        "replaces": None, "last": 1, "epoch": 0, "refs": [[handle("refs/heads/main"), link(cid(0x71, version))]], "kept": [],
        "sealed": committed(hkdf(root, "kunai/v3/names"), nonce(3), b"kunai/v3/names" + pub, pad(cbor(names))),
        "own": committed(own, nonce(4), b"kunai/v3/names-own" + pub, pad(cbor({"rekeyed": []}))),
    },
})
v["head"] = {"record": H(head), "cid": cid_str(cid(0x71, head))}

lookup, wrap = hkdf(TOKEN, "kunai/v2/grant/lookup"), hkdf(TOKEN, "kunai/v2/grant/wrap")
dev = handle("refs/heads/dev")
grant = signed(sk, b"kunai/v2/grant\0", {
    "schema": 4, "origin": "https://kunai.example", "pin": pub, "lookup": lookup, "version": None, "follows": dev,
    "expires": CREATED + 3600, "window": None, "created": CREATED,
    "body": committed(wrap, nonce(5), b"kunai/v2/grant/body" + pub + lookup,
                      pad(cbor({"key": root, "epoch": 0, "name": None, "route": [], "follow": dev, "ref": "refs/heads/dev", "fork": True}))),
    "own": committed(own, nonce(6), b"kunai/v2/grant/own" + pub + lookup,
                     pad(cbor({"path": "", "label": "for a friend", "follows": "refs/heads/dev", "fork": True}))),
})
v["grant"] = {"record": H(grant), "cid": cid_str(cid(0x71, grant))}

# Anybody can add an entry to `sigs`, which is not signed, and so give a signed
# record a second address. No reader takes one that has not exactly one entry.
DOMAINS = {"version": b"kunai/v2/version-record\0", "head": b"kunai/v2/head-record\0", "grant": b"kunai/v2/grant\0"}
more = {"alg": "ml-dsa-65", "sig": bytes(3309)}
v["refused"] = []


def refuse(what, why, rec, code):
    block = cbor(rec)
    try:
        read(DOMAINS[what], block)
    except Refused as e:
        assert str(e) == code, (what, why, e)
    else:
        raise AssertionError(f"{what} with {why} was read")
    v["refused"].append({"what": what, "why": why, "code": code, "record": H(block), "cid": cid_str(cid(0x71, block))})


for what, block in [("version", version), ("head", head), ("grant", grant)]:
    rec = read(DOMAINS[what], block)
    ours = cbor2.loads(block)["sigs"][0]
    for why, sigs in [("an entry after it", [ours, more]), ("an entry before it", [more, ours]), ("the same twice", [ours, ours]),
                      ("another entry alone", [more])]:
        refuse(what, why, {**rec, "sigs": sigs}, "not_one_signature")
    refuse(what, "none", rec, "not_one_signature")
    # How a second signature arrives: signed, and named in `crit`.
    new = cbor2.loads(signed(sk, DOMAINS[what], {**rec, "ext": {"pq": more}, "crit": ["pq"]}))
    refuse(what, "a name in crit", new, "needs_newer_kunai")
print(json.dumps(v, indent=1, sort_keys=True))
