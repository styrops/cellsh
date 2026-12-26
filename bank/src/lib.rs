//! Banks: reads, checks and makes signed releases (`.bank` files), and the git
//! objects they are made of. Knows nothing about the machine it runs on.

pub mod git;
pub mod key;
mod okb;
mod release;
mod tar;

use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

pub use key::Key;
pub use release::{
    Draft, MAX_RELEASE, Manifest, Release, check_manifest, check_version, date, decrypt, encrypt,
    is_encrypted, make, verify,
};

/// The files of a bank by path, sorted by the bytes of the path.
pub type Files = BTreeMap<String, Rc<Vec<u8>>>;

/// Why something is refused, in words for a person.
#[derive(Debug, PartialEq)]
pub struct Invalid(pub String);

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Invalid {}

pub type Result<T> = std::result::Result<T, Invalid>;

fn invalid<T>(reason: impl Into<String>) -> Result<T> {
    Err(Invalid(reason.into()))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u32>> = text.chars().map(|c| c.to_digit(16)).collect();
    let digits = digits.filter(|digits| digits.len().is_multiple_of(2))?;
    Some(digits.chunks(2).map(|pair| (pair[0] * 16 + pair[1]) as u8).collect())
}
