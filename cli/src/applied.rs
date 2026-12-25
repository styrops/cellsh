//! What a person decided for a cell from outside of it: the rules and the
//! schedule that count. Each time they change it is a commit in a repository
//! of its own, so one can see who allowed what and when.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::rc::Rc;

use cellsh_bank::git::{Kind, Objects};

use crate::banks::now;
use crate::repository::{Change, Files, Repository, Result, replace};
use crate::session;

pub const FOLDER: &str = "applied";
pub const GIT: &str = "applied-git";

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

/// Puts new files in place of the ones with a path that `is_replaced`, and
/// makes a commit if that is a change.
pub fn record(cell: &Path, files: Files, is_replaced: impl Fn(&str) -> bool, why: &str) -> Result<()> {
    let (folder, git) = (cell.join(FOLDER), cell.join(GIT));
    // Two people may do this at the same time.
    let path = cell.join("applied-lock");
    let lock = File::options().write(true).create(true).truncate(false).open(&path).map_err(at(&path))?;
    lock.lock().map_err(at(&path))?;
    let mut repository = if git.join("HEAD").exists() {
        Repository::open_apart(&folder, &git)?
    } else {
        Repository::create_apart(&folder, &git)?
    };
    let before = repository.committed()?;
    let mut blobs: BTreeMap<_, _> =
        before.clone().into_iter().filter(|(path, _)| !is_replaced(path)).collect();
    for (path, data) in &files {
        blobs.insert(path.clone(), Objects::default().insert(Kind::Blob, Rc::clone(data)));
    }
    if blobs == before {
        // They may have been changed by hand.
        return files.iter().try_for_each(|(path, data)| {
            let path = folder.join(path);
            if fs::read(&path).is_ok_and(|there| there == **data) {
                Ok(())
            } else {
                replace(&git, &path, data)
            }
        });
    }
    let written = files.into_iter().filter(|(path, _)| blobs.get(path) != before.get(path)).collect();
    let change = Change { blobs: &blobs, before: &before, written: &written };
    let terminal = session::terminal_name().unwrap_or_else(|| "-".to_string());
    repository.commit(&change, &format!("{why}\n\nTerminal: {terminal}"), now())
}
