//! Secrets of the control plane: encryption with the master key, random tokens and ids.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use hkdf::Hkdf;
use lgw_config::Secret;
use rand::RngExt;
use sha2::Sha256;

/// AES-256-GCM with a key derived from `GATEWAY_MASTER_KEY` (HKDF-SHA256). Every sealed
/// value is bound to its context (for example the provider id) as associated data, so a
/// ciphertext copied into another row does not decrypt.
pub struct Vault {
    cipher: Aes256Gcm,
}

#[derive(Debug, thiserror::Error)]
#[error("sealed value does not decrypt with this master key and context")]
pub struct OpenError;

impl Vault {
    pub fn new(master_key: &Secret) -> Self {
        let hk = Hkdf::<Sha256>::new(Some(b"lgw-master-key-v1"), master_key.expose().as_bytes());
        let mut okm = [0u8; 32];
        hk.expand(b"aes-256-gcm", &mut okm)
            .expect("32 bytes is a valid HKDF output length");
        Self {
            cipher: Aes256Gcm::new(&Key::<Aes256Gcm>::from(okm)),
        }
    }

    /// `nonce (12 bytes) || ciphertext`.
    pub fn seal(&self, context: &str, plain: &[u8]) -> Vec<u8> {
        seal_with(&self.cipher, context, plain)
    }

    pub fn open(&self, context: &str, sealed: &[u8]) -> Result<Vec<u8>, OpenError> {
        open_with(&self.cipher, context, sealed)
    }
}

/// A data key of one organization (AES-256-GCM), for payloads. It is stored sealed with
/// the master key; destroying the sealed copy makes everything it encrypted unreadable.
pub struct DataKey {
    cipher: Aes256Gcm,
}

impl DataKey {
    /// A new random key and its copy sealed for `context`.
    pub fn generate(vault: &Vault, context: &str) -> (Self, Vec<u8>) {
        let raw: [u8; 32] = random_bytes();
        let sealed = vault.seal(context, &raw);
        (Self::from_raw(raw), sealed)
    }

    /// The key from its sealed copy.
    pub fn unseal(vault: &Vault, context: &str, sealed: &[u8]) -> Result<Self, OpenError> {
        let raw: [u8; 32] = vault
            .open(context, sealed)?
            .try_into()
            .map_err(|_| OpenError)?;
        Ok(Self::from_raw(raw))
    }

    fn from_raw(raw: [u8; 32]) -> Self {
        Self {
            cipher: Aes256Gcm::new(&Key::<Aes256Gcm>::from(raw)),
        }
    }

    /// `nonce (12 bytes) || ciphertext`, bound to `context`.
    pub fn seal(&self, context: &str, plain: &[u8]) -> Vec<u8> {
        seal_with(&self.cipher, context, plain)
    }

    pub fn open(&self, context: &str, sealed: &[u8]) -> Result<Vec<u8>, OpenError> {
        open_with(&self.cipher, context, sealed)
    }
}

fn seal_with(cipher: &Aes256Gcm, context: &str, plain: &[u8]) -> Vec<u8> {
    let nonce_bytes: [u8; 12] = random_bytes();
    let ct = cipher
        .encrypt(
            &Nonce::from(nonce_bytes),
            Payload {
                msg: plain,
                aad: context.as_bytes(),
            },
        )
        .expect("AES-GCM encryption does not fail on in-memory input");
    let mut out = nonce_bytes.to_vec();
    out.extend(ct);
    out
}

fn open_with(cipher: &Aes256Gcm, context: &str, sealed: &[u8]) -> Result<Vec<u8>, OpenError> {
    if sealed.len() < 12 {
        return Err(OpenError);
    }
    let (nonce, ct) = sealed.split_at(12);
    let nonce: [u8; 12] = nonce.try_into().map_err(|_| OpenError)?;
    cipher
        .decrypt(
            &Nonce::from(nonce),
            Payload {
                msg: ct,
                aad: context.as_bytes(),
            },
        )
        .map_err(|_| OpenError)
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    rand::rng().fill(&mut b);
    b
}

/// 40 alphanumeric characters (about 238 bits), unbiased.
pub fn random_secret() -> String {
    rand::rng()
        .sample_iter(rand::distr::Alphanumeric)
        .take(40)
        .map(char::from)
        .collect()
}

/// A new token with its public parts: `(secret, hash, prefix, last_four)`.
pub struct NewToken {
    pub secret: String,
    pub hash: String,
    pub prefix: String,
    pub last_four: String,
}

/// `kind` is the fixed start: `lgw_` for client keys, `lgw_adm_`, `lgw_node_`, `lgw_setup_`.
pub fn new_token(kind: &str) -> NewToken {
    let body = random_secret();
    let secret = format!("{kind}{body}");
    NewToken {
        hash: hash_token(&secret),
        prefix: format!("{kind}{}", &body[..4]),
        last_four: body[body.len() - 4..].to_string(),
        secret,
    }
}

/// Same format as the key hashes in the snapshot (`sha256:<hex>`).
pub fn hash_token(token: &str) -> String {
    lgw_config::hash_api_key(token)
}

/// Opaque id with a type prefix: a UUIDv7 in hex, so ids sort by creation time and serve
/// as pagination cursors.
pub fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", uuid::Uuid::now_v7().simple())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_values_are_bound_to_key_and_context() {
        let vault = Vault::new(&Secret::new("test-master-key"));
        let sealed = vault.seal("provider:prv_1", b"sk-test");
        assert_eq!(vault.open("provider:prv_1", &sealed).unwrap(), b"sk-test");
        assert!(vault.open("provider:prv_2", &sealed).is_err());
        let other = Vault::new(&Secret::new("another-master-key"));
        assert!(other.open("provider:prv_1", &sealed).is_err());
    }

    #[test]
    fn data_keys_are_sealed_with_the_master_key() {
        let vault = Vault::new(&Secret::new("test-master-key"));
        let (key, sealed_key) = DataKey::generate(&vault, "datakey:org_1");
        let ct = key.seal("payload:req_1", b"hello");
        let again = DataKey::unseal(&vault, "datakey:org_1", &sealed_key).unwrap();
        assert_eq!(again.open("payload:req_1", &ct).unwrap(), b"hello");
        assert!(again.open("payload:req_2", &ct).is_err());
        assert!(DataKey::unseal(&vault, "datakey:org_2", &sealed_key).is_err());
    }

    #[test]
    fn tokens_and_ids_have_the_documented_shape() {
        let t = new_token("lgw_adm_");
        assert!(t.secret.starts_with("lgw_adm_") && t.secret.len() == 48);
        assert!(t.secret.starts_with(&t.prefix) && t.secret.ends_with(&t.last_four));
        assert_eq!(t.hash, hash_token(&t.secret));
        let id = new_id("org");
        assert!(id.starts_with("org_") && id.len() == 36);
    }
}
