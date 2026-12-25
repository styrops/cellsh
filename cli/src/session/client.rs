//! The side of the terminal that a person has.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cellsh_shell::Terminal;

use super::{pack, receive, send, size, socket, terminal_name, to_client, to_server};
use crate::repository::Result;
use crate::terminal::{self, Screen};

/// How often to look whether the terminal has another size.
const LOOK: Duration = Duration::from_millis(100);

const CTRL_C: u8 = 3;

/// Starts a session in the background. `args` are for its shell. With a
/// `limit` it is a job, which ends after that time.
pub fn start(
    cell: &Path,
    number: u32,
    (columns, rows): (u16, u16),
    limit: Option<Duration>,
    args: &[String],
) -> Result<()> {
    let failed = |error: io::Error| format!("the session cannot start: {error}");
    let limit = limit.unwrap_or_default().as_secs();
    let mut server = Command::new(std::env::current_exe().map_err(failed)?)
        .arg("--serve")
        .arg(cell)
        .args([number.to_string(), columns.to_string(), rows.to_string(), limit.to_string()])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        // It says there what is wrong, before it is ready.
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    let mut line = String::new();
    if let Some(output) = server.stdout.take() {
        BufReader::new(output).read_line(&mut line).map_err(failed)?;
    }
    if line == "ready\n" { Ok(()) } else { Err(line.trim().to_string()) }
}

/// Shows a session on this terminal, until it ends or the terminal leaves.
pub fn attach(cell: &Path, name: &str, number: u32, watches: bool) -> Result<i32> {
    let server = UnixStream::connect(socket(cell, number)?).map_err(|_| super::NOT_ATTACHABLE.to_string())?;
    let gone = |error: io::Error| format!("session {number} was cut off: {error}");
    let mut hello = pack(size()).to_vec();
    hello.push(watches.into());
    hello.extend_from_slice(terminal_name().unwrap_or_default().as_bytes());
    send(&server, to_server::ATTACH, &hello).map_err(gone)?;

    let screen = Screen::default();
    screen.set_raw(true);
    let show = || {
        let mut output = io::stdout().lock();
        // What is on the terminal moves up, to where one can scroll to.
        let rows = size().1;
        write!(output, "\x1b[{rows};1H{}", "\n".repeat(rows.into()))?;
        loop {
            match receive(&server)? {
                (to_client::SCREEN, picture) => {
                    output.write_all(&picture)?;
                    output.flush()?;
                }
                (to_client::ENDED, status) => {
                    return Ok(status.first_chunk().map(|status| i32::from_le_bytes(*status)));
                }
                (to_client::LEFT, _) => return Ok(None),
                _ => {}
            }
        }
    };
    let over = AtomicBool::new(false);
    let shown: io::Result<Option<i32>> = std::thread::scope(|scope| {
        scope.spawn(|| {
            // An error means that the session is over, which is seen below.
            let _ = type_keys(&server, watches, &over);
            let _ = server.shutdown(std::net::Shutdown::Write);
        });
        let shown = show();
        over.store(true, Ordering::Relaxed);
        shown
    });
    screen.set_raw(false);
    match shown {
        Ok(Some(status)) => Ok(status),
        Ok(None) => {
            println!("Session {number} goes on. Come back with: cellsh attach {name} {number}");
            Ok(0)
        }
        Err(error) => {
            print!("{}", super::screen::Picture::default().end());
            Err(gone(error))
        }
    }
}

fn type_keys(server: &UnixStream, watches: bool, over: &AtomicBool) -> io::Result<()> {
    let screen = Screen::default();
    let mut known = size();
    let mut buffer = [0; 4096];
    while !over.load(Ordering::Relaxed) {
        let now = size();
        if now != known {
            known = now;
            send(server, to_server::SIZE, &pack(now))?;
        }
        if !screen.wait(LOOK) {
            continue;
        }
        let length = terminal::read(&screen, &mut buffer, || true);
        if length == 0 || (watches && buffer[..length].contains(&CTRL_C)) {
            return Ok(());
        }
        if !watches {
            send(server, to_server::KEYS, &buffer[..length])?;
        }
    }
    Ok(())
}
