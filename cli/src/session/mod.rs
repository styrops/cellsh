//! A session that terminals can leave and come back to. A process in the
//! background, the server, holds a terminal of its own, with the shell on it.
//! It draws what is on that screen for every terminal that is attached.
//!
//! They talk through a socket that only the same user can open. A message is
//! a letter, a length and the content.

mod client;
mod screen;
mod server;

use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::process::{Pid, Signal, geteuid, ioctl_tiocsctty, kill_process, setsid};
use rustix::stdio::stdin;
use rustix::termios::{tcgetwinsize, ttyname};
use sha2::{Digest, Sha256};

pub use client::{attach, start};
pub use server::serve;

use crate::repository::Result;
use crate::turn::{self, Info};

/// What a terminal, a command or the shell itself sends to the server.
mod to_server {
    pub const ATTACH: u8 = b'A';
    pub const KEYS: u8 = b'K';
    pub const SIZE: u8 = b'S';
    /// The terminal that pressed Enter last leaves.
    pub const LEAVE: u8 = b'L';
    pub const ALL_LEAVE: u8 = b'D';
    /// Which terminal pressed Enter last?
    pub const WHO: u8 = b'W';
    pub const STOP: u8 = b'X';
}

/// What the server sends back.
mod to_client {
    pub const SCREEN: u8 = b'O';
    pub const LEFT: u8 = b'L';
    /// The session is over, with the exit code.
    pub const ENDED: u8 = b'E';
    pub const ANSWER: u8 = b'R';
}

/// Longer messages are a mistake.
const MAX_MESSAGE: u32 = 64 * 1024 * 1024;

/// How long the server has for a short answer.
const PATIENCE: Duration = Duration::from_secs(10);

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

fn send(mut to: &UnixStream, kind: u8, content: &[u8]) -> io::Result<()> {
    let mut message = vec![kind];
    message.extend_from_slice(&(content.len() as u32).to_le_bytes());
    message.extend_from_slice(content);
    to.write_all(&message)
}

fn receive(mut from: &UnixStream) -> io::Result<(u8, Vec<u8>)> {
    let mut start = [0; 5];
    from.read_exact(&mut start)?;
    let [kind, length @ ..] = start;
    let length = u32::from_le_bytes(length);
    if length > MAX_MESSAGE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut content = vec![0; length as usize];
    from.read_exact(&mut content)?;
    Ok((kind, content))
}

/// Columns and rows, as they are sent.
fn pack((columns, rows): (u16, u16)) -> [u8; 4] {
    let ([a, b], [c, d]) = (columns.to_le_bytes(), rows.to_le_bytes());
    [a, b, c, d]
}

fn unpack(content: &[u8]) -> Option<(u16, u16)> {
    let [a, b, c, d] = *content.first_chunk()?;
    Some((u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d])))
}

/// The folder for sockets. It must be ours, and closed to all others.
pub fn sockets() -> Result<PathBuf> {
    let user = geteuid().as_raw();
    let place = match std::env::var_os("XDG_RUNTIME_DIR").filter(|place| Path::new(place).is_absolute()) {
        Some(place) => PathBuf::from(place).join("cellsh"),
        None => std::env::temp_dir().join(format!("cellsh-{user}")),
    };
    match fs::DirBuilder::new().mode(0o700).create(&place) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(at(&place)(error)),
        _ => {}
    }
    // Not through a link, which somebody else could have put there.
    let found = fs::symlink_metadata(&place).map_err(at(&place))?;
    if !found.is_dir() || found.uid() != user || found.permissions().mode() & 0o077 != 0 {
        return Err(format!("{} must be a folder that only you can open", place.display()));
    }
    Ok(place)
}

/// The socket of a session. A socket cannot have a long path, so it is not
/// with the cell.
fn socket(cell: &Path, number: u32) -> Result<PathBuf> {
    let cell = fs::canonicalize(cell).map_err(at(cell))?;
    let sum = Sha256::digest(cell.as_os_str().as_encoded_bytes());
    let name: String = sum[..12].iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(sockets()?.join(format!("{name}-{number}")))
}

/// Whether a session with a server still runs.
pub fn is_there(cell: &Path, number: u32) -> bool {
    socket(cell, number).is_ok_and(|path| path.exists())
}

/// So this goes on when the terminal that started it is closed.
pub fn go_to_background() -> Result<()> {
    setsid().map(|_| ()).map_err(|error| format!("this cannot run in the background: {error}"))
}

/// Asks the server of a session something. `None` if it has none.
fn ask(cell: &Path, number: u32, what: u8) -> Result<Option<String>> {
    let Ok(server) = UnixStream::connect(socket(cell, number)?) else { return Ok(None) };
    let talk = || {
        server.set_read_timeout(Some(PATIENCE))?;
        send(&server, what, &[])?;
        receive(&server)
    };
    let (_, answer) = talk().map_err(|error| format!("session {number} does not answer: {error}"))?;
    Ok(Some(String::from_utf8_lossy(&answer).into_owned()))
}

/// The session of this process, as the shell in it sees it.
pub struct Own {
    pub cell: PathBuf,
    pub number: u32,
}

impl Own {
    /// Makes the terminal that the server made the one of this process.
    pub fn new(cell: &Path, number: u32) -> Result<Self> {
        setsid()
            .and_then(|_| ioctl_tiocsctty(stdin()))
            .map_err(|error| format!("the terminal of the session cannot be used: {error}"))?;
        Ok(Own { cell: cell.to_path_buf(), number })
    }

    /// The terminal where the last line was typed.
    pub fn who(&self) -> Option<String> {
        ask(&self.cell, self.number, to_server::WHO).ok().flatten()
    }

    /// Lets that terminal leave.
    pub fn leave(&self) -> bool {
        ask(&self.cell, self.number, to_server::LEAVE).is_ok_and(|answer| answer.is_some())
    }
}

/// Whether there is a terminal that a session can be drawn on.
pub fn can_start() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && std::env::var_os("TERM").is_some_and(|term| term != "dumb")
}

/// The name of the terminal this runs in, such as `pts/3`.
pub fn terminal_name() -> Option<String> {
    let name = ttyname(stdin(), Vec::new()).ok()?.into_string().ok()?;
    Some(name.strip_prefix("/dev/").unwrap_or(&name).to_string())
}

/// Columns and rows of the terminal this runs in.
pub fn size() -> (u16, u16) {
    match tcgetwinsize(stdin()) {
        Ok(size) if size.ws_col > 0 && size.ws_row > 0 => (size.ws_col, size.ws_row),
        _ => (80, 24),
    }
}

/// Lets all terminals leave a session, which goes on.
pub fn detach(cell: &Path, session: &Info) -> Result<()> {
    match ask(cell, session.number, to_server::ALL_LEAVE)? {
        Some(_) => Ok(()),
        None => Err(NOT_ATTACHABLE.to_string()),
    }
}

const NOT_ATTACHABLE: &str =
    "that session runs in a terminal or script of its own, so nobody can attach or detach";

/// Ends sessions, with what runs in them. What is done already is kept.
pub fn stop(cell: &Path, sessions: &[Info]) -> Result<()> {
    let signal = |session: &Info, signal| {
        // It may have ended by itself.
        let _ =
            i32::try_from(session.process).ok().and_then(Pid::from_raw).map(|id| kill_process(id, signal));
    };
    for session in sessions {
        if !matches!(ask(cell, session.number, to_server::STOP), Ok(Some(_))) {
            signal(session, Signal::TERM);
        }
    }
    let left = |time: Duration| -> Result<Vec<Info>> {
        let start = std::time::Instant::now();
        loop {
            let mut left = turn::sessions(cell)?;
            left.retain(|other| sessions.iter().any(|session| session.number == other.number));
            if left.is_empty() || start.elapsed() > time {
                return Ok(left);
            }
            // There is no way to be told when the lock of another is free.
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    for session in left(PATIENCE)? {
        signal(&session, Signal::KILL);
    }
    match left(PATIENCE)?.first() {
        Some(session) => Err(format!("session {} did not end", session.number)),
        None => Ok(()),
    }
}
