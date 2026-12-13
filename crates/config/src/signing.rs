//! Signature and identity of a distributed snapshot (ADR-0020). The control plane signs
//! the exact bytes of the body with Ed25519; a node verifies them with the public key of
//! its `GATEWAY_SNAPSHOT_PUBLIC_KEY` startup parameter before applying anything.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

/// Response header that carries the signature.
pub const SIGNATURE_HEADER: &str = "x-gateway-snapshot-signature";
/// Response header with the snapshot version.
pub const VERSION_HEADER: &str = "x-gateway-snapshot-version";
/// Request header with the version the node has applied.
pub const APPLIED_VERSION_HEADER: &str = "x-gateway-applied-version";

/// Why a signature or a public key was refused.
#[derive(Debug, thiserror::Error)]
pub enum SigningError {
    #[error("public key is not 32 base64-encoded bytes")]
    PublicKey,
    #[error("signature header is not `ed25519=<base64 of 64 bytes>`")]
    Format,
    #[error("signature does not match the body")]
    Mismatch,
}

/// `"sha256:<hex>"` of the body: the HTTP `ETag` of a snapshot, quotes included.
pub fn etag(body: &[u8]) -> String {
    format!("\"sha256:{}\"", hex::encode(Sha256::digest(body)))
}

/// Value of [`SIGNATURE_HEADER`] for `body`.
pub fn sign(key: &SigningKey, body: &[u8]) -> String {
    format!("ed25519={}", STANDARD.encode(key.sign(body).to_bytes()))
}

/// Public key as published by the Admin API and read from the startup parameter.
pub fn encode_public_key(key: &VerifyingKey) -> String {
    STANDARD.encode(key.to_bytes())
}

/// Parses a public key written by [`encode_public_key`].
pub fn parse_public_key(raw: &str) -> Result<VerifyingKey, SigningError> {
    let bytes: [u8; 32] = STANDARD
        .decode(raw.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or(SigningError::PublicKey)?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| SigningError::PublicKey)
}

/// Checks `header` (the value of [`SIGNATURE_HEADER`]) against `body`. Strict
/// verification: no malleable or small-order signatures.
pub fn verify(key: &VerifyingKey, body: &[u8], header: &str) -> Result<(), SigningError> {
    let encoded = header
        .trim()
        .strip_prefix("ed25519=")
        .ok_or(SigningError::Format)?;
    let bytes: [u8; 64] = STANDARD
        .decode(encoded)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or(SigningError::Format)?;
    key.verify_strict(body, &Signature::from_bytes(&bytes))
        .map_err(|_| SigningError::Mismatch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_round_trip_and_bind_the_body() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let public = parse_public_key(&encode_public_key(&key.verifying_key())).unwrap();
        let header = sign(&key, b"{\"version\":1}");
        verify(&public, b"{\"version\":1}", &header).unwrap();
        assert!(matches!(
            verify(&public, b"{\"version\":2}", &header),
            Err(SigningError::Mismatch)
        ));
        assert!(matches!(
            verify(&public, b"{}", "rsa=abc"),
            Err(SigningError::Format)
        ));
        let other = SigningKey::from_bytes(&[8u8; 32]).verifying_key();
        assert!(verify(&other, b"{\"version\":1}", &header).is_err());
        assert!(etag(b"x").starts_with("\"sha256:"));
    }
}
