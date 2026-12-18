"""Reference implementation of the console chat token (ADR-0036), for fixtures and checks.

The token is a JWT (RFC 7519) in compact JWS serialization, signed with EdDSA over Ed25519
(RFC 8037). The control plane signs it; a node verifies it with the public keys of the
snapshot (`installation.chat.token_keys`, JWK), without calling the control plane.

Header: exactly {"alg": "EdDSA", "typ": "lgw-chat+jwt", "kid": <id of the signing key>}.
Claims: iss, aud ("lgw-inference"), sub (user), org, prj, iat, exp, jti; nothing else.
Both are described by spec/schemas/chat/0.1/token.schema.json.

A node accepts a token only if all of these hold, checked in this order (the order decides
which reason a test vector names):
  1. three base64url parts, each decoding to what it should      -> malformed
  2. a header exactly as above                                   -> header
  3. kid among the snapshot's token keys                         -> unknown_key
  4. the signature verifies with that key                        -> signature
  5. claims valid against the schema                             -> claims
  6. iss equals installation.chat.issuer                         -> issuer
  7. aud equals "lgw-inference"                                  -> audience
  8. iat <= now + 30 s                                           -> not_yet_valid
  9. now < exp + 30 s                                            -> expired
 10. exp - iat <= 900 s                                          -> lifetime
 11. prj among the snapshot's projects, in organization org      -> project
 12. the organization does not have chat_enabled false           -> chat_disabled
Any failure answers 401 as a wrong key does; the reason goes only to the node's log.

Usage:
  python3 spec/tools/chat_token.py make-fixtures
      rewrite spec/fixtures/snapshot/0.8/example.json (from the 0.7 example) and the test
      vectors spec/fixtures/chat/0.1/tokens.json

Requires `cryptography` and `jsonschema`. The fixture keys are derived from public strings:
they are not secrets and are never valid on an installation.
"""
import base64, hashlib, json, pathlib, sys

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat
from jsonschema import Draft202012Validator

ROOT = pathlib.Path(__file__).resolve().parents[2]
SCHEMA = ROOT / "spec/schemas/chat/0.1/token.schema.json"
TYP = "lgw-chat+jwt"
AUDIENCE = "lgw-inference"
LEEWAY = 30
MAX_LIFETIME = 900

# Fixture signing keys: id and the public string their private key is derived from.
FIXTURE_KEYS = {
    "csk_fixture0001": "lgw-chat-token-fixture-not-a-secret-0001",
    "csk_fixture0002": "lgw-chat-token-fixture-not-a-secret-0002",  # not in the snapshot
}
FIXTURE_ISSUER = "http://localhost:5173"
FIXTURE_NOW = 1797600000  # 2026-12-18T12:00:00Z


def b64u(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode("ascii")


def unb64u(text: str) -> bytes:
    if not text or any(c not in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_" for c in text):
        raise ValueError("not base64url")
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def fixture_key(kid: str) -> Ed25519PrivateKey:
    return Ed25519PrivateKey.from_private_bytes(hashlib.sha256(FIXTURE_KEYS[kid].encode()).digest())


def public_jwk(kid: str, key: Ed25519PrivateKey) -> dict:
    raw = key.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
    return {"kty": "OKP", "crv": "Ed25519", "kid": kid, "x": b64u(raw)}


def compact(header: dict, claims: dict, key: Ed25519PrivateKey) -> str:
    """Signs `claims` with `header` as they are: the fixtures also build broken tokens."""
    signing_input = b64u(json.dumps(header, separators=(",", ":")).encode()) + "." + \
        b64u(json.dumps(claims, separators=(",", ":")).encode())
    return signing_input + "." + b64u(key.sign(signing_input.encode("ascii")))


def sign(claims: dict, kid: str, key: Ed25519PrivateKey) -> str:
    return compact({"alg": "EdDSA", "typ": TYP, "kid": kid}, claims, key)


def verify(token: str, snapshot: dict, now: int) -> tuple:
    """(claims, None) if a node accepts `token` at `now` with `snapshot`, else (None, reason)."""
    parts = token.split(".")
    if len(parts) != 3:
        return None, "malformed"
    try:
        header = json.loads(unb64u(parts[0]))
        claims = json.loads(unb64u(parts[1]))
        signature = unb64u(parts[2])
    except ValueError:
        return None, "malformed"
    if not isinstance(header, dict) or not isinstance(claims, dict):
        return None, "malformed"
    schema = json.loads(SCHEMA.read_text())
    if list(Draft202012Validator({**schema["$defs"]["Header"], "$defs": schema["$defs"]}).iter_errors(header)):
        return None, "header"
    chat = snapshot.get("installation", {}).get("chat")
    keys = {k["kid"]: k for k in (chat or {}).get("token_keys", [])}
    jwk = keys.get(header["kid"])
    if jwk is None:
        return None, "unknown_key"
    try:
        Ed25519PublicKey.from_public_bytes(unb64u(jwk["x"])).verify(signature, (parts[0] + "." + parts[1]).encode("ascii"))
    except (InvalidSignature, ValueError):
        return None, "signature"
    if list(Draft202012Validator({**schema["$defs"]["Claims"], "$defs": schema["$defs"]}).iter_errors(claims)):
        return None, "claims"
    if claims["iss"] != chat["issuer"]:
        return None, "issuer"
    if claims["aud"] != AUDIENCE:
        return None, "audience"
    if claims["iat"] > now + LEEWAY:
        return None, "not_yet_valid"
    if now >= claims["exp"] + LEEWAY:
        return None, "expired"
    if claims["exp"] - claims["iat"] > MAX_LIFETIME:
        return None, "lifetime"
    projects = {p["id"]: p for p in snapshot.get("projects", [])}
    if projects.get(claims["prj"], {}).get("organization_id") != claims["org"]:
        return None, "project"
    orgs = {o["id"]: o for o in snapshot.get("organizations", [])}
    if orgs.get(claims["org"], {}).get("chat_enabled", True) is False:
        return None, "chat_disabled"
    return claims, None


def make_snapshot_fixture() -> dict:
    """The 0.8 example: the 0.7 one plus the chat settings, the projects and `documents`."""
    doc = json.loads((ROOT / "spec/fixtures/snapshot/0.7/example.json").read_text())
    doc["schema_version"] = "0.8.0"
    doc["installation"]["chat"] = {
        "issuer": FIXTURE_ISSUER,
        "console_origin": FIXTURE_ISSUER,
        "token_keys": [public_jwk("csk_fixture0001", fixture_key("csk_fixture0001"))],
    }
    for d in doc["deployments"]:
        if d["capabilities"].get("vision"):
            d["capabilities"]["documents"] = True
    logging = doc["keys"][0]["logging"]
    doc["organizations"] = [
        {"id": "org_default01", "disclose_deployment_header": False},
        {"id": "org_nochat001", "chat_enabled": False},
    ]
    projects = [
        {"id": "prj_default01", "organization_id": "org_default01", "logging": logging},
        {"id": "prj_nochat001", "organization_id": "org_nochat001", "logging": logging},
    ]
    out = {}
    for k, v in doc.items():
        out[k] = v
        if k == "keys":
            out["projects"] = projects
    return out


def make_vectors(snapshot: dict) -> dict:
    now = FIXTURE_NOW
    good = {"iss": FIXTURE_ISSUER, "aud": AUDIENCE, "sub": "usr_fixture0001", "org": "org_default01",
            "prj": "prj_default01", "iat": now - 60, "exp": now - 60 + MAX_LIFETIME, "jti": "ctk_fixture0001"}
    k1, k2 = fixture_key("csk_fixture0001"), fixture_key("csk_fixture0002")
    header = {"alg": "EdDSA", "typ": TYP, "kid": "csk_fixture0001"}
    valid = sign(good, "csk_fixture0001", k1)
    head, body, sig = valid.split(".")
    other = {k: v for k, v in good.items() if k != "sub"}
    # name, token, the reason a node must give (None: accepted). Written by hand, not
    # computed: generation fails if `verify` disagrees.
    cases = [
        ("valid", valid, None),
        ("valid within the leeway after exp",
         sign({**good, "iat": now - 880, "exp": now - 10}, "csk_fixture0001", k1), None),
        ("two parts", head + "." + body, "malformed"),
        ("signature not base64url", head + "." + body + ".***", "malformed"),
        ("alg none with an empty signature",
         b64u(json.dumps({"alg": "none", "typ": TYP, "kid": "csk_fixture0001"}).encode()) + "." + body + ".", "malformed"),
        ("alg none with a signature",
         b64u(json.dumps({"alg": "none", "typ": TYP, "kid": "csk_fixture0001"}).encode()) + "." + body + "." + sig, "header"),
        ("typ JWT", compact({**header, "typ": "JWT"}, good, k1), "header"),
        ("extra header field", compact({**header, "jku": "https://example.com/keys"}, good, k1), "header"),
        ("kid not in the snapshot", sign(good, "csk_fixture0002", k2), "unknown_key"),
        ("signed by another key", compact(header, good, k2), "signature"),
        ("claims changed after signing",
         head + "." + b64u(json.dumps({**good, "prj": "prj_nochat001"}, separators=(",", ":")).encode()) + "." + sig, "signature"),
        ("missing sub", sign(other, "csk_fixture0001", k1), "claims"),
        ("unknown claim", sign({**good, "scope": "admin"}, "csk_fixture0001", k1), "claims"),
        ("another issuer", sign({**good, "iss": "https://other.example.com"}, "csk_fixture0001", k1), "issuer"),
        ("another audience", sign({**good, "aud": "lgw-admin"}, "csk_fixture0001", k1), "audience"),
        ("issued in the future", sign({**good, "iat": now + LEEWAY + 1, "exp": now + 600}, "csk_fixture0001", k1), "not_yet_valid"),
        ("expired", sign({**good, "iat": now - 900, "exp": now - LEEWAY}, "csk_fixture0001", k1), "expired"),
        ("lifetime over 15 minutes",
         sign({**good, "iat": now - 60, "exp": now - 60 + MAX_LIFETIME + 1}, "csk_fixture0001", k1), "lifetime"),
        ("unknown project", sign({**good, "prj": "prj_missing01"}, "csk_fixture0001", k1), "project"),
        ("project of another organization", sign({**good, "org": "org_nochat001"}, "csk_fixture0001", k1), "project"),
        ("chat disabled in the organization",
         sign({**good, "org": "org_nochat001", "prj": "prj_nochat001"}, "csk_fixture0001", k1), "chat_disabled"),
    ]
    vectors = []
    for name, token, expected in cases:
        _, reason = verify(token, snapshot, now)
        if reason != expected:
            sys.exit(f"{name}: verify says {reason!r}, the vector expects {expected!r}")
        vectors.append({"name": name, "token": token, "accepted": expected is None,
                        **({"reason": expected} if expected else {})})
    return {"snapshot": "spec/fixtures/snapshot/0.8/example.json", "now": now, "vectors": vectors}


def main():
    if sys.argv[1:] != ["make-fixtures"]:
        sys.exit(__doc__)
    snapshot = make_snapshot_fixture()
    path = ROOT / "spec/fixtures/snapshot/0.8/example.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(snapshot, ensure_ascii=False, indent=2) + "\n")
    print(f"scritto {path.relative_to(ROOT)}")
    vectors = make_vectors(snapshot)
    path = ROOT / "spec/fixtures/chat/0.1/tokens.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(vectors, ensure_ascii=False, indent=2) + "\n")
    print(f"scritto {path.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
