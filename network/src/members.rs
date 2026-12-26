//! Who is in a network. A person signs the list, with a key that is in no
//! cell. In it, each cell signs the key that it uses for connections, so its
//! name, its ID and its connections belong together.

use std::collections::HashSet;

use cellsh_bank::{from_hex, hex, key};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Result;
use crate::suite::{Identity, is_signed, noise};

const FORMAT: &str = "cellsh-network-1";
const MAX_MEMBERS: usize = 1000;
const MAX_PURPOSE: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub name: String,
    pub id: String,
    pub suite: u32,
    /// What it is there for, in the words of the person who signs the list.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub purpose: String,
    pub public_key: String,
    /// For connections. It can change while the ID stays.
    pub exchange_key: String,
    /// By the cell, for the key above.
    pub signature: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    format: String,
    /// What people call the network.
    pub name: String,
    /// Grows with each change, so an old list cannot come back.
    pub number: u64,
    /// In seconds since 1970. After that nobody in it is believed.
    pub until: u64,
    /// How many days it counts from each change.
    pub days: u64,
    pub members: Vec<Member>,
}

/// The list as text, so it is clear which bytes are signed.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signed {
    list: String,
    suite: u32,
    public_key: String,
    signature: String,
}

/// Names are also hosts in addresses.
pub fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.bytes().all(|byte| byte.is_ascii_digit())
        && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// What is signed says what it is for, so no signature can be used elsewhere.
fn digest(purpose: &str, parts: &[&[u8]]) -> Vec<u8> {
    let mut sum = Sha256::new();
    sum.update(format!("{FORMAT} {purpose}\n"));
    for part in parts {
        sum.update((part.len() as u64).to_be_bytes());
        sum.update(part);
    }
    sum.finalize().to_vec()
}

fn exchange_digest(network: &str, name: &str, exchange_key: &str) -> Vec<u8> {
    digest("connections", &[network.as_bytes(), name.as_bytes(), exchange_key.as_bytes()])
}

impl Member {
    /// `network` is the ID of the network.
    pub fn new(network: &str, name: &str, identity: &Identity, exchange_key: &[u8]) -> Result<Self> {
        let exchange_key = hex(exchange_key);
        let signature = identity.sign(&exchange_digest(network, name, &exchange_key))?;
        Ok(Member {
            name: name.to_string(),
            id: identity.id(),
            suite: identity.suite,
            purpose: String::new(),
            public_key: hex(&identity.public()),
            exchange_key,
            signature: hex(&signature),
        })
    }

    pub fn exchange_key(&self) -> Vec<u8> {
        from_hex(&self.exchange_key).unwrap_or_default()
    }

    fn check(&self, network: &str) -> Result<()> {
        let wrong = |what: &str| Err(format!("in the list of members, {} {what}", self.name));
        if !is_name(&self.name) {
            return Err("in the list of members, there is a name that is not valid".to_string());
        }
        if self.purpose.chars().count() > MAX_PURPOSE || self.purpose.chars().any(char::is_control) {
            return wrong(&format!("has a purpose that is not one line of at most {MAX_PURPOSE} characters"));
        }
        let public = from_hex(&self.public_key).unwrap_or_default();
        if key::id(&public) != self.id {
            return wrong("has an ID that is not of its key");
        }
        // Others can go on without the one that is ahead of this version.
        if noise(self.suite).is_none() {
            return Ok(());
        }
        let digest = exchange_digest(network, &self.name, &self.exchange_key);
        let signature = from_hex(&self.signature).unwrap_or_default();
        if !is_signed(self.suite, &public, &digest, &signature) {
            return wrong("did not sign its key for connections");
        }
        Ok(())
    }
}

impl List {
    pub fn new(name: &str, days: u64) -> Self {
        let (format, members) = (FORMAT.to_string(), Vec::new());
        List { format, name: name.to_string(), number: 0, until: 0, days, members }
    }

    /// Signs the list as it is now, which makes it the newest.
    pub fn sign(&mut self, identity: &Identity, now: u64) -> Result<String> {
        self.number += 1;
        self.until = now + self.days * 24 * 3600;
        let list = serde_json::to_string(self).map_err(|error| error.to_string())?;
        let signature = identity.sign(&digest("members", &[list.as_bytes()]))?;
        let public_key = hex(&identity.public());
        let signed = Signed { list, suite: identity.suite, public_key, signature: hex(&signature) };
        // Nothing leaves that would be refused when it is read.
        let text = serde_json::to_string(&signed).map_err(|error| error.to_string())?;
        List::read(&text, &identity.id()).map(|_| text)
    }

    /// Reads a list by the owner of a network, whose ID is known. Whether it
    /// is too old is another question.
    pub fn read(text: &str, network: &str) -> Result<Self> {
        let signed: Signed =
            serde_json::from_str(text).map_err(|_| "the list of members is damaged".to_string())?;
        let public = from_hex(&signed.public_key).unwrap_or_default();
        let signature = from_hex(&signed.signature).unwrap_or_default();
        if key::id(&public) != network {
            return Err("the list of members is by somebody else".to_string());
        }
        if !is_signed(signed.suite, &public, &digest("members", &[signed.list.as_bytes()]), &signature) {
            return Err("the list of members is not signed right".to_string());
        }
        let list: List =
            serde_json::from_str(&signed.list).map_err(|_| "the list of members is damaged".to_string())?;
        if list.format != FORMAT || list.members.len() > MAX_MEMBERS {
            return Err("the list of members is not one that this version of cellsh knows".to_string());
        }
        let mut taken = HashSet::new();
        for member in &list.members {
            member.check(network)?;
            if ![&member.name, &member.id, &member.exchange_key].into_iter().all(|text| taken.insert(text)) {
                return Err(format!("in the list of members, {} is there twice", member.name));
            }
        }
        Ok(list)
    }

    /// Whether it counts. `least` is the number of a list that was seen
    /// before.
    pub fn check_age(&self, least: u64, now: u64) -> Result<()> {
        if self.number < least {
            return Err("the list of members is older than one that was here before".to_string());
        }
        if self.until <= now {
            return Err(format!("the list of members is too old. `cellsh network renew {}`", self.name));
        }
        Ok(())
    }

    fn usable(&self) -> impl Iterator<Item = &Member> {
        self.members.iter().filter(|member| noise(member.suite).is_some())
    }

    pub fn named(&self, name: &str) -> Option<&Member> {
        self.usable().find(|member| member.name == name)
    }

    pub fn with_id(&self, id: &str) -> Option<&Member> {
        self.usable().find(|member| member.id == id)
    }

    pub fn with_exchange_key(&self, key: &[u8]) -> Option<&Member> {
        self.usable().find(|member| member.exchange_key() == key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite::{ECDSA, LONG};

    fn identity(suite: u32) -> Identity {
        Identity::parse(suite, &Identity::secret().unwrap()).unwrap()
    }

    fn list(owner: &Identity) -> List {
        let mut list = List::new("hall-1", 30);
        for (number, suite) in [ECDSA, LONG].into_iter().enumerate() {
            let member =
                Member::new(&owner.id(), &format!("cell-{number}"), &identity(suite), &[number as u8; 32]);
            list.members.push(member.unwrap());
        }
        list
    }

    #[test]
    fn a_list_by_the_owner_is_read_with_keys_of_any_length() {
        for suite in [ECDSA, LONG] {
            let owner = identity(suite);
            let mut list = list(&owner);
            let text = list.sign(&owner, 1000).unwrap();
            let read = List::read(&text, &owner.id()).unwrap();
            assert_eq!(read, list);
            assert_eq!((read.number, read.until), (1, 1000 + 30 * 24 * 3600));
            assert_eq!(read.named("cell-1").unwrap().suite, LONG);
            assert!(read.members[1].public_key.len() > 4000);
        }
    }

    #[test]
    fn no_changed_byte_is_accepted() {
        let owner = identity(ECDSA);
        let text = list(&owner).sign(&owner, 1000).unwrap();
        for at in (0..text.len()).step_by(37) {
            let mut bytes = text.clone().into_bytes();
            bytes[at] = if bytes[at] == b'1' { b'2' } else { b'1' };
            assert!(List::read(&String::from_utf8(bytes).unwrap(), &owner.id()).is_err(), "{at}");
        }
        assert!(List::read(&text, &identity(ECDSA).id()).is_err());
    }

    #[test]
    fn a_name_cannot_be_given_the_connections_of_another() {
        let owner = identity(ECDSA);
        for change in [
            |list: &mut List| list.members[0].exchange_key = "ab".repeat(32),
            |list: &mut List| list.members[0].name = "other".to_string(),
            |list: &mut List| list.members[0].id = list.members[1].id.clone(),
            |list: &mut List| list.members[1] = list.members[0].clone(),
        ] {
            let mut list = list(&owner);
            change(&mut list);
            assert!(list.sign(&owner, 1000).is_err());
        }
    }

    #[test]
    fn a_purpose_is_one_line() {
        let owner = identity(ECDSA);
        for (purpose, is_fine) in [("Pump in hall 1, å", true), ("a\nb", false), (&"x".repeat(201), false)] {
            let mut list = list(&owner);
            list.members[0].purpose = purpose.to_string();
            assert_eq!(list.sign(&owner, 1000).is_ok(), is_fine, "{purpose}");
        }
    }

    #[test]
    fn old_lists_do_not_count() {
        let owner = identity(ECDSA);
        let mut list = list(&owner);
        list.sign(&owner, 1000).unwrap();
        list.sign(&owner, 1000).unwrap();
        assert!(list.check_age(2, 1001).is_ok());
        assert!(list.check_age(3, 1001).is_err());
        assert!(list.check_age(2, list.until).is_err());
    }

    /// The others go on, and the one with the unknown keys is no member.
    #[test]
    fn a_member_with_unknown_keys_is_left_out() {
        let owner = identity(ECDSA);
        let mut list = list(&owner);
        list.members[1].suite = 77;
        let read = List::read(&list.sign(&owner, 1000).unwrap(), &owner.id()).unwrap();
        assert!(read.named("cell-0").is_some() && read.named("cell-1").is_none());
        assert!(read.with_exchange_key(&[1; 32]).is_none());
    }
}
