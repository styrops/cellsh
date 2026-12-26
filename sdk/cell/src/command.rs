//! Runs commands in the same cell. Each has a session of its own, as if a
//! person typed it there: it starts in `/`, and only files are left of it.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd};

use crate::cell;

/// Why a command was not started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    NotHere,
    TooMany,
    Broken,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Failure::NotHere => "this can only be done in a cell that lasts",
            Failure::TooMany => "too many programs start each other",
            Failure::Broken => "it could not be started",
        })
    }
}

impl std::error::Error for Failure {}

/// A command that runs. What it writes is read from this, with its errors.
/// If this is dropped, the command is ended.
pub struct Command(File);

/// # Safety
/// `start` has to be one of the functions that read a text and write a number.
unsafe fn start(
    start: unsafe extern "C" fn(*const u8, usize, *mut u32) -> i32,
    text: &str,
) -> Result<Command, Failure> {
    let mut number = 0;
    // SAFETY: the function reads the text and writes one number.
    match unsafe { start(text.as_ptr(), text.len(), &mut number) } {
        // SAFETY: the number was opened just now, and nothing else has it.
        0 => Ok(Command(unsafe { File::from_raw_fd(number as i32) })),
        1 => Err(Failure::NotHere),
        2 => Err(Failure::TooMany),
        _ => Err(Failure::Broken),
    }
}

/// Runs a command line.
pub fn run(line: &str) -> Result<Command, Failure> {
    // SAFETY: it is one of those functions.
    unsafe { start(cell::command_start, line) }
}

/// Does something with the jobs that programs planned: `list`, `add` with a
/// time and a command, or `drop` with a number. With `systemctl` or
/// `journalctl` first it does what those programs do.
pub fn jobs(words: &[&str]) -> Result<Command, Failure> {
    if words.iter().any(|word| word.contains('\n')) {
        return Err(Failure::Broken);
    }
    // SAFETY: it is one of those functions.
    unsafe { start(cell::jobs_start, &words.join("\n")) }
}

impl Read for Command {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl AsFd for Command {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl Command {
    /// Waits for the end and gives the exit code. The output should be read
    /// to its end before, since a command waits until somebody reads it.
    pub fn status(self) -> i32 {
        let mut status = 0;
        // SAFETY: the function writes one number.
        match unsafe { cell::command_status(self.0.as_raw_fd(), &mut status) } {
            0 => status,
            _ => 1,
        }
    }
}

/// A text that the shell takes for one word.
pub fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}
