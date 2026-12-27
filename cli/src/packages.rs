//! Programs by others, in `/usr`. A package is a signed release of a bank with
//! programs in `bin`. Those go to `/usr/bin`, and the rest to a folder of its
//! own in `/usr/share`, so all of it can be checked again each time.

use std::collections::BTreeSet;
use std::rc::Rc;

use cellsh_bank::{Manifest, Release, check_manifest};
use cellsh_shell::files::{Files, Found};
use cellsh_shell::{BUILTINS, KEYWORDS};

use crate::repository::Result;

const PROGRAMS: &str = "/usr/bin";
pub const SHARE: &str = "usr/share";
/// The manifest and its signature, as a release names them.
pub const SIGNED: [&str; 2] = ["BANK-MANIFEST.json", "BANK-SIGNATURES.json"];

/// Where a file of a package goes.
fn place(id: &str, path: &str) -> String {
    match path.strip_prefix("bin/") {
        Some(name) => format!("{PROGRAMS}/{name}"),
        None => format!("/{SHARE}/{id}/{path}"),
    }
}

fn read(files: &Files, path: &str) -> Result<Vec<u8>> {
    match files.find(path) {
        Some(Found::File(content)) => Ok(content.bytes.borrow().clone()),
        _ => Err(format!("{path} is missing")),
    }
}

/// The packages in a cell, by their manifests. All of `/usr` must be as the
/// publishers signed it.
pub fn installed(files: &Files) -> Result<Vec<Manifest>> {
    let mut packages = Vec::new();
    let mut known = BTreeSet::new();
    for id in files.list(&format!("/{SHARE}")).unwrap_or_default() {
        let signed = SIGNED.map(|name| format!("/{SHARE}/{id}/{name}"));
        let manifest = check_manifest(&read(files, &signed[0])?, &read(files, &signed[1])?)
            .map_err(|error| format!("/{SHARE}/{id}: {error}"))?;
        known.extend(signed);
        let mut found = cellsh_bank::Files::new();
        for file in &manifest.files {
            let place = place(&id, &file.path);
            found.insert(file.path.clone(), Rc::new(read(files, &place)?));
            if !known.insert(place.clone()) {
                return Err(format!("{place} is in two packages"));
            }
        }
        if manifest.bank.id != id || !manifest.lists(&found) {
            return Err(format!("the package {id} is not as its publisher signed it"));
        }
        packages.push(manifest);
    }
    let other = files.below("/usr").into_iter().map(|(path, _)| format!("/usr/{path}"));
    match other.into_iter().find(|path| !known.contains(path)) {
        Some(path) => Err(format!("{path} is not in any package")),
        None => Ok(packages),
    }
}

/// All files of a package, where they are in a cell.
pub fn places(package: &Manifest) -> impl Iterator<Item = String> {
    let id = &package.bank.id;
    let signed = SIGNED.iter().map(move |name| format!("/{SHARE}/{id}/{name}"));
    package.files.iter().map(move |file| place(id, &file.path)).chain(signed)
}

pub fn is_plain_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c))
}

/// Refuses a package that does not fit in the cell. Returns the older one it
/// takes the place of.
pub fn check(files: &Files, release: &Release) -> Result<Option<Manifest>> {
    let id = &release.manifest.bank.id;
    if !is_plain_name(id) {
        return Err(format!("{id:?} cannot be the name of a package"));
    }
    let programs: Vec<&str> = release.files.keys().filter_map(|path| path.strip_prefix("bin/")).collect();
    if programs.is_empty() {
        return Err(format!("{id} has no programs in bin"));
    }
    if let Some(name) = SIGNED.iter().find(|name| release.files.contains_key(**name)) {
        return Err(format!("{id} has a file with the name {name}, which cellsh uses"));
    }
    let (mut before, mut taken) = (None, Vec::new());
    for package in installed(files)? {
        if package.bank.id == *id {
            before = Some(package);
        } else {
            let names = package.files.iter().filter_map(|file| file.path.strip_prefix("bin/"));
            taken.extend(names.map(|name| (name.to_string(), format!("the package {}", package.bank.id))));
        }
    }
    for name in programs {
        if !is_plain_name(name) {
            return Err(format!("{name:?} cannot be the name of a program"));
        }
        let owner = if BUILTINS.contains(&name) || KEYWORDS.contains(&name) {
            Some("the shell".to_string())
        } else if files.find(&format!("/bin/{name}")).is_some() {
            Some("cellsh".to_string())
        } else {
            taken.iter().find(|(other, _)| other == name).map(|(_, owner)| owner.clone())
        };
        if let Some(owner) = owner {
            return Err(format!("{id} has a program {name}, but {owner} has one with that name"));
        }
    }
    if let Some(before) = &before {
        if before.publisher_id != release.manifest.publisher_id {
            return Err(format!(
                "{id} was installed from the publisher {}, but this one is by {}. Remove it first",
                before.publisher_id, release.manifest.publisher_id
            ));
        }
        if before.bank.version == release.manifest.bank.version && *before != release.manifest {
            return Err(format!(
                "{id} {} is installed, but with other contents. A release never changes",
                before.bank.version
            ));
        }
    }
    Ok(before)
}

/// Puts a package in place that was checked.
pub fn add(files: &Files, release: Release) -> Result<()> {
    let id = &release.manifest.bank.id;
    let signed = SIGNED.map(|name| format!("/{SHARE}/{id}/{name}")).into_iter().zip(release.signed);
    let own = release.files.iter().map(|(path, data)| (place(id, path), data.to_vec()));
    for (path, data) in own.chain(signed) {
        let folder = path.rsplit_once('/').map_or("/", |(folder, _)| folder);
        files.make_folders(folder)?;
        *files.create(&path)?.bytes.borrow_mut() = data;
    }
    Ok(())
}

pub fn remove(files: &Files, package: &Manifest) -> Result<()> {
    let id = &package.bank.id;
    for file in package.files.iter().filter(|file| file.path.starts_with("bin/")) {
        files.remove_all(&place(id, &file.path))?;
    }
    Ok(files.remove_all(&format!("/{SHARE}/{id}"))?)
}
