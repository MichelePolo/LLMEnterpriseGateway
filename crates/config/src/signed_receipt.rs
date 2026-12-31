//! Signed receipts (ADR-0061): a JWT (RFC 7519) in compact form, signed with EdDSA over
//! Ed25519 (RFC 8037) by the node, in the `x-gateway-receipt-jws` header. Whoever has the
//! public keys verifies it later, without a network and without the gateway. Here are also
//! the keys, and the proof with which a node registers its own.
//!
//! Everything is fixed by `spec/schemas/receipt/0.1/receipt.schema.json`; the checks, their
//! order and the reason each one gives are those of the reference implementation
//! `spec/tools/receipt.py`. The test vectors of `spec/fixtures/receipt/0.1/` run against
//! this module.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::jws;

/// JSON Schema of receipts, key sets and registrations.
pub const RECEIPT_SCHEMA: &str =
    include_str!("../../../spec/schemas/receipt/0.1/receipt.schema.json");
/// Explicit type of a receipt (RFC 8725, 3.11).
pub const RECEIPT_TYPE: &str = "lgw-receipt+jwt";
/// Explicit type of the proof of possession.
pub const REGISTRATION_TYPE: &str = "lgw-receipt-key+jwt";
/// Longest compact JWS of the contract: a receipt, or a registration.
pub const MAX_CHARS: usize = 2048;

/// The most warnings a receipt lists, as in `x-gateway-receipt`.
pub const MAX_WARNINGS: usize = 32;
/// How long after the retirement of its key a receipt may be dated: the time a node takes
/// to know, and clocks slightly apart.
pub const LEEWAY_SECONDS: i64 = 60;

/// What a receipt says. The order of the fields is the one of the reference.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Claims {
    pub iss: String,
    pub iat: i64,
    pub jti: String,
    pub org: String,
    pub prj: String,
    /// Absent for the console chat, whose id in the ledger names a person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub model: String,
    pub dialect: String,
    /// Only `Some(true)`, for `/v1/messages/count_tokens`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count_tokens: Option<bool>,
    pub attempts: usize,
    pub local: bool,
    pub translated: bool,
    pub mode: String,
    /// `code:field`, or `code`; at most [`MAX_WARNINGS`].
    pub warnings: Vec<String>,
    /// How many warnings are not listed; absent when they all are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnings_omitted: Option<usize>,
    /// The content rules that matched the request and what they could not read, as the
    /// receipt lists them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guardrails: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guardrails_omitted: Option<usize>,
    pub config: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deployment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub constraints: Option<Value>,
    pub body: BodyHash,
}

/// The fingerprint of the request body, salted: only who has the salt can link the two.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BodyHash {
    pub alg: &'static str,
    pub hash: String,
}

impl BodyHash {
    pub fn new(salt: &[u8; 32], body: &[u8]) -> Self {
        Self {
            alg: "sha-256",
            hash: body_hash(salt, body),
        }
    }
}

fn body_hash(salt: &[u8], body: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(salt);
    h.update(body);
    URL_SAFE_NO_PAD.encode(h.finalize())
}

/// A salt for one receipt: random, and used for that one only.
pub fn new_salt() -> [u8; 32] {
    crate::secrets::random()
}

/// The salt as `x-gateway-receipt-salt` carries it.
pub fn encode_salt(salt: &[u8; 32]) -> String {
    URL_SAFE_NO_PAD.encode(salt)
}

/// Characters of `bytes` bytes in base64url without padding.
fn encoded_len(bytes: usize) -> usize {
    (bytes * 4).div_ceil(3)
}

/// Signs a receipt, at most [`MAX_CHARS`] characters: warnings leave from the last, and
/// `warnings_omitted` counts them. `None` when it does not fit even without warnings.
pub fn sign(mut claims: Claims, kid: &str, key: &SigningKey) -> Option<String> {
    let header = json!({"alg": "EdDSA", "typ": RECEIPT_TYPE, "kid": kid});
    let omit = |claims: &mut Claims, n: usize| {
        claims.warnings.truncate(claims.warnings.len() - n);
        *claims.warnings_omitted.get_or_insert(0) += n;
    };
    if claims.warnings.len() > MAX_WARNINGS {
        let extra = claims.warnings.len() - MAX_WARNINGS;
        omit(&mut claims, extra);
    }
    let around = encoded_len(header.to_string().len()) + encoded_len(64) + 2;
    let len =
        |c: &Claims| around + encoded_len(serde_json::to_vec(c).expect("claims serialize").len());
    while len(&claims) > MAX_CHARS {
        if claims.warnings.is_empty() {
            return None;
        }
        omit(&mut claims, 1);
    }
    Some(jws::compact(&header, &claims, |input| key.sign(input)))
}

/// Why a receipt proves nothing, in the order of the checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    Malformed,
    Header,
    /// The `kid` the set does not have.
    UnknownKey(String),
    RevokedKey,
    Signature,
    Claims,
    AfterRetirement,
}

impl Rejection {
    /// Name used in the output of `lgw` and in the test vectors.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::Header => "header",
            Self::UnknownKey(_) => "unknown_key",
            Self::RevokedKey => "revoked_key",
            Self::Signature => "signature",
            Self::Claims => "claims",
            Self::AfterRetirement => "after_retirement",
        }
    }
}

/// The keys of a JWK Set (`GET /admin/v1/receipt-keys`) that verify receipts.
#[derive(Debug, Clone, Default)]
pub struct KeySet(BTreeMap<String, SetKey>);

#[derive(Debug, Clone)]
struct SetKey {
    /// `None` when the bytes are not a point of the curve: nothing verifies with it.
    key: Option<VerifyingKey>,
    exp: Option<i64>,
    revoked: bool,
}

impl KeySet {
    /// Reads the document. Keys of another type or use are ignored; `Err` says why the
    /// whole set cannot be used: that is a problem of the set, not of a receipt.
    pub fn from_json(document: &Value) -> Result<Self, String> {
        let keys = document["keys"]
            .as_array()
            .filter(|keys| keys.iter().all(Value::is_object))
            .ok_or("not a JWK Set")?;
        let ours: Vec<&Value> = keys
            .iter()
            .filter(|k| k["kty"] == "OKP" && k["crv"] == "Ed25519" && k["use"] == "sig")
            .collect();
        if let Some(e) = validators()
            .key_set
            .iter_errors(&json!({"keys": ours}))
            .next()
        {
            return Err(format!("{e} at {}", e.instance_path()));
        }
        let mut out = BTreeMap::new();
        for k in ours {
            let (kid, x) = (
                k["kid"].as_str().unwrap_or_default(),
                k["x"].as_str().unwrap_or_default(),
            );
            if kid != thumbprint_of(x) {
                return Err(format!("{kid} is not the thumbprint of its key"));
            }
            let entry = SetKey {
                key: jws::public_key(&k["x"]),
                // Through a float: `1798534800.0` is an integer for the schema, and a
                // retirement that does not read would leave the key active.
                exp: k["exp"].as_f64().map(|exp| exp as i64),
                revoked: k.get("revoked").is_some(),
            };
            if out.insert(kid.to_string(), entry).is_some() {
                return Err(format!("{kid} appears twice"));
            }
        }
        Ok(Self(out))
    }
}

/// A genuine receipt. Whether it says what the verifier needs is another question:
/// [`Verified::issuer_is`], [`Verified::body_is`], [`Verified::stayed_local`].
#[derive(Debug, Clone, PartialEq)]
pub struct Verified {
    pub kid: String,
    /// When the key was retired, Unix seconds; `None` for an active key.
    pub retired_at: Option<i64>,
    pub claims: Value,
}

impl Verified {
    /// The installation that wrote it, character by character.
    pub fn issuer_is(&self, issuer: &str) -> bool {
        self.claims["iss"] == issuer
    }

    /// It is about this body, sent with this salt (as in `x-gateway-receipt-salt`).
    pub fn body_is(&self, salt: &str, body: &[u8]) -> bool {
        jws::unb64u(salt).is_some_and(|s| self.claims["body"]["hash"] == body_hash(&s, body))
    }

    /// Every destination the request went to is hosted in house, and there was at least
    /// one: with none `local` is true and says nothing. `Err` names the reason.
    pub fn stayed_local(&self) -> Result<(), &'static str> {
        if self.claims["attempts"].as_f64() == Some(0.0) {
            Err("no_attempts")
        } else if self.claims["local"] != true {
            Err("not_local")
        } else {
            Ok(())
        }
    }
}

/// Whether the shape of a salt is right, before reading anything else.
pub fn is_salt(salt: &str) -> bool {
    validators().salt.is_valid(&Value::String(salt.into()))
}

/// Verifies a receipt with keys the verifier got on their own: never a key, or an address,
/// taken from the receipt.
pub fn verify(receipt: &str, keys: &KeySet) -> Result<Verified, Rejection> {
    let parts = jws::split(receipt).ok_or(Rejection::Malformed)?;
    let v = validators();
    if !v.header.is_valid(&parts.header) {
        return Err(Rejection::Header);
    }
    let kid = parts.header["kid"].as_str().unwrap_or_default();
    let key = keys
        .0
        .get(kid)
        .ok_or_else(|| Rejection::UnknownKey(kid.into()))?;
    if key.revoked {
        return Err(Rejection::RevokedKey);
    }
    let signature = Signature::from_slice(&parts.signature).map_err(|_| Rejection::Signature)?;
    key.key
        .ok_or(Rejection::Signature)?
        .verify_strict(parts.signing_input.as_bytes(), &signature)
        .map_err(|_| Rejection::Signature)?;
    if !v.claims.is_valid(&parts.claims) {
        return Err(Rejection::Claims);
    }
    // As a float: the schema takes any integer, also those that do not fit an i64.
    let iat = parts.claims["iat"].as_f64().ok_or(Rejection::Claims)?;
    if key
        .exp
        .is_some_and(|exp| iat > exp.saturating_add(LEEWAY_SECONDS) as f64)
    {
        return Err(Rejection::AfterRetirement);
    }
    Ok(Verified {
        kid: kid.to_string(),
        retired_at: key.exp,
        claims: parts.claims,
    })
}

/// Why the control plane refused a registration. The node always gets the same 422; the
/// reason goes only to the control plane log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationRejection {
    Malformed,
    Header,
    Signature,
    Claims,
    Token,
}

impl RegistrationRejection {
    /// Name used in logs and in the test vectors.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::Header => "header",
            Self::Signature => "signature",
            Self::Claims => "claims",
            Self::Token => "token",
        }
    }
}

struct Validators {
    header: jsonschema::Validator,
    claims: jsonschema::Validator,
    salt: jsonschema::Validator,
    key_set: jsonschema::Validator,
    registration_header: jsonschema::Validator,
    registration_claims: jsonschema::Validator,
}

fn validators() -> &'static Validators {
    static V: OnceLock<Validators> = OnceLock::new();
    V.get_or_init(|| Validators {
        header: jws::definition(RECEIPT_SCHEMA, "Header"),
        claims: jws::definition(RECEIPT_SCHEMA, "Claims"),
        salt: jws::definition(RECEIPT_SCHEMA, "Salt"),
        key_set: jws::definition(RECEIPT_SCHEMA, "KeySet"),
        registration_header: jws::definition(RECEIPT_SCHEMA, "RegistrationHeader"),
        registration_claims: jws::definition(RECEIPT_SCHEMA, "RegistrationClaims"),
    })
}

/// The public key as a JWK spells it: 32 bytes in base64url.
pub fn encode_key(key: &VerifyingKey) -> String {
    URL_SAFE_NO_PAD.encode(key.to_bytes())
}

/// RFC 7638 thumbprint of a key, the `kid` of its receipts: SHA-256 of the required
/// members of the JWK only, in alphabetical order and without spaces.
pub fn thumbprint(key: &VerifyingKey) -> String {
    thumbprint_of(&encode_key(key))
}

fn thumbprint_of(x: &str) -> String {
    let canonical = format!(r#"{{"crv":"Ed25519","kty":"OKP","x":"{x}"}}"#);
    URL_SAFE_NO_PAD.encode(Sha256::digest(canonical))
}

/// A new key pair for a node.
pub fn new_key() -> SigningKey {
    SigningKey::from_bytes(&crate::secrets::random())
}

/// The public key as a JWK (RFC 8037).
pub fn public_jwk(key: &VerifyingKey) -> Value {
    json!({"kty": "OKP", "crv": "Ed25519", "x": encode_key(key)})
}

/// The key pair as a JWK, `d` included: only for the file of the node.
pub fn private_jwk(key: &SigningKey) -> Value {
    let mut jwk = public_jwk(&key.verifying_key());
    jwk["d"] = Value::String(URL_SAFE_NO_PAD.encode(key.to_bytes()));
    jwk
}

/// The key in the file of a node: a pair, or the public part alone once it was retired.
#[derive(Clone)]
pub enum StoredKey {
    Pair(SigningKey),
    Retired(VerifyingKey),
}

impl StoredKey {
    /// `Err` says what is wrong without quoting the document: it may hold the private part.
    pub fn from_jwk(jwk: &Value) -> Result<Self, &'static str> {
        if jwk["kty"] != "OKP" || jwk["crv"] != "Ed25519" {
            return Err("not an Ed25519 key");
        }
        let public = jws::public_key(&jwk["x"]).ok_or("x is not a public key")?;
        let Some(d) = jwk.get("d") else {
            return Ok(Self::Retired(public));
        };
        let raw = d
            .as_str()
            .and_then(jws::unb64u)
            .and_then(|raw| <[u8; 32]>::try_from(raw).ok())
            .ok_or("d is not a private key")?;
        let pair = SigningKey::from_bytes(&raw);
        if pair.verifying_key() != public {
            return Err("d and x are not of the same key");
        }
        Ok(Self::Pair(pair))
    }

    pub fn public(&self) -> VerifyingKey {
        match self {
            Self::Pair(k) => k.verifying_key(),
            Self::Retired(k) => *k,
        }
    }
}

/// `ath` of a registration: the hash of the node token, as in DPoP (RFC 9449, 4.2).
fn token_hash(node_token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(node_token))
}

/// The proof with which the node that owns `node_token` registers `key`.
pub fn registration_proof(key: &SigningKey, node_token: &str) -> String {
    let jwk = public_jwk(&key.verifying_key());
    jws::compact(
        &json!({"alg": "EdDSA", "typ": REGISTRATION_TYPE, "jwk": jwk}),
        &json!({"ath": token_hash(node_token)}),
        |input| key.sign(input),
    )
}

/// The key of `proof`, if whoever made it holds the private part and made it for
/// `node_token`.
pub fn verify_registration(
    proof: &str,
    node_token: &str,
) -> Result<VerifyingKey, RegistrationRejection> {
    use RegistrationRejection as R;
    let parts = jws::split(proof)
        .filter(|_| proof.len() <= MAX_CHARS)
        .ok_or(R::Malformed)?;
    let v = validators();
    if !v.registration_header.is_valid(&parts.header) {
        return Err(R::Header);
    }
    let key = jws::public_key(&parts.header["jwk"]["x"]).ok_or(R::Signature)?;
    let signature = Signature::from_slice(&parts.signature).map_err(|_| R::Signature)?;
    // Strict: a small-order key would verify signatures nobody made.
    key.verify_strict(parts.signing_input.as_bytes(), &signature)
        .map_err(|_| R::Signature)?;
    if !v.registration_claims.is_valid(&parts.claims) {
        return Err(R::Claims);
    }
    if parts.claims["ath"] != Value::String(token_hash(node_token)) {
        return Err(R::Token);
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: &str = include_str!("../../../spec/fixtures/receipt/0.1/keys.json");
    const RECEIPTS: &str = include_str!("../../../spec/fixtures/receipt/0.1/receipts.json");
    const REGISTRATIONS: &str =
        include_str!("../../../spec/fixtures/receipt/0.1/registrations.json");

    /// The fixture keys of the reference implementation: derived from public strings.
    fn fixture_key(name: &str) -> SigningKey {
        let seed = format!("lgw-receipt-fixture-not-a-secret-{name}");
        SigningKey::from_bytes(&Sha256::digest(seed).into())
    }

    #[test]
    fn the_thumbprint_is_the_one_of_rfc_8037() {
        // RFC 8037, appendix A.2 and A.3.
        let x = Value::String("11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo".into());
        assert_eq!(
            thumbprint(&jws::public_key(&x).unwrap()),
            "kPrK_qmxVWaYVA9wwBF6Iuo3vVzz7TxHCTwXBygrS4k"
        );
    }

    #[test]
    fn the_fixture_keys_have_the_thumbprint_of_the_reference() {
        let doc: Value = serde_json::from_str(KEYS).unwrap();
        for (i, name) in ["active", "retired", "revoked"].iter().enumerate() {
            let key = fixture_key(name).verifying_key();
            assert_eq!(doc["keys"][i]["x"], encode_key(&key), "{name}");
            assert_eq!(doc["keys"][i]["kid"], thumbprint(&key), "{name}");
        }
    }

    fn key_set() -> KeySet {
        KeySet::from_json(&serde_json::from_str(KEYS).unwrap()).unwrap()
    }

    /// The reason a verifier gives with the conditions of a test vector.
    fn check(receipt: &str, keys: &KeySet, c: &Value) -> Result<(), &'static str> {
        let v = verify(receipt, keys).map_err(|r| r.as_str())?;
        if c["issuer"].as_str().is_some_and(|i| !v.issuer_is(i)) {
            return Err("issuer");
        }
        if let (Some(body), Some(salt)) = (c["body"].as_str(), c["salt"].as_str())
            && !v.body_is(salt, body.as_bytes())
        {
            return Err("body");
        }
        if c["require_local"] == true {
            v.stayed_local()?;
        }
        Ok(())
    }

    #[test]
    fn the_receipt_vectors_get_the_reasons_of_the_reference() {
        let doc: Value = serde_json::from_str(RECEIPTS).unwrap();
        let vectors = doc["vectors"].as_array().unwrap();
        assert!(vectors.len() >= 36);
        for v in vectors {
            let got = check(v["receipt"].as_str().unwrap(), &key_set(), &v["conditions"]);
            assert_eq!(got.is_ok(), v["accepted"] == true, "{}", v["name"]);
            assert_eq!(got.err(), v["reason"].as_str(), "{}", v["name"]);
        }
    }

    #[test]
    fn a_key_set_that_cannot_be_trusted_is_refused_whole() {
        let doc: Value = serde_json::from_str(KEYS).unwrap();
        let broken = |change: fn(&mut Value)| {
            let mut d = doc.clone();
            change(&mut d);
            KeySet::from_json(&d).err()
        };
        assert_eq!(broken(|_| {}), None);
        assert!(broken(|d| d["keys"][0]["kid"] = d["keys"][1]["kid"].clone()).is_some());
        let twice = broken(|d| {
            let k = d["keys"][0].clone();
            d["keys"].as_array_mut().unwrap().push(k);
        });
        assert!(twice.unwrap().ends_with("appears twice"));
        assert!(broken(|d| d["keys"][0]["iat"] = json!("yesterday")).is_some());
        // Without `exp` a revoked key would look active to a verifier that reads only it.
        let without_exp = broken(|d| {
            d["keys"][2].as_object_mut().unwrap().remove("exp");
        });
        assert!(without_exp.is_some());
        // However the number is written, a retired key is not an active one.
        for (exp, at) in [(json!(1.0), 1), (json!(1e30), i64::MAX)] {
            let mut d = doc.clone();
            d["keys"][1]["exp"] = exp;
            let kid = d["keys"][1]["kid"].as_str().unwrap();
            assert_eq!(KeySet::from_json(&d).unwrap().0[kid].exp, Some(at));
        }
        for not_a_set in [json!([]), json!({}), json!({"keys": [1]})] {
            assert!(KeySet::from_json(&not_a_set).is_err(), "{not_a_set}");
        }
    }

    fn claims(warnings: usize) -> Claims {
        Claims {
            iss: "https://gateway.example.com".into(),
            iat: 1_798_621_200,
            jti: "req_01JG2K8W3N5P".into(),
            org: "org_default01".into(),
            prj: "prj_default01".into(),
            key: Some("key_example0001".into()),
            model: "assistente-clinico".into(),
            dialect: "chat_completions".into(),
            count_tokens: None,
            attempts: 1,
            local: true,
            translated: false,
            mode: "compatible".into(),
            warnings: (0..warnings)
                .map(|i| format!("parameter_dropped:unknown_field_with_a_long_name_{i:02}"))
                .collect(),
            warnings_omitted: None,
            guardrails: None,
            guardrails_omitted: None,
            config: 57,
            deployment: None,
            constraints: None,
            body: BodyHash::new(&[7; 32], b"{}"),
        }
    }

    #[test]
    fn a_signed_receipt_verifies_and_is_the_one_of_the_reference() {
        let (key, doc) = (
            fixture_key("active"),
            serde_json::from_str::<Value>(RECEIPTS).unwrap(),
        );
        let kid = thumbprint(&key.verifying_key());
        let receipt = sign(claims(0), &kid, &key).unwrap();
        let v = verify(&receipt, &key_set()).unwrap();
        assert_eq!((v.kid.as_str(), v.retired_at), (kid.as_str(), None));
        assert!(v.body_is(&encode_salt(&[7; 32]), b"{}"));
        assert!(!v.body_is(&encode_salt(&[8; 32]), b"{}"));
        // The same claims as the first vector, but for the body.
        let reference = verify(doc["vectors"][0]["receipt"].as_str().unwrap(), &key_set());
        let mut reference = reference.unwrap().claims;
        reference["body"] = v.claims["body"].clone();
        assert_eq!(v.claims, reference);
    }

    #[test]
    fn a_long_receipt_loses_its_last_warnings_and_counts_them() {
        let key = fixture_key("active");
        let kid = thumbprint(&key.verifying_key());
        let receipt = sign(claims(40), &kid, &key).unwrap();
        assert!(receipt.len() <= MAX_CHARS);
        let v = verify(&receipt, &key_set()).unwrap().claims;
        let listed = v["warnings"].as_array().unwrap().len();
        assert_eq!(listed as u64 + v["warnings_omitted"].as_u64().unwrap(), 40);
        assert!(v["warnings"][0].as_str().unwrap().ends_with("_00"));
        // One more would not fit.
        let mut one_more = claims(listed + 1);
        one_more.warnings_omitted = Some(40 - listed - 1);
        let shorter = verify(&sign(one_more, &kid, &key).unwrap(), &key_set()).unwrap();
        assert_eq!(shorter.claims["warnings"], v["warnings"]);
        // Short warnings: the limit is their number.
        let mut short = claims(0);
        short.warnings = (0..33).map(|i| format!("w:{i}")).collect();
        let v = verify(&sign(short, &kid, &key).unwrap(), &key_set()).unwrap();
        assert_eq!(v.claims["warnings"].as_array().unwrap().len(), MAX_WARNINGS);
        assert_eq!(v.claims["warnings_omitted"], 1);
        // Nothing left to drop.
        let mut huge = claims(3);
        huge.iss = format!("https://{}", "a".repeat(2000));
        assert_eq!(sign(huge, &kid, &key), None);
    }

    #[test]
    fn a_stored_key_is_a_whole_pair_or_the_public_part_alone() {
        let key = fixture_key("active");
        let jwk = private_jwk(&key);
        assert!(matches!(StoredKey::from_jwk(&jwk), Ok(StoredKey::Pair(k)) if k == key));
        let public = public_jwk(&key.verifying_key());
        let retired = StoredKey::from_jwk(&public).ok().unwrap();
        assert!(matches!(retired, StoredKey::Retired(_)));
        assert_eq!(retired.public(), key.verifying_key());
        let mut mixed = jwk.clone();
        mixed["d"] = private_jwk(&fixture_key("unknown"))["d"].clone();
        for bad in [json!({}), json!({"kty": "OKP", "crv": "Ed25519"}), mixed] {
            assert!(StoredKey::from_jwk(&bad).is_err());
        }
    }

    #[test]
    fn the_registration_vectors_get_the_reasons_of_the_reference() {
        let doc: Value = serde_json::from_str(REGISTRATIONS).unwrap();
        let token = doc["node_token"].as_str().unwrap();
        let vectors = doc["vectors"].as_array().unwrap();
        assert!(vectors.len() >= 8);
        for v in vectors {
            let name = v["name"].as_str().unwrap();
            match verify_registration(v["proof"].as_str().unwrap(), token) {
                Ok(key) => {
                    assert_eq!(v["accepted"], true, "{name}");
                    assert_eq!(v["kid"], thumbprint(&key), "{name}");
                }
                Err(r) => assert_eq!(v["reason"], r.as_str(), "{name}"),
            }
        }
    }

    #[test]
    fn a_proof_is_good_only_for_the_token_it_was_made_for() {
        let key = fixture_key("active");
        let proof = registration_proof(&key, "lgw_node_one");
        assert_eq!(
            verify_registration(&proof, "lgw_node_one"),
            Ok(key.verifying_key())
        );
        assert_eq!(
            verify_registration(&proof, "lgw_node_two"),
            Err(RegistrationRejection::Token)
        );
        let long = format!("{proof}{}", "A".repeat(MAX_CHARS));
        assert_eq!(
            verify_registration(&long, "lgw_node_one"),
            Err(RegistrationRejection::Malformed)
        );
    }

    /// The identity point: with it as public key a fixed signature verifies any message.
    #[test]
    fn a_small_order_key_cannot_be_registered() {
        let mut identity = [0u8; 32];
        identity[0] = 1;
        let jwk = json!({"kty": "OKP", "crv": "Ed25519", "x": URL_SAFE_NO_PAD.encode(identity)});
        let mut forged = [0u8; 64];
        forged[0] = 1;
        let forged = Signature::from_bytes(&forged);
        let key = VerifyingKey::from_bytes(&identity).unwrap();
        assert!(ed25519_dalek::Verifier::verify(&key, b"anything", &forged).is_ok());
        let proof = jws::compact(
            &json!({"alg": "EdDSA", "typ": REGISTRATION_TYPE, "jwk": jwk}),
            &json!({"ath": token_hash("lgw_node_one")}),
            |_| forged,
        );
        assert_eq!(
            verify_registration(&proof, "lgw_node_one"),
            Err(RegistrationRejection::Signature)
        );
    }
}
