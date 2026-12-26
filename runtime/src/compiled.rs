//! Programs that were compiled before. Compiled code runs without being
//! checked again, so only what cellsh made itself is loaded. The folders are
//! outside of all cells, and nothing in a cell can reach them.

use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use wasmtime::{Engine, Module};

/// Programs in a cell could make ever new ones, so the oldest go when there
/// is more than this.
const MOST: u64 = 512 * 1024 * 1024;

#[derive(Default)]
pub struct Compiled {
    /// Comes with cellsh and is only read.
    given: Option<PathBuf>,
    /// Where what is missing there is kept.
    own: Option<PathBuf>,
}

impl Compiled {
    pub fn new(given: Option<PathBuf>, own: Option<PathBuf>) -> Self {
        Compiled { given, own }
    }

    /// Loads a program, or compiles it and keeps it for the next time.
    pub fn module(&self, engine: &Engine, program: &[u8]) -> wasmtime::Result<Module> {
        let name = name(engine, program);
        for folder in [&self.given, &self.own].into_iter().flatten() {
            let path = folder.join(&name);
            if !path.is_file() {
                continue;
            }
            // SAFETY: only `keep` writes files there, each whole or not at
            // all, and the name says from which program and for which engine.
            if let Ok(module) = unsafe { Module::deserialize_file(engine, &path) } {
                return Ok(module);
            }
        }
        let module = Module::from_binary(engine, program)?;
        if let Some(folder) = &self.own {
            // It runs just as well if it cannot be kept.
            let _ = module.serialize().map(|code| keep(folder, &name, &code));
        }
        Ok(module)
    }
}

/// Another version of cellsh or another processor needs other code.
fn name(engine: &Engine, program: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    engine.precompile_compatibility_hash().hash(&mut hasher);
    let sum: String = Sha256::digest(program).iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{sum}-{:016x}", hasher.finish())
}

fn keep(folder: &Path, name: &str, code: &[u8]) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let temporary = folder.join(format!(".{name}.{}", std::process::id()));
    let write = || {
        let mut file = File::create(&temporary)?;
        file.write_all(code)?;
        // A file that was cut off by a power failure must not get the name.
        file.sync_all()?;
        fs::rename(&temporary, folder.join(name))
    };
    write().inspect_err(|_| drop(fs::remove_file(&temporary)))?;
    let mut all = Vec::new();
    for entry in fs::read_dir(folder)?.flatten() {
        let about = entry.metadata()?;
        all.push((about.modified()?, about.len(), entry.path()));
    }
    all.sort();
    let mut size: u64 = all.iter().map(|(_, size, _)| size).sum();
    for (_, length, path) in all {
        if size <= MOST {
            break;
        }
        fs::remove_file(path)?;
        size -= length;
    }
    Ok(())
}
