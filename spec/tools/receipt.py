"""Reference implementation of the signed receipt (ADR-0061), for fixtures and checks.

The signed receipt is a JWT (RFC 7519) in compact JWS serialization, signed with EdDSA over
Ed25519 (RFC 8037) by a data plane node, in the `x-gateway-receipt-jws` response header.
Whoever has the public keys (a JWK Set, `GET /admin/v1/receipt-keys`) verifies it later,
without a network and without the gateway. Header, claims and key set are described by
spec/schemas/receipt/0.1/receipt.schema.json.

The key set is read first. Keys of another type or use are ignored. A key without its own
RFC 7638 thumbprint as `kid`, a key against the schema or a `kid` that appears twice make the
whole set invalid: that is a problem of the set, not of the receipt.

A receipt is valid only if all of these hold, checked in this order (the order decides which
reason a test vector names):
  1. three base64url parts, header and claims JSON objects         -> malformed
  2. a header with exactly alg, typ and kid, as in the schema      -> header
  3. kid among the keys of the set                                 -> unknown_key
  4. the key is not revoked                                        -> revoked_key
  5. the signature verifies with that key                          -> signature
  6. claims valid against the schema; unknown claims are ignored   -> claims
  7. without `exp` on the key, or iat <= exp + 60 s                -> after_retirement
Then the conditions the verifier asks for:
  8. iss equals the given issuer                                   -> issuer
  9. SHA-256(salt || body) equals body.hash                        -> body
 10. with `require_local`, at least one attempt                    -> no_attempts
 11. with `require_local`, local is true                           -> not_local

A receipt that fails 1-7 proves nothing. One that fails 8-11 is genuine, and does not say what
the verifier wanted.

A node registers its public key with a proof of possession: another JWS, of type
`lgw-receipt-key+jwt`, with the key in the `jwk` header and the hash of the node's token in
`ath`. The control plane accepts it only if all of these hold, in this order:
  1. three base64url parts, header and claims JSON objects         -> malformed
  2. a header with exactly alg, typ and jwk, as in the schema      -> header
  3. the signature verifies with that jwk                          -> signature
  4. claims with exactly `ath`                                     -> claims
  5. ath equals SHA-256 of the token of the request                -> token

Usage:
  python3 spec/tools/receipt.py verify RECEIPT_FILE KEYS_FILE [--issuer URL]
          [--body FILE --salt=SALT] [--require-local]
      print the claims of a valid receipt, or the reason of the refusal (exit 1)
  python3 spec/tools/receipt.py make-fixtures
      rewrite spec/fixtures/receipt/0.1/

Requires `cryptography` and `jsonschema`. The fixture keys are derived from public strings:
they are not secrets and are never valid on an installation.
"""
import argparse, base64, hashlib, json, pathlib, sys

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat
from jsonschema import Draft202012Validator

ROOT = pathlib.Path(__file__).resolve().parents[2]
SCHEMA = ROOT / "spec/schemas/receipt/0.1/receipt.schema.json"
FIXTURES = ROOT / "spec/fixtures/receipt/0.1"
EVENT = ROOT / "spec/fixtures/events/0.1/usage-signed-receipt.json"
TYP = "lgw-receipt+jwt"
REGISTRATION_TYP = "lgw-receipt-key+jwt"
LEEWAY = 60
MAX_CHARS = 2048
# Every reason, in the order of the checks: the test vectors cover them all.
REASONS = ("malformed", "header", "unknown_key", "revoked_key", "signature", "claims", "after_retirement",
           "issuer", "body", "no_attempts", "not_local")
REGISTRATION_REASONS = ("malformed", "header", "signature", "claims", "token")

BASE64URL = set("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_")


class InvalidKeys(ValueError):
    """The key set cannot be used, whatever the receipt says."""


def b64u(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode("ascii")


def unb64u(text: str) -> bytes:
    if not text or not set(text) <= BASE64URL:
        raise ValueError("not base64url")
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def definition(name: str) -> Draft202012Validator:
    schema = json.loads(SCHEMA.read_text())
    return Draft202012Validator({"$ref": f"#/$defs/{name}", "$defs": schema["$defs"]})


def thumbprint(jwk: dict) -> str:
    """RFC 7638: the required members only, in alphabetical order, without spaces."""
    canonical = json.dumps({"crv": jwk["crv"], "kty": jwk["kty"], "x": jwk["x"]}, separators=(",", ":"))
    return b64u(hashlib.sha256(canonical.encode()).digest())


def body_hash(salt: bytes, body: bytes) -> str:
    return b64u(hashlib.sha256(salt + body).digest())


def read_keys(document) -> dict:
    """The usable keys of a JWK Set, by kid."""
    keys = document.get("keys") if isinstance(document, dict) else None
    if not isinstance(keys, list) or not all(isinstance(k, dict) for k in keys):
        raise InvalidKeys("not a JWK Set")
    ours = [k for k in keys if k.get("kty") == "OKP" and k.get("crv") == "Ed25519" and k.get("use") == "sig"]
    for e in definition("KeySet").iter_errors({"keys": ours}):
        raise InvalidKeys(f"{'/'.join(map(str, e.absolute_path))}: {e.message}")
    out = {}
    for k in ours:
        if k["kid"] != thumbprint(k):
            raise InvalidKeys(f"{k['kid']} is not the thumbprint of its key")
        if k["kid"] in out:
            raise InvalidKeys(f"{k['kid']} appears twice")
        out[k["kid"]] = k
    return out


def split(token: str):
    """(header, claims, signature, signing input) of a compact JWS, or None if malformed."""
    parts = token.split(".")
    if len(parts) != 3:
        return None
    try:
        header, claims, signature = json.loads(unb64u(parts[0])), json.loads(unb64u(parts[1])), unb64u(parts[2])
    except ValueError:
        return None
    if not isinstance(header, dict) or not isinstance(claims, dict):
        return None
    return header, claims, signature, f"{parts[0]}.{parts[1]}".encode("ascii")


def signed_by(jwk: dict, signature: bytes, signing_input: bytes) -> bool:
    try:
        Ed25519PublicKey.from_public_bytes(unb64u(jwk["x"])).verify(signature, signing_input)
    except (InvalidSignature, ValueError):
        return False
    return True


def verify(receipt: str, keys: dict, issuer=None, body=None, salt=None, require_local=False) -> tuple:
    """(claims, None) if `receipt` is valid and meets the conditions, else (claims or None, reason).

    `keys` comes from `read_keys`. The claims come back with a reason only when the receipt
    is genuine and a condition is not met.
    """
    parsed = split(receipt)
    if parsed is None:
        return None, "malformed"
    header, claims, signature, signing_input = parsed
    if not definition("Header").is_valid(header):
        return None, "header"
    key = keys.get(header["kid"])
    if key is None:
        return None, "unknown_key"
    if "revoked" in key:
        return None, "revoked_key"
    if not signed_by(key, signature, signing_input):
        return None, "signature"
    if not definition("Claims").is_valid(claims):
        return None, "claims"
    if "exp" in key and claims["iat"] > key["exp"] + LEEWAY:
        return None, "after_retirement"
    if issuer is not None and claims["iss"] != issuer:
        return claims, "issuer"
    if body is not None and body_hash(unb64u(salt), body) != claims["body"]["hash"]:
        return claims, "body"
    if require_local and claims["attempts"] == 0:
        return claims, "no_attempts"
    if require_local and not claims["local"]:
        return claims, "not_local"
    return claims, None


def verify_registration(proof: str, token: str) -> tuple:
    """(public JWK, None) if the control plane registers the key of `proof`, else (None, reason)."""
    parsed = split(proof)
    if parsed is None:
        return None, "malformed"
    header, claims, signature, signing_input = parsed
    if not definition("RegistrationHeader").is_valid(header):
        return None, "header"
    if not signed_by(header["jwk"], signature, signing_input):
        return None, "signature"
    if not definition("RegistrationClaims").is_valid(claims):
        return None, "claims"
    if claims["ath"] != b64u(hashlib.sha256(token.encode()).digest()):
        return None, "token"
    return header["jwk"], None


def compact(header: dict, claims: dict, key: Ed25519PrivateKey) -> str:
    """Signs `claims` with `header` as they are: the fixtures also build broken receipts."""
    def part(value):
        return b64u(json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode())
    signing_input = f"{part(header)}.{part(claims)}"
    return f"{signing_input}.{b64u(key.sign(signing_input.encode('ascii')))}"


def sign(claims: dict, key: Ed25519PrivateKey):
    """The receipt a node writes: at most MAX_CHARS characters, dropping warnings from the
    last and counting them in `warnings_omitted`. None if it does not fit without warnings."""
    header = {"alg": "EdDSA", "typ": TYP, "kid": thumbprint(public_jwk(key))}
    claims = dict(claims)
    while True:
        out = compact(header, claims, key)
        if len(out) <= MAX_CHARS:
            return out
        if not claims["warnings"]:
            return None
        claims["warnings"] = claims["warnings"][:-1]
        claims["warnings_omitted"] = claims.get("warnings_omitted", 0) + 1


def public_jwk(key: Ed25519PrivateKey) -> dict:
    raw = key.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
    return {"kty": "OKP", "crv": "Ed25519", "x": b64u(raw)}


# ---------------------------------------------------------------------------- fixtures

NOW = 1798621200  # 2026-12-30T09:00:00Z
RETIRED_AT = NOW - 86400
ISSUER = "https://gateway.example.com"
BODY = '{"model": "assistente-clinico", "messages": [{"role": "user", "content": "Perché?"}]}\n'


def fixture_key(name: str) -> Ed25519PrivateKey:
    return Ed25519PrivateKey.from_private_bytes(
        hashlib.sha256(f"lgw-receipt-fixture-not-a-secret-{name}".encode()).digest())


def make_keys() -> dict:
    """An active key, a retired one, a revoked one, and one of a type we do not use."""
    def entry(name, **fields):
        jwk = public_jwk(fixture_key(name))
        return {**jwk, "kid": thumbprint(jwk), "use": "sig", **fields}
    return {"keys": [
        entry("active", iat=RETIRED_AT),
        entry("retired", iat=NOW - 90 * 86400, exp=RETIRED_AT),
        entry("revoked", iat=NOW - 90 * 86400, exp=NOW - 3600,
              revoked={"revoked_at": NOW - 3600, "reason": "compromised"}),
        {"kty": "AKP", "alg": "ML-DSA-44", "kid": "a-key-of-a-later-version", "use": "sig", "pub": "AA"},
    ]}


def make_receipts(keys: dict) -> dict:
    active, retired, revoked = (fixture_key(n) for n in ("active", "retired", "revoked"))
    kid = thumbprint(public_jwk(active))
    salt = hashlib.sha256(b"lgw-receipt-fixture-salt").digest()
    header = {"alg": "EdDSA", "typ": TYP, "kid": kid}
    base = {
        "iss": ISSUER, "iat": NOW, "jti": "req_01JG2K8W3N5P", "org": "org_default01", "prj": "prj_default01",
        "key": "key_example0001", "model": "assistente-clinico", "dialect": "chat_completions",
        "attempts": 1, "local": True, "translated": False, "mode": "compatible", "warnings": [], "config": 57,
        "body": {"alg": "sha-256", "hash": body_hash(salt, BODY.encode())},
    }
    full = {
        **base, "attempts": 2, "mode": "compatible", "warnings": ["parameter_dropped:generation.seed"],
        "deployment": "dep_vllmclinico", "constraints": {"local": True, "fallback": True, "mode": "compatible"},
        "guardrails": ["local:org/iban-in-casa", "unread:image"],
    }
    many = {**full, "warnings": [f"parameter_dropped:unknown_field_with_a_long_name_{i:02}" for i in range(32)],
            "warnings_omitted": 8, "guardrails": [f"flag:org/a-rule-with-a-long-name-{i}" for i in range(8)],
            "guardrails_omitted": 2}
    chat = {k: v for k, v in base.items() if k != "key"}
    away = {**base, "local": False, "attempts": 2}
    valid = sign(base, active)
    head, _, signature = valid.split(".")

    def without(name):
        return {k: v for k, v in base.items() if k != name}

    def tampered(**changes):
        payload = b64u(json.dumps({**base, **changes}, separators=(",", ":")).encode())
        return f"{head}.{payload}.{signature}"

    def unsigned(alg, sig):
        return f"{b64u(json.dumps({**header, 'alg': alg}).encode())}.{valid.split('.')[1]}.{sig}"

    linked = {"body": BODY, "salt": b64u(salt)}
    # name, receipt, conditions, the reason a verifier must give (None: valid). Written by
    # hand, not computed: generation fails if `verify` disagrees.
    cases = [
        ("valid", valid, {}, None),
        ("valid, with every optional claim", sign(full, active), {}, None),
        ("valid, warnings cut at 2048 characters", sign(many, active), {}, None),
        ("valid, a request of the console chat has no key", sign(chat, active), {}, None),
        ("valid, a token count says so", sign({**base, "dialect": "messages", "count_tokens": True}, active), {}, None),
        ("valid, a claim of a later version is ignored", sign({**base, "later": {"a": 1}}, active), {}, None),
        ("valid, alg Ed25519 is the same signature", compact({**header, "alg": "Ed25519"}, base, active), {}, None),
        ("valid, signed before the key was retired", sign({**base, "iat": RETIRED_AT - 3600}, retired), {}, None),
        ("valid, 60 seconds after the retirement", sign({**base, "iat": RETIRED_AT + LEEWAY}, retired), {}, None),
        ("valid, every condition met", valid, {"issuer": ISSUER, **linked, "require_local": True}, None),
        ("valid, a remote destination nobody asked about", sign(away, active), {}, None),
        ("two parts", valid.rsplit(".", 1)[0], {}, "malformed"),
        ("signature not base64url", f"{valid.rsplit('.', 1)[0]}.***", {}, "malformed"),
        ("claims are not an object", f"{head}.{b64u(b'[]')}.{signature}", {}, "malformed"),
        ("alg none with an empty signature", unsigned("none", ""), {}, "malformed"),
        ("alg none with a signature", unsigned("none", signature), {}, "header"),
        ("alg HS256", unsigned("HS256", signature), {}, "header"),
        ("typ of the chat token", compact({**header, "typ": "lgw-chat+jwt"}, base, active), {}, "header"),
        ("without typ", compact({"alg": "EdDSA", "kid": kid}, base, active), {}, "header"),
        ("a key inside the receipt",
         compact({**header, "jwk": public_jwk(fixture_key("unknown"))}, base, fixture_key("unknown")), {}, "header"),
        ("an address for the keys inside the receipt",
         compact({**header, "jku": "https://example.com/keys"}, base, active), {}, "header"),
        ("key not in the set", sign(base, fixture_key("unknown")), {}, "unknown_key"),
        ("revoked key, even for a receipt signed before", sign({**base, "iat": NOW - 86400}, revoked), {}, "revoked_key"),
        ("signed by another key", compact(header, base, retired), {}, "signature"),
        ("local changed after signing", tampered(local=False), {}, "signature"),
        ("another request id after signing", tampered(jti="req_01JG2K8W3N5Q"), {}, "signature"),
        ("without local", sign(without("local"), active), {}, "claims"),
        ("without the hash of the body", sign(without("body"), active), {}, "claims"),
        ("an id of a person in key", sign({**base, "key": "cht_michele0001"}, active), {}, "claims"),
        ("61 seconds after the retirement", sign({**base, "iat": RETIRED_AT + LEEWAY + 1}, retired), {}, "after_retirement"),
        ("another issuer", valid, {"issuer": "https://other.example.com"}, "issuer"),
        ("a trailing slash makes another issuer", valid, {"issuer": ISSUER + "/"}, "issuer"),
        ("body without its last newline", valid, {**linked, "body": BODY.rstrip("\n")}, "body"),
        ("another salt", valid, {**linked, "salt": b64u(bytes(32))}, "body"),
        ("a destination that is not local", sign(away, active), {"require_local": True}, "not_local"),
        ("no destination at all", sign({**base, "attempts": 0}, active), {"require_local": True}, "no_attempts"),
    ]
    known, vectors = read_keys(keys), []
    for name, receipt, conditions, expected in cases:
        _, reason = check(receipt, known, conditions)
        if reason != expected:
            sys.exit(f"{name}: verify says {reason!r}, the vector expects {expected!r}")
        vectors.append({"name": name, "receipt": receipt, **({"conditions": conditions} if conditions else {}),
                        "accepted": expected is None, **({"reason": expected} if expected else {})})
    return {"keys": str((FIXTURES / "keys.json").relative_to(ROOT)), "vectors": vectors}


def check(receipt: str, keys: dict, conditions: dict) -> tuple:
    """`verify` with the conditions as a test vector writes them: the body is UTF-8 text."""
    body = conditions.get("body")
    return verify(receipt, keys, conditions.get("issuer"), None if body is None else body.encode(),
                  conditions.get("salt"), conditions.get("require_local", False))


def make_registrations() -> dict:
    # A fake token of snapshot_secrets.py, with the shape of a real one and never valid.
    token = "lgw_node_fixture-not-a-secret-0001"
    key, other = fixture_key("active"), fixture_key("unknown")
    header = {"alg": "EdDSA", "typ": REGISTRATION_TYP, "jwk": public_jwk(key)}
    claims = {"ath": b64u(hashlib.sha256(token.encode()).digest())}
    valid = compact(header, claims, key)
    private = {**public_jwk(key), "d": b64u(bytes(32))}
    cases = [
        ("valid", valid, None),
        ("two parts", valid.rsplit(".", 1)[0], "malformed"),
        ("typ of a receipt", compact({**header, "typ": TYP}, claims, key), "header"),
        ("a kid instead of the key",
         compact({"alg": "EdDSA", "typ": REGISTRATION_TYP, "kid": thumbprint(public_jwk(key))}, claims, key), "header"),
        ("a private part in the key", compact({**header, "jwk": private}, claims, key), "header"),
        ("the public key of another node", compact(header, claims, other), "signature"),
        ("without ath", compact(header, {}, key), "claims"),
        ("the token of another node", compact(header, {"ath": b64u(bytes(32))}, key), "token"),
    ]
    vectors = []
    for name, proof, expected in cases:
        _, reason = verify_registration(proof, token)
        if reason != expected:
            sys.exit(f"{name}: verify_registration says {reason!r}, the vector expects {expected!r}")
        vectors.append({"name": name, "proof": proof, "accepted": expected is None,
                        **({"reason": expected} if expected else {"kid": thumbprint(public_jwk(key))})})
    return {"node_token": token, "vectors": vectors}


def make_event(receipts: dict) -> dict:
    """The constrained event of 0.1.4 as a node of 0.1.8 sends it, with its guardrails and its signed receipt."""
    event = json.loads((ROOT / "spec/fixtures/events/0.1/usage-constrained-local.json").read_text())
    event["id"] = "evt_7e1f4a52-0c9d-4b83-9a6e-2d5c8b1f0e47"
    event["time"] = "2026-12-30T09:00:02.310Z"
    signed = next(v["receipt"] for v in receipts["vectors"] if v["name"] == "valid, with every optional claim")
    event["data"]["guardrails"] = {
        "matches": [{"level": "organization", "rule": "iban-in-casa", "action": "local", "on": "request", "matches": 1}],
        "unread": ["image"],
    }
    event["data"]["signed_receipt"] = signed
    return event


def write(path: pathlib.Path, document):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(document, ensure_ascii=False, indent=2) + "\n")
    print(f"scritto {path.relative_to(ROOT)}")


def main():
    ap = argparse.ArgumentParser(description="Signed receipts of the gateway (ADR-0061)")
    sub = ap.add_subparsers(dest="command", required=True)
    sub.add_parser("make-fixtures")
    v = sub.add_parser("verify")
    v.add_argument("receipt", type=pathlib.Path)
    v.add_argument("keys", type=pathlib.Path)
    v.add_argument("--issuer")
    v.add_argument("--body", type=pathlib.Path)
    v.add_argument("--salt", help="write it as --salt=VALUE: it may start with a dash")
    v.add_argument("--require-local", action="store_true")
    args = ap.parse_args()
    if args.command == "make-fixtures":
        keys = make_keys()
        receipts = make_receipts(keys)
        write(FIXTURES / "keys.json", keys)
        write(FIXTURES / "receipts.json", receipts)
        write(FIXTURES / "registrations.json", make_registrations())
        write(EVENT, make_event(receipts))
        return
    if (args.body is None) != (args.salt is None):
        ap.error("--body and --salt go together")
    body = args.body.read_bytes() if args.body else None
    if args.salt is not None and not definition("Salt").is_valid(args.salt):
        ap.error("--salt is not the value of x-gateway-receipt-salt")
    try:
        keys = read_keys(json.loads(args.keys.read_text()))
    except ValueError as e:
        ap.error(f"{args.keys}: {e}")
    claims, reason = verify(args.receipt.read_text().strip(), keys, args.issuer, body, args.salt, args.require_local)
    if claims is not None:
        print(json.dumps(claims, ensure_ascii=False, indent=2))
    if reason is not None:
        sys.exit(f"refused: {reason}")


if __name__ == "__main__":
    main()
