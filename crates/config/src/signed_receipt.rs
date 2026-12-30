//! Signed receipts (ADR-0061): the keys the nodes sign them with and the proof with which
//! a node registers its own.
//!
//! Everything is fixed by `spec/schemas/receipt/0.1/receipt.schema.json`; the checks, their
//! order and the reason each one gives are those of the reference implementation
//! `spec/tools/receipt.py`. The test vectors of `spec/fixtures/receipt/0.1/` run against
//! this module.

use std::sync::OnceLock;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::jws;

/// JSON Schema of receipts, key sets and registrations.
pub const RECEIPT_SCHEMA: &str =
    include_str!("../../../spec/schemas/receipt/0.1/receipt.schema.json");
/// Explicit type of the proof of possession (RFC 8725, 3.11).
pub const REGISTRATION_TYPE: &str = "lgw-receipt-key+jwt";
/// Longest compact JWS of the contract: a receipt, or a registration.
pub const MAX_CHARS: usize = 2048;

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
    registration_header: jsonschema::Validator,
    registration_claims: jsonschema::Validator,
}

fn validators() -> &'static Validators {
    static V: OnceLock<Validators> = OnceLock::new();
    V.get_or_init(|| Validators {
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
    let canonical = format!(
        r#"{{"crv":"Ed25519","kty":"OKP","x":"{}"}}"#,
        encode_key(key)
    );
    URL_SAFE_NO_PAD.encode(Sha256::digest(canonical))
}

/// `ath` of a registration: the hash of the node token, as in DPoP (RFC 9449, 4.2).
fn token_hash(node_token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(node_token))
}

/// The proof with which the node that owns `node_token` registers `key`.
pub fn registration_proof(key: &SigningKey, node_token: &str) -> String {
    let jwk = json!({"kty": "OKP", "crv": "Ed25519", "x": encode_key(&key.verifying_key())});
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
