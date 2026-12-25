//! What the shell needs from the outside, and what programs may touch.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use crate::files::{Content, Files, MAX_FILE, TOO_LARGE};

/// What a running program can reach.
pub trait Io {
    /// Reads standard input. Zero means the end.
    fn read(&mut self, buffer: &mut [u8]) -> usize;
    /// Writes to standard output (1) or standard error (2). False if it failed.
    fn write(&mut self, fd: u32, bytes: &[u8]) -> bool;
    fn files(&self) -> &Files;
    fn random(&self) -> u32;
    fn is_terminal(&self, fd: u32) -> bool;
    /// The terminal, if the program both reads from it and writes to it.
    fn terminal(&self) -> Option<&dyn Terminal>;
    /// Whether the program should end now.
    fn interrupted(&self) -> bool;
    /// Sends a request to the world outside, if it is allowed. The first line
    /// of the head is the method and the address, the others are headers.
    fn send(&self, head: &str, body: &[u8]) -> Result<Box<dyn Answer>, NoAnswer>;
}

/// The answer to a request.
pub trait Answer {
    /// The status in the first line, then the headers.
    fn head(&self) -> &str;
    /// Reads the body. Zero means the end, and `None` that it was cut off.
    fn read(&mut self, buffer: &mut [u8]) -> Option<usize>;
}

/// All that a program is told when there is no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoAnswer {
    Stopped,
    /// The other side did not answer.
    Silent,
    /// The request has no clear meaning.
    Unclear,
}

/// What an editor needs from the terminal of a person.
pub trait Terminal {
    /// Columns and rows.
    fn size(&self) -> (u16, u16);
    /// Whether each key arrives at once, without being shown. False if that
    /// could not be changed.
    fn set_raw(&self, raw: bool) -> bool;
    /// Waits for a key. True if there is one to read.
    fn wait(&self, longest: Duration) -> bool;
}

pub trait Host {
    /// Runs a WebAssembly program and returns its exit code, or why it was
    /// stopped. The first argument is its own name.
    fn run(
        &self,
        program: &[u8],
        args: &[String],
        environment: &[(String, String)],
        io: Box<dyn Io>,
    ) -> Result<i32, String>;
    fn read_input(&self, buffer: &mut [u8]) -> usize;
    fn write_output(&self, bytes: &[u8]) -> bool;
    fn write_errors(&self, bytes: &[u8]) -> bool;
    /// Time since the start of 1970.
    fn now(&self) -> Duration;
    fn random(&self) -> u32;
    /// Whether a person sits behind standard input (0), output (1) or errors (2).
    fn is_terminal(&self, fd: u32) -> bool;
    fn terminal(&self) -> Option<&dyn Terminal>;
    /// Sends a request for the program at this path. See [`Io::send`].
    fn send(&self, program: &str, head: &str, body: &[u8]) -> Result<Box<dyn Answer>, NoAnswer>;
    /// Whether the person asked to stop what is running.
    fn interrupted(&self) -> bool;
    /// Lets the person leave while the shell goes on. False if it cannot.
    fn detach(&self) -> bool;
    /// Called before each command at the top of a script or at the prompt,
    /// with its text. If false, nothing more may run.
    fn command_starts(&self, command: &str) -> bool;
    /// Called when that command is done, with its exit code.
    fn command_done(&self, command: &str, status: i32);
}

/// What a file number refers to. Clones share the position, as in Unix.
#[derive(Clone)]
pub enum Stream {
    Input,
    Output,
    Errors,
    Null,
    File(Rc<OpenFile>),
}

pub struct OpenFile {
    pub content: Content,
    pub position: Cell<usize>,
    pub append: bool,
    pub readable: bool,
    pub writable: bool,
}

impl OpenFile {
    pub fn new(content: Content, readable: bool, writable: bool, append: bool) -> Self {
        OpenFile { content, position: Cell::new(0), append, readable, writable }
    }

    pub fn read(&self, buffer: &mut [u8]) -> usize {
        let bytes = self.content.bytes.borrow();
        let rest = bytes.get(self.position.get()..).unwrap_or_default();
        let length = rest.len().min(buffer.len());
        buffer[..length].copy_from_slice(&rest[..length]);
        self.position.set(self.position.get() + length);
        length
    }

    pub fn write(&self, data: &[u8]) -> Result<(), &'static str> {
        let mut bytes = self.content.bytes.borrow_mut();
        let start = if self.append { bytes.len() } else { self.position.get() };
        let end = start + data.len();
        if end > MAX_FILE {
            return Err(TOO_LARGE);
        }
        if bytes.len() < end {
            bytes.resize(end, 0);
        }
        bytes[start..end].copy_from_slice(data);
        self.position.set(end);
        self.content.touch();
        Ok(())
    }
}

impl Stream {
    pub fn reader(content: Content) -> Self {
        Stream::open(content, true, false, false)
    }

    pub fn open(content: Content, readable: bool, writable: bool, append: bool) -> Self {
        Stream::File(Rc::new(OpenFile::new(content, readable, writable, append)))
    }

    pub fn read(&self, host: &dyn Host, buffer: &mut [u8]) -> usize {
        match self {
            Stream::Input => host.read_input(buffer),
            Stream::File(file) if file.readable => file.read(buffer),
            _ => 0,
        }
    }

    pub fn write(&self, host: &dyn Host, data: &[u8]) -> Result<(), &'static str> {
        match self {
            Stream::Null => Ok(()),
            Stream::Output => host.write_output(data).then_some(()).ok_or("Input/output error"),
            Stream::Errors => host.write_errors(data).then_some(()).ok_or("Input/output error"),
            Stream::File(file) if file.writable => file.write(data),
            _ => Err("Bad file descriptor"),
        }
    }
}
