"""Reference implementation of `secrets` in the snapshot (ADR-0032), for fixtures and checks.

The provider credentials travel as one JWE (RFC 7516, general JSON serialization): the
content is encrypted once with A256GCM, and the content key is wrapped with A256KW for each
active node (`kid` = node id). A node's key-wrapping key is derived from its token with
HKDF-SHA256 (RFC 5869): salt `lgw-node-secrets-v1`, info `A256KW`, 32 bytes. A node does not
know its own id: it finds its entry by trying the recipients, since A256KW (RFC 3394) checks
integrity and fails with any other key.

Usage:
  python3 spec/tools/snapshot_secrets.py make-fixture   rewrite spec/fixtures/snapshot/0.7/example.json
  python3 spec/tools/snapshot_secrets.py open FILE   print the content (token from LGW_NODE_TOKEN)

Requires `cryptography`. The fixture tokens below are fake: they open only the fixture.
"""
import base64, json, os, pathlib, sys

from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF
from cryptography.hazmat.primitives.keywrap import InvalidUnwrap, aes_key_unwrap, aes_key_wrap

ROOT = pathlib.Path(__file__).resolve().parents[2]
SALT = b"lgw-node-secrets-v1"
INFO = b"A256KW"
PROTECTED = {"enc": "A256GCM", "cty": "application/json"}

# Fake nodes of the fixture: id and token. Not secrets, never valid on an installation.
FIXTURE_NODES = {
    "node_fixture0001": "lgw_node_fixture-not-a-secret-0001",
    "node_fixture0002": "lgw_node_fixture-not-a-secret-0002",
}
FIXTURE_CONTENT = {
    "providers": {
        "prv_anthropic01": {"credential": "sk-ant-fixture-not-a-secret"},
        "prv_ollama0001": {"credential": "fixture-vllm-token-not-a-secret"},
    }
}


def b64u(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode("ascii")


def unb64u(text: str) -> bytes:
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def node_key(token: str) -> bytes:
    """The key-wrapping key of a node, derived from its token."""
    return HKDF(algorithm=hashes.SHA256(), length=32, salt=SALT, info=INFO).derive(token.encode())


def seal(content: dict, recipients: dict) -> dict:
    """JWE of `content` for `recipients` ({node_id: key-wrapping key})."""
    cek = AESGCM.generate_key(bit_length=256)
    iv = os.urandom(12)
    protected = b64u(json.dumps(PROTECTED, separators=(",", ":")).encode())
    plain = json.dumps(content, separators=(",", ":")).encode()
    sealed = AESGCM(cek).encrypt(iv, plain, protected.encode("ascii"))
    return {
        "protected": protected,
        "recipients": [
            {"header": {"alg": "A256KW", "kid": node_id}, "encrypted_key": b64u(aes_key_wrap(kek, cek))}
            for node_id, kek in sorted(recipients.items())
        ],
        "iv": b64u(iv),
        "ciphertext": b64u(sealed[:-16]),
        "tag": b64u(sealed[-16:]),
    }


def open_secrets(jwe: dict, token: str) -> tuple:
    """(kid of the matching recipient, content) for the node holding `token`; LookupError if
    the node is not a recipient."""
    header = json.loads(unb64u(jwe["protected"]))
    if header.get("enc") != "A256GCM":
        raise ValueError(f"unsupported enc {header.get('enc')}")
    kek = node_key(token)
    for entry in jwe["recipients"]:
        if entry["header"]["alg"] != "A256KW":
            continue
        try:
            cek = aes_key_unwrap(kek, unb64u(entry["encrypted_key"]))
        except InvalidUnwrap:
            continue
        plain = AESGCM(cek).decrypt(unb64u(jwe["iv"]), unb64u(jwe["ciphertext"]) + unb64u(jwe["tag"]), jwe["protected"].encode("ascii"))
        return entry["header"]["kid"], json.loads(plain)
    raise LookupError("this node is not a recipient of secrets")


def make_fixture():
    src = ROOT / "spec/fixtures/snapshot/0.6/example.json"
    dst = ROOT / "spec/fixtures/snapshot/0.7/example.json"
    doc = json.loads(src.read_text())
    doc["schema_version"] = "0.7.0"
    for p in doc["providers"]:
        if p["id"] == "prv_ollama0001":
            p["extra_headers"] = {"x-tenant": "fixture"}
        if p["id"] in FIXTURE_CONTENT["providers"]:
            p["has_credential"] = True
    keys = {node_id: node_key(token) for node_id, token in FIXTURE_NODES.items()}
    out = {}
    for k, v in doc.items():
        out[k] = v
        if k == "installation":
            out["secrets"] = seal(FIXTURE_CONTENT, keys)
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_text(json.dumps(out, ensure_ascii=False, indent=2) + "\n")
    print(f"scritto {dst.relative_to(ROOT)}")


if __name__ == "__main__":
    if sys.argv[1:2] == ["make-fixture"]:
        make_fixture()
    elif sys.argv[1:2] == ["open"] and len(sys.argv) == 3:
        jwe = json.loads(pathlib.Path(sys.argv[2]).read_text())["secrets"]
        kid, content = open_secrets(jwe, os.environ["LGW_NODE_TOKEN"])
        print(json.dumps({"kid": kid, **content}, indent=2))
    else:
        print(__doc__)
        sys.exit(2)
