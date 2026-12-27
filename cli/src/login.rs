//! Logins, which never come into a cell. Each belongs to one address and is
//! sent nowhere else, whatever the rules say.

use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use cellsh_membrane::{Json, Scheme, Site};
use ureq::tls::{Certificate, ClientCert, PemItem, PrivateKey, RootCerts, TlsConfig, parse_pem};

use crate::banks::plain;
use crate::cells;
use crate::membrane;
use crate::repository::Result;

pub const USAGE: &str = "usage: cellsh login add NAME ADDRESS KIND [--authority FILE]
       cellsh login list
       cellsh login remove NAME
kinds: --token                         sent as a bearer token
       --user USER                     with a password
       --header HEADER                 a secret in a header of its own
       --certificate FILE --key FILE   a certificate that shows who you are
The secret is asked for, or read from standard input. The authority is the certificate that
the server's own one is checked with, if it is not a public one.";

/// Shorter secrets would also be found where they mean nothing.
const SHORTEST: usize = 6;

pub struct Login {
    /// Such as `https://example.com`.
    address: String,
    /// What is sent, with the name in small letters.
    pub header: Option<(String, String)>,
    /// The certificate and its key.
    certificate: Option<(String, String)>,
    authority: Option<String>,
    /// What must not come back into the cell.
    secrets: Vec<String>,
}

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

fn folder() -> Result<PathBuf> {
    Ok(cells::home()?.join("logins"))
}

fn file(name: &str) -> Result<PathBuf> {
    let is_name = !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !is_name {
        return Err(format!("{name:?} cannot be the name of a login. Use letters, digits, - and _"));
    }
    Ok(folder()?.join(name))
}

fn certificates(pem: &str) -> Option<Vec<Certificate<'static>>> {
    let mut found = Vec::new();
    for item in parse_pem(pem.as_bytes()) {
        if let PemItem::Certificate(certificate) = item.ok()? {
            found.push(certificate);
        }
    }
    (!found.is_empty()).then_some(found)
}

impl Login {
    pub fn load(name: &str) -> Result<Self> {
        let path = file(name)?;
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(format!("there is no login {name}. Make it with: cellsh login add {name}"));
            }
            Err(error) => return Err(at(&path)(error)),
        };
        Login::read(&text).ok_or_else(|| format!("the login {name} is damaged"))
    }

    /// Reads what is in the file of a login.
    pub fn read(text: &str) -> Option<Self> {
        let json = Json::parse(text).ok()?;
        let get = |field: &str| match json.field(field)? {
            Json::Text(text) => Some(text.clone()),
            _ => None,
        };
        let address = get("address")?;
        let mut secrets: Vec<String> = get("secret").into_iter().collect();
        let header = match (get("user"), get("header"), get("secret")) {
            (Some(user), _, Some(password)) => {
                let both = BASE64_STANDARD.encode(format!("{user}:{password}"));
                secrets.push(both.clone());
                Some(("authorization".to_string(), format!("Basic {both}")))
            }
            (_, Some(header), Some(secret)) => Some((header, secret)),
            (_, _, Some(token)) => Some(("authorization".to_string(), format!("Bearer {token}"))),
            _ => None,
        };
        secrets.retain(|secret| secret.len() >= SHORTEST);
        let certificate = get("certificate").zip(get("key"));
        Some(Login { address, header, certificate, authority: get("authority"), secrets })
    }

    /// Whether some data has the secret or the key in it.
    pub fn is_in(&self, data: &[u8]) -> bool {
        let key = self.certificate.iter().map(|(_, key)| key.clone());
        // As it is in a kubeconfig.
        let encoded = self.certificate.iter().map(|(_, key)| BASE64_STANDARD.encode(key));
        let mut all = self.secrets.iter().cloned().chain(key).chain(encoded);
        all.any(|secret| data.windows(secret.len()).any(|part| part == secret.as_bytes()))
    }

    /// Whether it may be sent to a site.
    pub fn check(&self, site: &Site) -> Result<()> {
        if self.address == site.start() {
            return Ok(());
        }
        Err(format!(
            "the login for the site {} is for {} and not for {}",
            site.name,
            self.address,
            site.start()
        ))
    }

    /// What the connection needs for it. Without an authority of its own the
    /// server must have a public certificate.
    pub fn tls(&self) -> Result<TlsConfig> {
        let mut tls = TlsConfig::builder();
        if let Some((certificate, key)) = &self.certificate {
            let chain = certificates(certificate).ok_or("the login has no valid certificate")?;
            let key = PrivateKey::from_pem(key.as_bytes()).map_err(|_| "the login has no valid key")?;
            tls = tls.client_cert(Some(ClientCert::new_with_certs(&chain, key)));
        }
        if let Some(authority) = &self.authority {
            let roots = certificates(authority).ok_or("the login has no valid authority")?;
            tls = tls.root_certs(RootCerts::Specific(Arc::new(roots)));
        }
        Ok(tls.build())
    }

    pub fn cover(&self) -> Cover {
        Cover::new(self.secrets.clone())
    }
}

/// Puts stars in the place of secrets, in data that comes in parts.
#[derive(Default)]
pub struct Cover {
    secrets: Vec<String>,
    /// The end of what came, where a secret may have begun.
    held: Vec<u8>,
}

impl Cover {
    fn new(secrets: Vec<String>) -> Self {
        Cover { secrets, held: Vec::new() }
    }

    fn hide(&self, data: &mut [u8]) {
        for secret in &self.secrets {
            let mut from = 0;
            while let Some(found) =
                data[from..].windows(secret.len()).position(|part| part == secret.as_bytes())
            {
                data[from + found..][..secret.len()].fill(b'*');
                from += found + secret.len();
            }
        }
    }

    /// The part that can be shown now.
    pub fn part(&mut self, data: Vec<u8>) -> Vec<u8> {
        let longest = self.secrets.iter().map(String::len).max().unwrap_or(0);
        self.held.extend(data);
        let mut all = std::mem::take(&mut self.held);
        self.hide(&mut all);
        self.held = all.split_off(all.len().saturating_sub(longest.saturating_sub(1)));
        all
    }

    /// What was still held.
    pub fn rest(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.held)
    }

    pub fn text(&self, text: &str) -> String {
        self.secrets
            .iter()
            .fold(text.to_string(), |text, secret| text.replace(secret, &"*".repeat(secret.len())))
    }
}

pub fn command(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["add", name, address, options @ ..] => add(name, address, options),
        ["list"] => list(),
        ["remove", name] => {
            let path = file(name)?;
            fs::remove_file(&path).map_err(at(&path))?;
            println!("Removed the login {name}");
            Ok(())
        }
        _ => Err(USAGE.to_string()),
    }
}

fn secret(question: &str) -> Result<String> {
    let secret = if io::stdin().is_terminal() {
        rpassword::prompt_password(question).map_err(|error| error.to_string())?
    } else {
        let mut text = String::new();
        io::stdin().read_to_string(&mut text).map_err(|error| error.to_string())?;
        text
    };
    checked_secret(&secret)
}

pub fn checked_secret(text: &str) -> Result<String> {
    let secret = text.trim_end_matches(['\r', '\n']);
    if secret.is_empty() {
        return Err("the secret is empty".to_string());
    }
    if !secret.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
        return Err("the secret has characters that cannot be sent".to_string());
    }
    Ok(secret.to_string())
}

/// The file of a login, from its parts, if they fit together.
pub fn written(address: &str, mut parts: Vec<(&str, String)>) -> Result<String> {
    let site = Site::parse(address)?;
    if site.wildcard {
        return Err("a login is for one host".to_string());
    }
    for (name, value) in &mut parts {
        match *name {
            "user" if value.contains(':') => {
                return Err("the name of a user cannot have a colon".to_string());
            }
            "header" => *value = cellsh_membrane::header_name(value)?,
            "certificate" | "authority" => {
                certificates(value).ok_or(format!("there is no certificate in PEM for the {name}"))?;
            }
            "key" => {
                PrivateKey::from_pem(value.as_bytes()).map_err(|_| "there is no key in PEM")?;
            }
            _ => {}
        }
    }
    let has = |name| parts.iter().any(|(part, _)| *part == name);
    if site.scheme != Scheme::Https && (has("certificate") || has("authority")) {
        return Err("certificates are only for https".to_string());
    }
    let address = ("address".to_string(), Json::Text(site.start()));
    let parts = parts.into_iter().map(|(name, value)| (name.to_string(), Json::Text(value)));
    Ok(format!("{}\n", Json::Fields([address].into_iter().chain(parts).collect())))
}

/// What is in the file of a login, if there is one.
pub fn stored(name: &str) -> Result<Option<String>> {
    membrane::read(&file(name)?)
}

/// Keeps a login, in place of one with the same name.
pub fn keep(name: &str, written: &str) -> Result<()> {
    let (folder, path) = (folder()?, file(name)?);
    fs::create_dir_all(&folder).map_err(at(&folder))?;
    let temporary = folder.join(format!(".{name}.{}", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).map_err(at(&folder))?;
        options.mode(0o600);
    }
    let write = || {
        options.open(&temporary)?.write_all(written.as_bytes())?;
        fs::rename(&temporary, &path)
    };
    write().map_err(at(&path)).inspect_err(|_| {
        // The first error is the one that matters.
        let _ = fs::remove_file(&temporary);
    })
}

fn add(name: &str, address: &str, options: &[&str]) -> Result<()> {
    let path = file(name)?;
    if path.exists() {
        return Err(format!("there is a login {name} already. To replace it: cellsh login remove {name}"));
    }
    // Before anybody types a secret.
    Site::parse(address)?;
    let mut parts = Vec::new();
    let mut kinds = 0;
    let mut given = options.iter();
    while let Some(option) = given.next() {
        let mut value = || given.next().map(|value| value.to_string()).ok_or(USAGE);
        let read = |path: String| fs::read_to_string(&path).map_err(|error| format!("{path}: {error}"));
        kinds += i32::from(!matches!(*option, "--key" | "--authority"));
        match *option {
            "--token" => parts.push(("secret", secret("Token: ")?)),
            "--user" => {
                parts.push(("user", value()?));
                parts.push(("secret", secret("Password: ")?));
            }
            "--header" => {
                parts.push(("header", value()?));
                parts.push(("secret", secret("Secret: ")?));
            }
            "--certificate" => parts.push(("certificate", read(value()?)?)),
            "--key" => parts.push(("key", read(value()?)?)),
            "--authority" => parts.push(("authority", read(value()?)?)),
            _ => return Err(USAGE.to_string()),
        }
    }
    let has = |name| parts.iter().any(|(part, _)| *part == name);
    if kinds > 1 || has("certificate") != has("key") || parts.is_empty() {
        return Err(USAGE.to_string());
    }
    keep(name, &written(address, parts)?)?;
    let site = Site::parse(address)?.start();
    println!("Added the login {name} for {site}");
    println!("To use it, write in common.rules:\n  site NAME {site}\n    login {name}");
    Ok(())
}

/// Shows what they are for, and nothing of the secrets.
fn list() -> Result<()> {
    let mut names: Vec<String> = fs::read_dir(folder()?)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| file(name).is_ok())
        .collect();
    names.sort();
    if names.is_empty() {
        println!("There are no logins.");
    }
    for name in names {
        let login = Login::load(&name)?;
        let kind = match (&login.header, &login.certificate) {
            (Some((header, _)), _) => format!("in the header {header}"),
            (_, Some(_)) => "a certificate".to_string(),
            _ => "only an authority".to_string(),
        };
        println!("{name}  {}  {}", plain(&login.address), plain(&kind));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_covered_wherever_the_parts_end() {
        let text = b"a secret-1 and other-one, secresecret-1";
        let covered = "a ******** and *********, secre********";
        for size in 1..=text.len() {
            let mut cover = Cover::new(vec!["other-one".to_string(), "secret-1".to_string()]);
            let mut shown = Vec::new();
            for part in text.chunks(size) {
                shown.extend(cover.part(part.to_vec()));
            }
            shown.extend(cover.rest());
            assert_eq!(String::from_utf8(shown).unwrap(), covered, "{size}");
        }
        let mut none = Cover::default();
        assert_eq!(none.part(b"abc".to_vec()), b"abc");
    }
}
