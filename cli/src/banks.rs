//! Knowledge banks on the machine: `.bank` files, and folders they are opened
//! into.

use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use cellsh_bank::{Draft, Key, MAX_RELEASE, Release, decrypt, encrypt, hex, is_encrypted, make, verify};

use crate::repository::{Repository, Result};

pub const USAGE: &str = "usage: cellsh bank show FILE.bank
       cellsh bank open FILE.bank FOLDER
       cellsh bank export FOLDER FILE.bank --version VERSION --key KEYFILE [--encrypt]
       cellsh bank new-key KEYFILE
options: --passphrase-file FILE   for encrypted files, instead of asking
         --publisher ID           only accept releases by this publisher";

/// How releases are read.
#[derive(Default)]
pub struct Access {
    pub passphrase_file: Option<PathBuf>,
    /// If there are any, all others are refused.
    pub publishers: Vec<String>,
}

impl Access {
    fn passphrase(&self, question: &str) -> Result<String> {
        if let Some(path) = &self.passphrase_file {
            let text = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
            return Ok(text.trim_end_matches(['\r', '\n']).to_string());
        }
        if !io::stdin().is_terminal() {
            return Err("a passphrase is needed: use --passphrase-file".to_string());
        }
        rpassword::prompt_password(question).map_err(|error| error.to_string())
    }

    /// Reads and checks a release.
    pub fn read(&self, path: &Path) -> Result<Release> {
        let name = path.display();
        let size = fs::metadata(path).map_err(|error| format!("{name}: {error}"))?.len();
        // Encryption adds a little.
        if size > MAX_RELEASE as u64 * 101 / 100 {
            return Err(format!("{name}: too large for a release"));
        }
        let mut data = fs::read(path).map_err(|error| format!("{name}: {error}"))?;
        if is_encrypted(&data) {
            let passphrase = self.passphrase(&format!("Passphrase for {name}: "))?;
            data = decrypt(&data, &passphrase).map_err(|error| format!("{name}: {error}"))?;
        }
        let release = verify(&data).map_err(|error| format!("{name}: {error}"))?;
        let publisher = &release.manifest.publisher_id;
        if !self.publishers.is_empty() && !self.publishers.contains(publisher) {
            return Err(format!("{name}: published by {publisher}, which is not an accepted publisher"));
        }
        Ok(release)
    }
}

/// The files of a release, as the cell takes them.
pub fn contents(files: cellsh_bank::Files) -> impl Iterator<Item = (String, Vec<u8>)> {
    files.into_iter().map(|(path, data)| (path, Rc::unwrap_or_clone(data)))
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// `cellsh bank ...`
pub fn command(args: &[String]) -> Result<()> {
    let mut access = Access::default();
    let (mut version, mut key, mut encrypted) = (None, None, false);
    let mut rest = Vec::new();
    let mut given = args.iter();
    while let Some(arg) = given.next() {
        let mut value = || given.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--passphrase-file" => access.passphrase_file = Some(value()?.into()),
            "--publisher" => access.publishers.push(value()?.clone()),
            "--version" => version = Some(value()?.as_str()),
            "--key" => key = Some(value()?.as_str()),
            "--encrypt" => encrypted = true,
            _ if arg.starts_with("--") => return Err(USAGE.to_string()),
            _ => rest.push(arg.as_str()),
        }
    }
    match (rest.as_slice(), version, key, encrypted) {
        (["show", file], None, None, false) => show(&access.read(file.as_ref())?),
        (["open", file, folder], None, None, false) => {
            let release = access.read(file.as_ref())?;
            Repository::create(folder.as_ref(), &release)?;
            println!("{folder} holds {} {}", release.manifest.bank.name, release.manifest.release.tag);
        }
        (["export", folder, file], Some(version), Some(key), _) => {
            export(&access, folder.as_ref(), file.as_ref(), version, key.as_ref(), encrypted)?;
        }
        (["new-key", file], None, None, false) => new_key(file.as_ref())?,
        _ => return Err(USAGE.to_string()),
    }
    Ok(())
}

/// Text from others, which could try to control the terminal.
pub fn plain(text: &str) -> String {
    text.replace(char::is_control, " ")
}

fn show(release: &Release) {
    let manifest = &release.manifest;
    for (name, value) in [
        ("bank", manifest.bank.id.as_str()),
        ("name", &manifest.bank.name),
        ("version", &manifest.bank.version),
        ("created", &manifest.release.created_at),
        ("files", &manifest.files.len().to_string()),
        ("publisher", &manifest.publisher_id),
        ("release", &release.id),
    ] {
        println!("{name:<10} {}", plain(value));
    }
}

fn export(
    access: &Access,
    folder: &Path,
    file: &Path,
    version: &str,
    key: &Path,
    encrypted: bool,
) -> Result<()> {
    let text = |error: cellsh_bank::Invalid| error.to_string();
    let key_text = fs::read_to_string(key).map_err(|error| format!("{}: {error}", key.display()))?;
    let key = Key::parse(&key_text).map_err(|error| format!("{}: {error}", key.display()))?;
    cellsh_bank::check_version(version).map_err(text)?;
    let repository = Repository::open(folder)?;
    let (files, _) = repository.files()?;
    let Some(head) = repository.head else { return Err(format!("{}: there is no commit", folder.display())) };
    if repository.has_tag(&format!("v{version}"))? {
        return Err(format!(
            "version {version} was released before. A release never changes, so use a new version"
        ));
    }
    let draft = Draft { files: &files, version, source_commit: &head, time: now() };
    let (release, mut data) = make(&draft, &key).map_err(text)?;
    if encrypted {
        let passphrase = access.passphrase("New passphrase: ")?;
        if access.passphrase_file.is_none() && access.passphrase("The same again: ")? != passphrase {
            return Err("the two are different".to_string());
        }
        data = encrypt(&data, &passphrase).map_err(text)?;
    }
    write_new(file, &data, false)?;
    repository.add_release(&release).inspect_err(|_| {
        // Without its version in the repository, it must not be used.
        let _ = fs::remove_file(file);
    })?;
    show(&release);
    Ok(())
}

fn new_key(file: &Path) -> Result<()> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
    let text = hex(&bytes);
    let key = Key::parse(&text).map_err(|error| error.to_string())?;
    write_new(file, format!("{text}\n").as_bytes(), true)?;
    println!("publisher  {}", key.publisher_id());
    Ok(())
}

/// Writes a file that may not exist yet.
fn write_new(path: &Path, data: &[u8], secret: bool) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if secret {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = secret;
    let mut file = options.open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    file.write_all(data).and_then(|()| file.sync_all()).map_err(|error| {
        let _ = fs::remove_file(path);
        format!("{}: {error}", path.display())
    })
}
