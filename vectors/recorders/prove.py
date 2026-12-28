#!/usr/bin/env python3
"""Connect, worked out again from its description alone (needs python3-cryptography), against what Android's code recorded.

It shares nothing with Android's code, so agreeing means the vectors say enough to build from: the account key and tag,
all four handshakes from the bytes each side sent, their codes, and every recorded frame opened, sealed again and read.
"""
import hashlib, hmac, json, pathlib, struct, zlib
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.serialization import load_der_public_key

here = pathlib.Path(__file__).resolve().parent.parent / "connect"
load = lambda name: json.loads((here / name).read_text())
b = bytes.fromhex
sha = lambda *parts: hashlib.sha256(b"".join(parts)).digest()
mac = lambda key, *parts: hmac.new(key, b"".join(parts), hashlib.sha256).digest()
join = lambda *parts: b"".join(struct.pack(">I", len(p)) + p for p in parts)
done = 0

def same(what, got, want):
    global done
    assert got == want, f"{what}: {got!r} is not {want!r}"
    done += 1

def ecdh(scalar, public):
    return ec.derive_private_key(int(scalar, 16), ec.SECP256R1()).exchange(ec.ECDH(), load_der_public_key(public))

def account(user, password):
    pw = hashlib.sha256(password.encode()).hexdigest().encode()
    return hashlib.pbkdf2_hmac("sha256", pw, b"seidr-connect/2\0" + user.strip().lower().encode(), 600_000, 32)

def blobs(data):
    out = []
    while data:
        n = struct.unpack(">H", data[:2])[0]
        out.append(data[2:2 + n]); data = data[2 + n:]
    return out

def opened(key, side, seq, frame):
    assert struct.unpack(">I", frame[:4])[0] == len(frame) - 4
    return AESGCM(key).decrypt(frame[4:16], frame[16:], f"seidr-connect/1/{side}/{seq}".encode())

by = {}
for c in load("keys.json")["cases"]: by.setdefault(c["fn"], []).append((c["in"], c["out"]))
for i, o in by["account"]:
    key = account(i["username"], i["password"])
    same("account", {"key": key.hex(), "oldTag": mac(key, b"tag")[:6].hex()}, o)
from cryptography.hazmat.primitives.hashes import SHA256
from cryptography.hazmat.primitives.kdf.hkdf import HKDF
hkdf = lambda salt, ikm, info, n: HKDF(algorithm=SHA256(), length=n, salt=salt, info=info).derive(ikm)
own_key = lambda key, ikm, ck, hk: hkdf(key, ikm, join(b"seidr-connect/3 session", ck, hk), 32)
for i, o in by["own"]:
    of = (b(i["secret"]) if i["secret"] else bytes(32)), b(i["account"])
    same("own", {"tag": hkdf(*of, b"seidr-connect/3 tag", 6).hex(), "key": hkdf(*of, b"seidr-connect/3 key", 32).hex()}, o)
for i, o in by["ownSession"]: same("ownSession", own_key(b(i["own"]["key"]), b(i["shared"]), b(i["cKey"]), b(i["hKey"])).hex(), o)
for i, o in by["agree"]:
    if "ok" in o: same("agree", ecdh(i["mine"]["scalar"], b(i["theirs"])).hex(), o["ok"])
for i, o in by["fingerprint"]: same("fingerprint", sha(b(i))[:16].hex(), o)

hands = load("handshakes.json")
host, guest = hands["identities"]["host"], hands["identities"]["guest"]
code = lambda c, h, cn, hn: f"{int.from_bytes(sha(join(b'seidr-guest/code', c, h, cn, hn))[:4], 'big') % 1_000_000:06d}"
for i, o in by["code"]: same("code", code(*(b(i[k]) for k in ("cKey", "hKey", "cNonce", "hNonce"))), o)

for c in hands["cases"]:
    sent, heard = (b("".join(c[k])) for k in ("controllerSends", "hostSends"))
    magic = sent[:4]
    same("magic", heard[:4], magic)
    s, h = sent[4:], heard[4:]
    settled = {}
    if magic == b"SLC3":
        (ck,), (hk,) = blobs(s), blobs(h)
        shared = ecdh(c["given"]["controllerKey"]["scalar"], hk)
        same("both ends agree", ecdh(c["given"]["hostKey"]["scalar"], ck), shared)
        key = own_key(b(c["given"]["own"]["key"]), shared, ck, hk)
    elif magic == b"SLG1":
        (ck, cn), (hk, commitment, hn) = blobs(s), blobs(h)
        same("commitment", sha(join(b"seidr-guest/commit", hn, ck, hk)), commitment)
        shared = ecdh(c["given"]["controllerKey"]["scalar"], hk)
        same("both ends agree", ecdh(host["scalar"], ck), shared)
        key = mac(shared, join(b"seidr-guest/session", ck, hk, cn, hn))
        settled = {"code": code(ck, hk, cn, hn)}
    elif magic == b"SLS1":
        (session, cn), (hn,) = blobs(s), blobs(h)
        key = mac(ecdh(guest["scalar"], b(host["public"])), join(b"seidr-share/session", session, cn, hn))
        settled = {"session": session.decode()}
    else:
        (ck, cn), (hk, hn) = blobs(s), blobs(h)
        shared = ecdh(host["scalar"], ck)
        key = mac(shared, join(b"seidr-share/session", b"met", cn, hn))
        settled = {"salt": mac(shared, join(b"seidr-share/session", b"places", cn, hn)).hex()}
    same(c["name"], key.hex(), c["key"])
    same(c["name"], settled, c["settled"])
    for f in c["then"]:
        said = json.loads(zlib.decompress(opened(key, f["from"][0], f["seq"], b(f["frame"]))))
        assert said.items() <= f["says"].items(); done += 1

for c in load("frames.json")["cases"]:
    key, frame = b(c["key"]), b(c["frame"])
    plain = opened(key, c["side"], c["seq"], frame)
    same("frame", plain.hex(), c["zlib"])
    same("message", zlib.decompress(plain).decode(), c["json"])
    sealed = b(c["nonce"]) + AESGCM(key).encrypt(b(c["nonce"]), plain, c["aad"].encode())
    same("sealed again", struct.pack(">I", len(sealed)) + sealed, frame)

L = load("locks.json")
DAY = 24 * 60 * 60_000
def listed(owner, key, device=None):
    """Whether owner's Seidr: Profile list has key's fingerprint, not yet 90 days old."""
    f = sha(b(L["keys"][key])).hex()[:32]
    return any(v["v"] == f and L["now"] - v["t"] < 90 * DAY for l in L["lists"] if l["owner"].lower() == owner.strip().lower()
               for k, v in json.loads(l["comment"])["set"].items() if k.startswith("device:") and device in (None, k[7:]))
eq = lambda x, y: x is not None and y is not None and x.strip().lower() == y.strip().lower()
for c in L["cases"]:
    i = c["in"]
    if c["fn"] == "mayOpen":
        l = i["locked"]
        allowed = (not l["guest"] and eq(i["user"], l["username"])) or eq(i["user"], l["kidOf"])
        same("mayOpen", allowed and listed(i["user"], i["key"]), c["out"])
    elif c["fn"] == "mayAllow":
        me = i["me"]
        same("mayAllow", "NO" if me is None or me["guest"] or i["asking"] else "PASSWORD" if i["anyones"] else "YES", c["out"])
    elif c["fn"] == "anyones": same("anyones", i["asksByItself"] or i["choice"] is not None, c["out"])
    elif c["fn"] == "isKnown": same("isKnown", any(listed(l["owner"], i) for l in L["lists"]), c["out"])
    elif c["fn"] == "isWhere": same("isWhere", listed(i["account"], i["key"], i["device"]) or listed(i["me"], i["key"], i["device"]), c["out"])

print(f"{done} checks agree with Android")
