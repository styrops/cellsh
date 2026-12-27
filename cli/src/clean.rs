//! `cellsh clean`: ends and deletes all that there is on this computer, as if
//! cellsh was just installed.

use std::fs;
use std::io::{self, IsTerminal};
use std::path::Path;

use crate::banks::plain;
use crate::cells::{self, agrees};
use crate::network;
use crate::repository::Result;
use crate::up;

pub const USAGE: &str = "       cellsh clean [--yes]         delete all cells, networks and logins";

/// What a person has in the folder of cellsh. The rest are programs that were
/// compiled, and locks.
const THINGS: [(&str, &str); 4] = [
    ("cells", "cells"),
    ("networks", "networks, with their keys"),
    ("logins", "logins"),
    ("publishers", "publishers that you accepted"),
];

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

/// The names of what is there, for a person.
fn names(path: &Path) -> Result<Vec<String>> {
    if path.is_file() {
        let text = fs::read_to_string(path).map_err(at(path))?;
        return Ok(text.lines().map(plain).collect());
    }
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(at(path)(error)),
    };
    let mut names = Vec::new();
    for entry in entries {
        names.push(plain(&entry.map_err(at(path))?.file_name().to_string_lossy()));
    }
    names.sort();
    Ok(names)
}

pub fn clean(agreed: bool) -> Result<()> {
    let home = cells::home()?;
    let mut is_empty = true;
    for (file, what) in THINGS {
        let names = names(&home.join(file))?;
        if !names.is_empty() {
            is_empty = false;
            println!("{} {what}: {}", names.len(), names.join(", "));
        }
    }
    if is_empty {
        println!("There is nothing to delete.");
        return Ok(());
    }
    println!(
        "All of this is deleted, with every file, memory and history in the cells. Nobody can get it back."
    );
    if !agreed {
        if !io::stdin().is_terminal() {
            return Err("nothing was deleted. To do it: cellsh clean --yes".to_string());
        }
        if !agrees("Delete everything?")? {
            println!("Nothing was deleted.");
            return Ok(());
        }
    }
    up::at_work(|| {
        // All have to end first, or one could start something in another.
        for (name, cell) in cells::all()? {
            cells::end_all(&name, &cell, "cellsh clean").map_err(|error| format!("{name}: {error}"))?;
        }
        network::command(&["stop"])?;
        for (file, _) in THINGS {
            let path = home.join(file);
            let removed = if path.is_file() { fs::remove_file(&path) } else { fs::remove_dir_all(&path) };
            match removed {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(at(&path)(error)),
                _ => {}
            }
        }
        Ok(())
    })?;
    println!("Everything is deleted.");
    Ok(())
}
