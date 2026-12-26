//! Keys that sign, and the IDs that come from them.

use k256::ecdsa::signature::hazmat::{PrehashSigner, PrehashVerifier};
use k256::ecdsa::{Signature, SigningKey, VerifyingKey};
use sha3::{Digest, Sha3_256};

use crate::{Invalid, Result, from_hex, hex, invalid};

/// A private key.
pub struct Key(SigningKey);

impl Key {
    /// Reads 32 bytes written as 64 hexadecimal digits.
    pub fn parse(text: &str) -> Result<Self> {
        let key = from_hex(text.trim()).filter(|bytes| bytes.len() == 32);
        match key.and_then(|bytes| SigningKey::from_slice(&bytes).ok()) {
            Some(key) => Ok(Key(key)),
            None => invalid("a key is 64 hexadecimal digits"),
        }
    }

    /// The public key in its uncompressed form.
    pub fn public(&self) -> Vec<u8> {
        self.0.verifying_key().to_sec1_point(false).as_bytes().to_vec()
    }

    pub fn id(&self) -> String {
        id(&self.public())
    }

    /// Signs a checksum of 32 bytes.
    pub fn sign(&self, digest: &[u8]) -> Result<Vec<u8>> {
        let signature: Signature =
            self.0.sign_prehash(digest).map_err(|error| Invalid(format!("cannot sign: {error}")))?;
        Ok(signature.normalize_s().to_bytes().to_vec())
    }
}

/// The ID of a public key.
pub fn id(public_key: &[u8]) -> String {
    hex(&Sha3_256::digest(hex(public_key)))
}

/// Whether a signature of a checksum is by the owner of a public key. There
/// is only one form of each that is accepted.
pub fn is_signed(public_key: &[u8], digest: &[u8], signature: &[u8]) -> bool {
    let key = Some(public_key).filter(|key| key.len() == 65 && key[0] == 4);
    let key = key.and_then(|key| VerifyingKey::from_sec1_bytes(key).ok());
    let low = Signature::from_slice(signature).ok().filter(|signature| signature.normalize_s() == *signature);
    key.zip(low).is_some_and(|(key, signature)| key.verify_prehash(digest, &signature).is_ok())
}
