//! The programs that come with cellsh, and the rules that are suggested for
//! them.

use std::collections::BTreeMap;

use crate::repository::Result;

#[derive(Default)]
pub struct Root {
    /// By their names.
    pub programs: BTreeMap<String, Vec<u8>>,
    /// Nothing of these counts until a person says so.
    pub rules: BTreeMap<String, String>,
}

/// From the bank that is part of cellsh.
#[cfg(with_root)]
pub fn read() -> Result<Root> {
    static BANK: &[u8] = include_bytes!(env!("CELLSH_ROOT"));
    let release = cellsh_bank::verify(BANK).map_err(|error| format!("the programs of cellsh: {error}"))?;
    let mut root = Root::default();
    for (path, data) in crate::banks::contents(release.files) {
        if let Some(name) = path.strip_prefix("bin/") {
            root.programs.insert(name.to_string(), data);
        } else if let Some(name) = path.strip_prefix("rules/").and_then(|name| name.strip_suffix(".rules")) {
            let text = String::from_utf8(data).map_err(|_| format!("{path} is not text"))?;
            root.rules.insert(name.to_string(), text);
        }
    }
    Ok(root)
}

/// From the folder that `make build` puts next to cellsh.
#[cfg(not(with_root))]
pub fn read() -> Result<Root> {
    let folder = std::env::current_exe().map_err(|error| error.to_string())?.with_file_name("programs");
    let at = |error: std::io::Error| format!("{}: {error}", folder.display());
    let mut root = Root::default();
    for entry in std::fs::read_dir(&folder).map_err(at)? {
        let path = entry.map_err(at)?.path();
        let Some(name) = path.file_stem().and_then(|name| name.to_str()) else { continue };
        match path.extension().and_then(|end| end.to_str()) {
            // A script can be a program too, such as another name for one.
            Some("wasm" | "sh") => {
                root.programs.insert(name.to_string(), std::fs::read(&path).map_err(at)?);
            }
            Some("rules") => {
                root.rules.insert(name.to_string(), std::fs::read_to_string(&path).map_err(at)?);
            }
            _ => {}
        }
    }
    Ok(root)
}
