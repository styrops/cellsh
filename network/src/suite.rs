//! The keys of a cell. Which kinds of keys and signatures there are is only
//! known here. A suite has a number, which is written next to everything that
//! is signed, and nothing else may expect keys of a certain length. So a suite
//! that also withstands quantum computers can be added next to this one.

use cellsh_bank::{Key, hex, key};

use crate::Result;

/// ECDSA with secp256k1 to sign, X25519 for connections.
pub const ECDSA: u32 = 1;

/// Only for tests: the same with keys and signatures as long as those of
/// ML-DSA.
#[cfg(test)]
pub const LONG: u32 = 200;

#[cfg(test)]
const FILLING: [u8; 2000] = [7; 2000];

/// The connections of a suite, in the words of the Noise protocol.
pub fn noise(suite: u32) -> Option<&'static str> {
    match suite {
        ECDSA => Some("Noise_IK_25519_AESGCM_SHA256"),
        #[cfg(test)]
        LONG => Some("Noise_IK_25519_AESGCM_SHA256"),
        _ => None,
    }
}

pub fn is_signed(suite: u32, public_key: &[u8], digest: &[u8], signature: &[u8]) -> bool {
    match suite {
        ECDSA => key::is_signed(public_key, digest, signature),
        #[cfg(test)]
        LONG => match (public_key.strip_suffix(&FILLING), signature.strip_suffix(&FILLING)) {
            (Some(public_key), Some(signature)) => key::is_signed(public_key, digest, signature),
            _ => false,
        },
        _ => false,
    }
}

/// What a cell, or the person who decides about a network, signs with.
pub struct Identity {
    pub suite: u32,
    key: Key,
}

impl Identity {
    /// Reads what [`Identity::secret`] made.
    pub fn parse(suite: u32, secret: &str) -> Result<Self> {
        if noise(suite).is_none() {
            return Err(format!("this version of cellsh does not know keys of the kind {suite}"));
        }
        Ok(Identity { suite, key: Key::parse(secret).map_err(|error| error.to_string())? })
    }

    /// A new secret, as text.
    pub fn secret() -> Result<String> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
        Ok(hex(&bytes))
    }

    pub fn public(&self) -> Vec<u8> {
        #[cfg(test)]
        if self.suite == LONG {
            return [&self.key.public(), &FILLING[..]].concat();
        }
        self.key.public()
    }

    /// The checksum of the public key.
    pub fn id(&self) -> String {
        key::id(&self.public())
    }

    pub fn sign(&self, digest: &[u8]) -> Result<Vec<u8>> {
        let signature = self.key.sign(digest).map_err(|error| error.to_string())?;
        #[cfg(test)]
        if self.suite == LONG {
            return Ok([&signature, &FILLING[..]].concat());
        }
        Ok(signature)
    }
}
