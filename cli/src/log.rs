//! The log of a cell: every command, when it started, at which terminal it was
//! typed and how it ended. Only
//! cellsh writes it. Each session has a file of its own, so that git never
//! has to keep a large file again for each line.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use cellsh_bank::date;
use cellsh_shell::files::{Content, Files};

use crate::banks::now;
use crate::repository::Result;

/// Where the log is, without the slash at the start.
pub const FOLDER: &str = "var/log/commands";

pub struct Log {
    files: Files,
    /// The files of the cell on the machine.
    tree: PathBuf,
    /// Its number is in the name of the file.
    session: u32,
    /// The file of this session, from the first command on.
    file: Option<(Content, PathBuf)>,
}

/// The highest number of a session in the log, for a cell that did not count
/// them.
pub fn last_number(cell: &Path) -> u32 {
    let names = fs::read_dir(cell.join("tree").join(FOLDER)).into_iter().flatten().flatten();
    let number = |entry: fs::DirEntry| {
        entry.file_name().to_str()?.strip_suffix(".log")?.rsplit('-').next()?.parse().ok()
    };
    names.filter_map(number).max().unwrap_or(0)
}

/// One line without tabs, and nothing that could control a terminal.
pub fn escape(command: &str) -> String {
    let mut text = String::new();
    for c in command.chars() {
        match c {
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            '\t' => text.push_str("\\t"),
            c if c.is_control() => text.push_str(&format!("\\u{:04x}", c as u32)),
            c => text.push(c),
        }
    }
    text
}

impl Log {
    pub fn new(files: &Files, tree: &Path, session: u32) -> Self {
        Log { files: files.clone(), tree: tree.to_path_buf(), session, file: None }
    }

    /// Writes down a command before it runs, so also one that never ends.
    pub fn start(&mut self, who: &str, command: &str) -> Result<()> {
        let time = date(now());
        if self.file.is_none() {
            self.file = Some(self.create(&time[..10])?);
        }
        self.add(&format!("{time}\t{}\t{}", escape(who), escape(command)), true)
    }

    pub fn end(&mut self, status: i32) -> Result<()> {
        self.add(&format!("\t{status}\n"), false)
    }

    fn create(&self, day: &str) -> Result<(Content, PathBuf)> {
        let folder = format!("/{FOLDER}");
        let name = format!("{day}-{}.log", self.session);
        self.files.set_writable(&folder, true)?;
        let content = self.files.create(&format!("{folder}/{name}"));
        self.files.set_writable(&folder, false)?;
        let place = self.tree.join(FOLDER);
        fs::create_dir_all(&place).map_err(|error| format!("{}: {error}", place.display()))?;
        Ok((content?, place.join(name)))
    }

    fn add(&self, text: &str, at_once: bool) -> Result<()> {
        let Some((content, path)) = &self.file else { return Ok(()) };
        // Opened each time, since a commit puts a new file in its place.
        let write = || {
            let mut file = OpenOptions::new().append(true).create(true).open(path)?;
            file.write_all(text.as_bytes())?;
            if at_once { file.sync_data() } else { Ok(()) }
        };
        write().map_err(|error| format!("{}: {error}", path.display()))?;
        content.bytes.borrow_mut().extend_from_slice(text.as_bytes());
        content.touch();
        Ok(())
    }
}
