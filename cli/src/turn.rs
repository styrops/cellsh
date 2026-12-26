//! Several sessions can use a cell. Each is a process with the files in its
//! own memory, and they take turns: a session only runs commands while it has
//! the turn. Before it gives the turn away it commits what it changed, and
//! when it gets the turn it takes in what the others committed. So there is
//! one history, and nobody works with files that are out of date.

use std::cell::Cell;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cellsh_bank::date;

use crate::banks::now;
use crate::log;
use crate::repository::Result;
use crate::services;

/// How long a session works before it looks whether others wait.
const SLICE: Duration = Duration::from_millis(20);

/// How often to try again. A lock that waits by itself could not be stopped
/// with Ctrl-C.
const AGAIN: Duration = Duration::from_millis(1);

/// Who only takes the turn back lets others have it first, for this long.
const POLITE: Duration = Duration::from_millis(50);

const FOLDER: &str = "sessions";

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

fn open(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false).open(path).map_err(at(path))
}

fn try_lock(file: &File) -> Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(format!("the cell cannot be locked: {error}")),
    }
}

/// The turn is given back when this is dropped, or when cellsh ends in any
/// other way. The same goes for all locks here.
pub struct Turn {
    lock: File,
    /// Those who wait for the turn share a lock on this.
    waiting: File,
    held: Cell<bool>,
    looked: Cell<Instant>,
}

impl Turn {
    pub fn new(cell: &Path) -> Result<Self> {
        let (lock, waiting) = (open(&cell.join("lock"))?, open(&cell.join("waiting"))?);
        Ok(Turn { lock, waiting, held: Cell::new(false), looked: Cell::new(Instant::now()) })
    }

    pub fn is_held(&self) -> bool {
        self.held.get()
    }

    /// Waits for the turn. False if `stop` said so first.
    pub fn take(&self, stop: impl Fn() -> bool) -> Result<bool> {
        if !try_lock(&self.lock)? {
            self.waiting.lock_shared().map_err(|error| format!("the cell cannot be locked: {error}"))?;
            let mut taken = false;
            while !taken && !stop() {
                std::thread::sleep(AGAIN);
                taken = try_lock(&self.lock)?;
            }
            // Cannot fail for a lock that is held.
            let _ = self.waiting.unlock();
            if !taken {
                return Ok(false);
            }
        }
        self.held.set(true);
        self.looked.set(Instant::now());
        Ok(true)
    }

    pub fn give(&self) {
        if self.held.replace(false) {
            // Cannot fail for a lock that is held.
            let _ = self.lock.unlock();
        }
    }

    /// Whether somebody waits. Looks only now and then.
    pub fn is_wanted(&self) -> bool {
        self.held.get() && self.looked.get().elapsed() >= SLICE && {
            self.looked.set(Instant::now());
            !self.is_free_of_others()
        }
    }

    fn is_free_of_others(&self) -> bool {
        let nobody = try_lock(&self.waiting).unwrap_or(true);
        if nobody {
            let _ = self.waiting.unlock();
        }
        nobody
    }

    /// Does not look for others for a while.
    pub fn keep(&self, time: Duration) {
        self.looked.set(Instant::now() + time);
    }

    /// Gives the turn to one who waits.
    pub fn pass_on(&self) {
        self.give();
        let start = Instant::now();
        while start.elapsed() < POLITE && !self.is_free_of_others() {
            std::thread::sleep(AGAIN);
        }
    }
}

/// Held by whoever uses a cell: shared by sessions, and alone by those who
/// change its programs.
pub struct Presence(File);

impl Presence {
    fn new(cell: &Path) -> Result<Self> {
        Ok(Presence(open(&cell.join("open"))?))
    }

    /// For a session, with whether it is the only one.
    pub fn session(cell: &Path) -> Result<(Self, bool)> {
        let presence = Presence::new(cell)?;
        let alone = try_lock(&presence.0)?;
        match presence.0.try_lock_shared() {
            Ok(()) => Ok((presence, alone)),
            Err(_) => Err("the programs of the cell are being changed. Try again in a moment".to_string()),
        }
    }

    pub fn alone(cell: &Path) -> Result<Self> {
        let presence = Presence::new(cell)?;
        if try_lock(&presence.0)? {
            return Ok(presence);
        }
        let running: Vec<String> = sessions(cell)?.iter().map(Info::to_string).collect();
        let name = cell.file_name().unwrap_or_default().to_string_lossy();
        Err(format!(
            "this can only be done while there is no session in the cell. `cellsh stop {name}` ends these:\n{}",
            running.join("\n")
        ))
    }
}

/// What is known of a session.
pub struct Info {
    pub number: u32,
    pub process: u32,
    started: String,
    /// What it runs, or empty.
    command: String,
    /// What a person called it, or empty.
    name: String,
}

impl Info {
    /// Whether it is a service, which nobody can attach to.
    pub fn is_service(&self) -> bool {
        self.name.ends_with(services::END)
    }
}

impl std::fmt::Display for Info {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let doing = if self.command.is_empty() { "waits" } else { &self.command };
        let name = if self.name.is_empty() { String::new() } else { format!("  {}", self.name) };
        write!(f, "{:>4}{name}  since {}  {doing}", self.number, self.started)
    }
}

/// A number for a new session. None is used twice in a cell, since the number
/// is in the history.
pub fn new_number(cell: &Path) -> Result<u32> {
    let path = cell.join("last-session");
    let mut file = open(&path)?;
    file.lock().map_err(at(&path))?;
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(at(&path))?;
    let last = text.trim().parse().unwrap_or_else(|_| log::last_number(cell));
    fs::write(&path, format!("{}\n", last + 1)).map_err(at(&path))?;
    Ok(last + 1)
}

/// The file that tells others about this session. It counts while its lock is
/// held.
pub struct Session {
    pub number: u32,
    path: PathBuf,
    file: File,
    started: String,
    name: String,
}

impl Session {
    pub fn new(cell: &Path, number: u32, name: &str) -> Result<Self> {
        if !name.is_empty() && find(cell, name)?.is_some() {
            return Err(format!("there is a session {name} already"));
        }
        let folder = cell.join(FOLDER);
        fs::create_dir_all(&folder).map_err(at(&folder))?;
        let path = folder.join(number.to_string());
        let file = open(&path)?;
        // Only somebody who looks at it can have it, and not for long.
        file.lock().map_err(at(&path))?;
        let session = Session { number, path, file, started: date(now()), name: name.to_string() };
        session.runs("");
        Ok(session)
    }

    pub fn is_service(&self) -> bool {
        self.name.ends_with(services::END)
    }

    /// Tells what it does. This is only to look at, so a failure is no harm.
    pub fn runs(&self, command: &str) {
        let start: String = command.chars().take(100).collect();
        let text =
            format!("{}\n{}\n{}\n{}\n", std::process::id(), self.started, log::escape(&start), self.name);
        let write = |mut file: &File| {
            use std::io::Seek;
            file.rewind()?;
            file.write_all(text.as_bytes())?;
            file.set_len(text.len() as u64)
        };
        let _ = write(&self.file);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// The sessions in a cell, by their numbers.
pub fn sessions(cell: &Path) -> Result<Vec<Info>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(cell.join(FOLDER)).into_iter().flatten().flatten() {
        let path = entry.path();
        let number = entry.file_name().to_str().and_then(|name| name.parse().ok());
        let (Some(number), Ok(file)) = (number, File::open(&path)) else { continue };
        let text = fs::read_to_string(&path).unwrap_or_default();
        if file.try_lock_shared().is_ok() {
            // Nobody has it. Either it was cut off, or it is just beginning.
            if !text.is_empty() {
                let _ = fs::remove_file(&path);
            }
            continue;
        }
        let mut lines = text.lines().map(str::to_string);
        let process = lines.next().and_then(|line| line.parse().ok());
        // It may have ended just now, or may not have written yet.
        let Some(process) = process else { continue };
        let mut next = || lines.next().unwrap_or_default();
        found.push(Info { number, process, started: next(), command: next(), name: next() });
    }
    found.sort_by_key(|info| info.number);
    Ok(found)
}

/// A session by its number or its name.
pub fn find(cell: &Path, name: &str) -> Result<Option<Info>> {
    let is_it = |session: &Info| session.name == name || name.parse() == Ok(session.number);
    Ok(sessions(cell)?.into_iter().find(is_it))
}
