//! Compact JWS (RFC 7515) as our own tokens use it: Ed25519, JSON header and claims, each
//! checked against a definition of its schema. Shared by the chat token (ADR-0036) and the
//! signed receipts (ADR-0061), so both read base64url and JSON in the same way.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Serialize;
use serde_json::{Value, json};

/// Base64url as the reference implementations read it: no padding, any trailing bits.
const B64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::RequireNone)
        .with_decode_allow_trailing_bits(true),
);

pub(crate) fn unb64u(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() {
        return None;
    }
    B64.decode(text).ok()
}

/// A compact JWS taken apart, nothing verified yet.
pub(crate) struct Parts<'a> {
    pub header: Value,
    pub claims: Value,
    pub signature: Vec<u8>,
    /// What the signature covers: the first two parts as they are.
    pub signing_input: &'a str,
}

/// `None` unless there are three base64url parts, the first two JSON objects.
pub(crate) fn split(token: &str) -> Option<Parts<'_>> {
    let (signing_input, signature) = token.rsplit_once('.')?;
    let (header, claims) = signing_input.split_once('.')?;
    let json = |part: &str| -> Option<Value> {
        serde_json::from_slice::<Value>(&unb64u(part)?)
            .ok()
            .filter(Value::is_object)
    };
    Some(Parts {
        header: json(header)?,
        claims: json(claims)?,
        signature: unb64u(signature)?,
        signing_input,
    })
}

/// Header and claims in compact form, with the signature `sign` makes of them.
pub(crate) fn compact(
    header: &Value,
    claims: &impl Serialize,
    sign: impl FnOnce(&[u8]) -> Signature,
) -> String {
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).expect("claims serialize"))
    );
    let signature = sign(input.as_bytes());
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
}

/// The Ed25519 key in the `x` of a JWK.
pub(crate) fn public_key(x: &Value) -> Option<VerifyingKey> {
    let raw = <[u8; 32]>::try_from(unb64u(x.as_str()?)?).ok()?;
    VerifyingKey::from_bytes(&raw).ok()
}

/// The validator of `#/$defs/<name>` of an embedded schema.
pub(crate) fn definition(schema: &str, name: &str) -> jsonschema::Validator {
    let schema: Value = serde_json::from_str(schema).expect("embedded schema is JSON");
    let s = json!({"$defs": schema["$defs"], "$ref": format!("#/$defs/{name}")});
    jsonschema::validator_for(&s).expect("embedded schema compiles")
}
