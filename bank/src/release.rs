//! Signed releases, the `.bank` files. One is eight bytes that say what it is,
//! and then an archive with three files:
//!
//! - `release.bundle` is a git bundle with one commit without parents and one
//!   tag, `v` and the version.
//! - `BANK-MANIFEST.json` describes the bank and lists all files with their
//!   checksums, and also the bundle, the commit and the publisher. Its SHA-256
//!   is the ID of the release. It can only be written in one way, see
//!   [`canonical`].
//! - `BANK-SIGNATURES.json` has the signature of the publisher.
//!
//! An encrypted release is all of this in an `age` file with a passphrase.

use std::io::{Read, Write};
use std::rc::Rc;

use age::scrypt::{Identity, Recipient};
use age::secrecy::SecretString;
use k256::ecdsa::signature::hazmat::{PrehashSigner, PrehashVerifier};
use k256::ecdsa::{Signature, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sha3::Sha3_256;

use crate::git::{Id, MAX_FILES, Objects, id_from_hex, read_bundle};
use crate::okb::{self, Registry};
use crate::{Files, Invalid, Result, from_hex, hex, invalid, tar};

const MAGIC: &[u8] = b"BANK\x01\r\n\x1a";
const ENCRYPTED: &[u8] = b"age-encryption.org/v1\n";
const FORMAT: &str = "bank@1";
const SIGNATURES_FORMAT: &str = "bank-signatures@1";
const DOMAIN: &[u8] = b"bank@1/publisher\0";
const NAMES: [&str; 3] = ["release.bundle", "BANK-MANIFEST.json", "BANK-SIGNATURES.json"];
const LIMITS: [usize; 3] = [1 << 30, 64 << 20, 1 << 20];

/// The largest clear release, in bytes.
pub const MAX_RELEASE: usize = (1 << 30) + 4096;

/// Work factor for passphrases: about a second, and 256 MiB of memory.
const WORK: u8 = 18;

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: String,
    pub bank: Bank,
    pub profile: Profile,
    pub release: Info,
    pub publisher_id: String,
    pub bundle: Bundle,
    pub files: Vec<File>,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Bank {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub version: String,
    #[serde(default, rename = "type", skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub profile: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub information_level: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub license: String,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub okf_version: String,
    pub okb_version: String,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Info {
    pub tag: String,
    pub commit: String,
    pub tree: String,
    pub source_commit: String,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub size: usize,
    pub sha256: String,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub path: String,
    pub size: usize,
    pub sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signatures {
    format: String,
    entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    role: String,
    publisher_id: String,
    algorithm: String,
    public_key: String,
    signature: String,
}

/// A release that passed every check.
pub struct Release {
    pub manifest: Manifest,
    /// Names exactly this release.
    pub id: String,
    pub files: Files,
    /// The manifest as it was signed, and the signature. With these the files
    /// can be checked again later.
    pub signed: [Vec<u8>; 2],
    pub commit: Id,
    /// The commit and all it reaches.
    pub objects: Objects,
}

pub fn is_encrypted(data: &[u8]) -> bool {
    data.starts_with(ENCRYPTED)
}

/// Checks a clear release completely.
pub fn verify(data: &[u8]) -> Result<Release> {
    if is_encrypted(data) {
        return invalid("the release is encrypted");
    }
    if data.len() > MAX_RELEASE {
        return invalid(format!("the release is larger than {MAX_RELEASE} bytes"));
    }
    let Some(archive) = data.strip_prefix(MAGIC) else { return invalid("not a bank of version 1") };
    let [bundle, manifest_bytes, signatures] = tar::read(archive, NAMES, LIMITS)?;

    let manifest = check_manifest(manifest_bytes, signatures)?;
    if manifest.bundle != (Bundle { size: bundle.len(), sha256: hex(&Sha256::digest(bundle)) }) {
        return invalid("the git bundle is not the one that was signed");
    }

    let (objects, commit, reference) = read_bundle(bundle)?;
    let found = objects.commit(&commit)?;
    if !found.parents.is_empty() {
        return invalid("the git bundle holds more than one commit");
    }
    let files = objects.files(&found.tree)?;
    let (registry, okf_version) = okb::open(&files)?;
    if registry.version.is_empty() || reference != format!("refs/tags/v{}", registry.version) {
        return invalid(format!(
            "the version of the bank is {:?}, but the tag is {reference}",
            registry.version
        ));
    }
    let release = &manifest.release;
    if release.tag != format!("v{}", registry.version)
        || id_from_hex(&release.commit) != Some(commit)
        || id_from_hex(&release.tree) != Some(found.tree)
    {
        return invalid("the commit, the tree or the tag is not the one that was signed");
    }
    if manifest.profile != (Profile { okf_version, okb_version: registry.okb_version.clone() })
        || manifest.bank != Bank::from(registry)
    {
        return invalid("the description of the bank is not the one that was signed");
    }
    if !manifest.lists(&files) {
        return invalid("the files are not the ones that were signed");
    }
    let id = hex(&Sha256::digest(manifest_bytes));
    let signed = [manifest_bytes.to_vec(), signatures.to_vec()];
    Ok(Release { manifest, id, files, signed, commit, objects })
}

/// Checks that the publisher signed a manifest, but not the files it lists.
pub fn check_manifest(manifest_bytes: &[u8], signatures: &[u8]) -> Result<Manifest> {
    let manifest: Manifest = json(manifest_bytes, "manifest")?;
    if manifest.format != FORMAT {
        return invalid(format!("the manifest has the format {:?}", manifest.format));
    }
    if canonical(&manifest) != manifest_bytes {
        return invalid("the manifest is not in its canonical form");
    }
    check_signature(signatures, &manifest.publisher_id, &Sha256::digest(manifest_bytes))?;
    Ok(manifest)
}

impl Manifest {
    /// Whether these are exactly the files that were signed.
    pub fn lists(&self, files: &Files) -> bool {
        self.files == inventory(files)
    }
}

fn json<T: for<'a> Deserialize<'a>>(data: &[u8], what: &str) -> Result<T> {
    serde_json::from_slice(data).map_err(|error| Invalid(format!("the {what}: {error}")))
}

/// The one way to write a manifest.
fn canonical(value: &impl Serialize) -> Vec<u8> {
    let text = serde_json::to_string(value).expect("plain data can be written");
    // Outside strings, none of these appear.
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => result.push_str(&format!("\\u{:04x}", c as u32)),
            _ => result.push(c),
        }
    }
    result.into_bytes()
}

fn inventory(files: &Files) -> Vec<File> {
    files
        .iter()
        .map(|(path, data)| File {
            path: path.clone(),
            size: data.len(),
            sha256: hex(&Sha256::digest(&**data)),
        })
        .collect()
}

impl From<Registry> for Bank {
    fn from(bank: Registry) -> Self {
        Bank {
            id: bank.id,
            name: bank.name,
            description: bank.description,
            version: bank.version,
            kind: bank.kind,
            profile: bank.profile,
            languages: bank.languages,
            information_level: bank.information_level,
            license: bank.license,
        }
    }
}

/// What the publisher signs.
fn signing_digest(manifest_digest: &[u8]) -> Vec<u8> {
    Sha256::new().chain_update(DOMAIN).chain_update(manifest_digest).finalize().to_vec()
}

/// The ID of a public key in its uncompressed form.
fn publisher_id(public_key: &[u8]) -> String {
    hex(&Sha3_256::digest(hex(public_key)))
}

fn check_signature(data: &[u8], publisher: &str, manifest_digest: &[u8]) -> Result<()> {
    let signatures: Signatures = json(data, "signature")?;
    // The reader of JSON also takes a list for an object.
    let plain: serde_json::Value = json(data, "signature")?;
    if !plain["entries"][0].is_object() {
        return invalid("the signature is not a JSON object");
    }
    let [entry] = signatures.entries.as_slice() else { return invalid("a release has one signature") };
    if signatures.format != SIGNATURES_FORMAT
        || entry.role != "publisher"
        || entry.algorithm != "ES256K"
        || entry.publisher_id != publisher
    {
        return invalid("the signature is not one by the publisher");
    }
    let key = from_hex(&entry.public_key).filter(|key| key.len() == 65 && key[0] == 4);
    let Some(key) = key.filter(|key| publisher_id(key) == publisher) else {
        return invalid("the key does not belong to the publisher");
    };
    let signature = from_hex(&entry.signature).and_then(|bytes| Signature::from_slice(&bytes).ok());
    let low = signature.filter(|signature| signature.normalize_s() == *signature);
    let verified = VerifyingKey::from_sec1_bytes(&key).ok().zip(low).is_some_and(|(key, signature)| {
        key.verify_prehash(&signing_digest(manifest_digest), &signature).is_ok()
    });
    if verified { Ok(()) } else { invalid("the signature is wrong") }
}

/// The private key of a publisher.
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

    fn public(&self) -> Vec<u8> {
        self.0.verifying_key().to_sec1_point(false).as_bytes().to_vec()
    }

    pub fn publisher_id(&self) -> String {
        publisher_id(&self.public())
    }
}

/// What to release.
pub struct Draft<'a> {
    pub files: &'a Files,
    pub version: &'a str,
    /// The commit that is released.
    pub source_commit: &'a Id,
    /// In seconds since 1970.
    pub time: u64,
}

/// Refuses versions that cannot be the name of a git tag.
pub fn check_version(version: &str) -> Result<()> {
    let plain = version.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-+".contains(&byte));
    if version.is_empty()
        || !plain
        || version.contains("..")
        || version.ends_with('.')
        || version.ends_with(".lock")
    {
        return invalid(format!("{version:?} is not a version, such as 1.2.0"));
    }
    Ok(())
}

/// Makes a signed release and returns it with the bytes of its file.
pub fn make(draft: &Draft, key: &Key) -> Result<(Release, Vec<u8>)> {
    check_version(draft.version)?;
    let mut files = draft.files.clone();
    if files.len() > MAX_FILES {
        return invalid(format!("a bank can hold {MAX_FILES} files"));
    }
    let registry = files.get(okb::REGISTRY).ok_or_else(|| Invalid("there is no bank.yaml".to_string()))?;
    let registry = okb::with_version(registry, draft.version)?;
    files.insert(okb::REGISTRY.to_string(), Rc::new(registry));
    okb::check(&files)?;
    let (registry, okf_version) = okb::open(&files)?;

    let mut objects = Objects::default();
    let tree = objects.add_files(&files)?;
    let commit = objects.add_commit(&tree, &[], draft.time, &format!("Release {}", draft.version));
    let tag = format!("v{}", draft.version);
    let bundle = objects.bundle(&commit, &format!("refs/tags/{tag}"))?;
    let manifest = Manifest {
        format: FORMAT.to_string(),
        profile: Profile { okf_version, okb_version: registry.okb_version.clone() },
        bank: registry.into(),
        release: Info {
            tag,
            commit: hex(&commit),
            tree: hex(&tree),
            source_commit: hex(draft.source_commit),
            created_at: date(draft.time),
        },
        publisher_id: key.publisher_id(),
        bundle: Bundle { size: bundle.len(), sha256: hex(&Sha256::digest(&bundle)) },
        files: inventory(&files),
    };
    let manifest = canonical(&manifest);
    let digest = signing_digest(&Sha256::digest(&manifest));
    let signature: Signature =
        key.0.sign_prehash(&digest).map_err(|error| Invalid(format!("cannot sign: {error}")))?;
    let signatures = canonical(&Signatures {
        format: SIGNATURES_FORMAT.to_string(),
        entries: vec![Entry {
            role: "publisher".to_string(),
            publisher_id: key.publisher_id(),
            algorithm: "ES256K".to_string(),
            public_key: hex(&key.public()),
            signature: hex(&signature.normalize_s().to_bytes()),
        }],
    });
    let mut data = MAGIC.to_vec();
    data.extend_from_slice(&tar::write(&[
        (NAMES[0], &bundle),
        (NAMES[1], &manifest),
        (NAMES[2], &signatures),
    ]));
    // Nothing leaves that would be refused when it is read.
    Ok((verify(&data)?, data))
}

/// A time as `2026-10-27T12:00:00Z`.
pub fn date(time: u64) -> String {
    let (mut days, seconds) = (time / 86400, time % 86400);
    let mut year = 1970;
    let leap = |year: u64| year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    while days >= 365 + u64::from(leap(year)) {
        days -= 365 + u64::from(leap(year));
        year += 1;
    }
    let mut month = 1;
    for length in [31, 28 + u64::from(leap(year)), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    format!("{year:04}-{month:02}-{:02}T{hour:02}:{minute:02}:{second:02}Z", days + 1)
}

/// Encrypts a clear release with a passphrase.
pub fn encrypt(release: &[u8], passphrase: &str) -> Result<Vec<u8>> {
    if passphrase.is_empty() {
        return invalid("the passphrase is empty");
    }
    let mut recipient = Recipient::new(SecretString::from(passphrase.to_string()));
    recipient.set_work_factor(WORK);
    let encryptor = age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
        .map_err(|error| Invalid(error.to_string()))?;
    let mut result = Vec::new();
    let mut writer = encryptor.wrap_output(&mut result).expect("writing to memory cannot fail");
    writer.write_all(release).and_then(|()| writer.finish()).expect("writing to memory cannot fail");
    Ok(result)
}

/// The clear release inside an encrypted one.
pub fn decrypt(data: &[u8], passphrase: &str) -> Result<Vec<u8>> {
    let mut identity = Identity::new(SecretString::from(passphrase.to_string()));
    identity.set_max_work_factor(WORK);
    let failed = |error: &dyn std::fmt::Display| Invalid(format!("cannot decrypt the release: {error}"));
    let decryptor = age::Decryptor::new_buffered(data).map_err(|error| failed(&error))?;
    let reader = decryptor
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .map_err(|error| failed(&error))?;
    let mut release = Vec::new();
    reader.take(MAX_RELEASE as u64 + 1).read_to_end(&mut release).map_err(|error| failed(&error))?;
    if !release.starts_with(MAGIC) {
        return invalid("there is no bank of version 1 inside");
    }
    Ok(release)
}
