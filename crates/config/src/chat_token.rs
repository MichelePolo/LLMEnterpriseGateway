//! The console chat token (ADR-0036): a JWT (RFC 7519) in compact form, signed with EdDSA
//! over Ed25519 (RFC 8037) by the control plane, verified by the nodes with the public keys
//! of the snapshot, without calling anyone.
//!
//! Header and claims are fixed by `spec/schemas/chat/0.1/token.schema.json`; the checks,
//! their order and the reason each one gives are those of the reference implementation
//! `spec/tools/chat_token.py` (docs/spec/inference-api.md#token-della-chat). The test
//! vectors of `spec/fixtures/chat/0.1/tokens.json` run against [`verify`].

use std::sync::OnceLock;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{ChatTokenKey, Snapshot, jws};

/// JSON Schema of header and claims.
pub const TOKEN_SCHEMA: &str = include_str!("../../../spec/schemas/chat/0.1/token.schema.json");
/// Explicit type of the token (RFC 8725, 3.11).
pub const TOKEN_TYPE: &str = "lgw-chat+jwt";
/// The only audience: the inference API of the nodes.
pub const AUDIENCE: &str = "lgw-inference";
/// Tolerance for clocks slightly apart between control plane and nodes.
pub const LEEWAY_SECONDS: i64 = 30;
/// Longest lifetime a node accepts, `exp - iat`.
pub const MAX_LIFETIME_SECONDS: i64 = 900;

/// What a token says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    pub iss: String,
    pub aud: String,
    /// The console user.
    pub sub: String,
    pub org: String,
    pub prj: String,
    pub iat: i64,
    pub exp: i64,
    pub jti: String,
}

/// Why a node refused a token. Clients always get the same 401; the reason goes only to
/// the node log, so whoever tries forged tokens does not learn which check failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    Malformed,
    Header,
    UnknownKey,
    Signature,
    Claims,
    Issuer,
    Audience,
    NotYetValid,
    Expired,
    Lifetime,
    Project,
    ChatDisabled,
}

impl Rejection {
    /// Name used in logs and in the test vectors.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::Header => "header",
            Self::UnknownKey => "unknown_key",
            Self::Signature => "signature",
            Self::Claims => "claims",
            Self::Issuer => "issuer",
            Self::Audience => "audience",
            Self::NotYetValid => "not_yet_valid",
            Self::Expired => "expired",
            Self::Lifetime => "lifetime",
            Self::Project => "project",
            Self::ChatDisabled => "chat_disabled",
        }
    }
}

struct Validators {
    header: jsonschema::Validator,
    claims: jsonschema::Validator,
}

fn validators() -> &'static Validators {
    static V: OnceLock<Validators> = OnceLock::new();
    V.get_or_init(|| Validators {
        header: jws::definition(TOKEN_SCHEMA, "Header"),
        claims: jws::definition(TOKEN_SCHEMA, "Claims"),
    })
}

/// Signs `claims` with the key `kid`: the compact token the console sends as
/// `Authorization: Bearer`.
pub fn sign(claims: &Claims, kid: &str, key: &SigningKey) -> String {
    let header = json!({"alg": "EdDSA", "typ": TOKEN_TYPE, "kid": kid});
    jws::compact(&header, claims, |input| key.sign(input))
}

/// The public key as the snapshot carries it.
pub fn public_jwk(kid: &str, key: &VerifyingKey) -> ChatTokenKey {
    ChatTokenKey {
        kty: "OKP".into(),
        crv: "Ed25519".into(),
        kid: kid.into(),
        x: URL_SAFE_NO_PAD.encode(key.to_bytes()),
    }
}

/// The claims of `token` if a node accepts it at `now` (Unix seconds) with `snapshot`.
pub fn verify(token: &str, snapshot: &Snapshot, now: i64) -> Result<Claims, Rejection> {
    let parts = jws::split(token).ok_or(Rejection::Malformed)?;
    let v = validators();
    if !v.header.is_valid(&parts.header) {
        return Err(Rejection::Header);
    }
    let chat = snapshot.chat();
    let kid = parts.header["kid"].as_str().unwrap_or_default();
    let jwk = chat
        .and_then(|c| c.token_keys.iter().find(|k| k.kid == kid))
        .ok_or(Rejection::UnknownKey)?;
    let public = jws::public_key(&Value::String(jwk.x.clone())).ok_or(Rejection::Signature)?;
    let signature = Signature::from_slice(&parts.signature).map_err(|_| Rejection::Signature)?;
    public
        .verify_strict(parts.signing_input.as_bytes(), &signature)
        .map_err(|_| Rejection::Signature)?;
    if !v.claims.is_valid(&parts.claims) {
        return Err(Rejection::Claims);
    }
    let c: Claims = serde_json::from_value(parts.claims).map_err(|_| Rejection::Claims)?;
    let chat = chat.ok_or(Rejection::UnknownKey)?;
    if c.iss != chat.issuer {
        return Err(Rejection::Issuer);
    }
    if c.aud != AUDIENCE {
        return Err(Rejection::Audience);
    }
    if c.iat > now.saturating_add(LEEWAY_SECONDS) {
        return Err(Rejection::NotYetValid);
    }
    if now >= c.exp.saturating_add(LEEWAY_SECONDS) {
        return Err(Rejection::Expired);
    }
    if c.exp.saturating_sub(c.iat) > MAX_LIFETIME_SECONDS {
        return Err(Rejection::Lifetime);
    }
    if snapshot
        .project(&c.prj)
        .is_none_or(|p| p.organization_id != c.org)
    {
        return Err(Rejection::Project);
    }
    if !snapshot.chat_enabled(&c.org) {
        return Err(Rejection::ChatDisabled);
    }
    Ok(c)
}

/// Id that stands for the key in the usage events of a chat request: `cht_` and the part
/// of the user id after its prefix (`usr_ab12…` → `cht_ab12…`).
pub fn chat_key_id(user_id: &str) -> String {
    let suffix = user_id.split_once('_').map_or(user_id, |(_, s)| s);
    format!("cht_{suffix}")
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    const SNAPSHOT: &str = include_str!("../../../spec/fixtures/snapshot/0.13/example.json");
    const VECTORS: &str = include_str!("../../../spec/fixtures/chat/0.1/tokens.json");

    /// The fixture key of the reference implementation: derived from a public string.
    fn fixture_key(seed: &str) -> SigningKey {
        SigningKey::from_bytes(&Sha256::digest(seed.as_bytes()).into())
    }

    fn snapshot() -> Snapshot {
        Snapshot::from_json(SNAPSHOT.as_bytes()).unwrap()
    }

    #[test]
    fn the_test_vectors_get_the_reasons_of_the_reference() {
        let snap = snapshot();
        let doc: Value = serde_json::from_str(VECTORS).unwrap();
        let now = doc["now"].as_i64().unwrap();
        let vectors = doc["vectors"].as_array().unwrap();
        assert!(vectors.len() >= 21);
        for v in vectors {
            let got = verify(v["token"].as_str().unwrap(), &snap, now);
            let name = v["name"].as_str().unwrap();
            if v["accepted"].as_bool().unwrap() {
                assert!(got.is_ok(), "{name}: {got:?}");
            } else {
                assert_eq!(
                    got.err().map(Rejection::as_str),
                    v["reason"].as_str(),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn a_signed_token_verifies_and_its_key_is_the_fixture_one() {
        let key = fixture_key("lgw-chat-token-fixture-not-a-secret-0001");
        let snap = snapshot();
        let jwk = public_jwk("csk_fixture0001", &key.verifying_key());
        assert_eq!(snap.chat().unwrap().token_keys[0], jwk);
        let now = 1_797_600_000;
        let claims = Claims {
            iss: "http://localhost:5173".into(),
            aud: AUDIENCE.into(),
            sub: "usr_someone0001".into(),
            org: "org_default01".into(),
            prj: "prj_default01".into(),
            iat: now,
            exp: now + 900,
            jti: "ctk_abcdefgh".into(),
        };
        let token = sign(&claims, "csk_fixture0001", &key);
        assert_eq!(verify(&token, &snap, now + 10), Ok(claims));
        assert_eq!(
            verify(&token, &snap, now + 930).err(),
            Some(Rejection::Expired)
        );
    }

    #[test]
    fn without_chat_settings_no_token_is_valid() {
        let mut doc: Value = serde_json::from_str(SNAPSHOT).unwrap();
        doc["installation"].as_object_mut().unwrap().remove("chat");
        let snap = Snapshot::from_json(doc.to_string().as_bytes()).unwrap();
        let vectors: Value = serde_json::from_str(VECTORS).unwrap();
        let valid = vectors["vectors"][0]["token"].as_str().unwrap();
        assert_eq!(
            verify(valid, &snap, vectors["now"].as_i64().unwrap()).err(),
            Some(Rejection::UnknownKey)
        );
    }

    #[test]
    fn the_chat_key_id_keeps_the_user_suffix() {
        assert_eq!(chat_key_id("usr_ab12cd34"), "cht_ab12cd34");
    }
}
