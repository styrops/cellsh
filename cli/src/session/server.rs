//! The process that holds a session while terminals come and go.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::Child;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{FdFlags, fcntl_setfd, ioctl_fionbio};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};

use super::screen::{Picture, Screen};
use super::{at, go_to_background, receive, send, socket, to_client, to_server, unpack};
use crate::cron::{self, Ended};
use crate::repository::Result;

/// How long to wait before looking whether the session should end.
const PATIENCE: Timespec = Timespec { tv_sec: 0, tv_nsec: 50_000_000 };

/// A new size stays for this long. Programs look twice in a second whether it
/// is another one, and one that missed a change would not draw what is gone.
const SETTLED: Duration = Duration::from_millis(600);

/// How long the shell has to end by itself.
const LAST_CHANCE: Duration = Duration::from_secs(5);

struct Terminal {
    name: String,
    size: (u16, u16),
    leaves: bool,
}

struct State {
    screen: Screen,
    size: (u16, u16),
    /// When it got this size.
    sized: Instant,
    /// Counts what changed, so each terminal knows whether it is behind.
    version: u64,
    terminals: BTreeMap<u64, Terminal>,
    next: u64,
    /// Where Enter was pressed last, and what that terminal is called. It may
    /// have left since.
    last: Option<(u64, String)>,
    /// The other end of the terminal of the shell, until the session ends.
    shell: Option<File>,
    ended: Option<i32>,
}

struct Server {
    state: Mutex<State>,
    changed: Condvar,
}

impl Server {
    fn state(&self) -> MutexGuard<'_, State> {
        // Another thread that failed leaves nothing half done.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes something that the terminals have to know.
    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state();
        let result = change(&mut state);
        state.version += 1;
        drop(state);
        self.changed.notify_all();
        result
    }

    /// Makes the screen as large as the smallest terminal. Is called again and
    /// again.
    fn fit(&self) {
        let mut state = self.state();
        let sizes = || state.terminals.values().map(|terminal| terminal.size);
        let columns = sizes().map(|(columns, _)| columns).min();
        let rows = sizes().map(|(_, rows)| rows).min();
        // Without a terminal it stays as it is.
        let size = columns.zip(rows).unwrap_or(state.size);
        if size == state.size || state.sized.elapsed() < SETTLED {
            return;
        }
        state.size = size;
        state.sized = Instant::now();
        state.screen.set_size(size);
        state.version += 1;
        if let Some(shell) = &state.shell {
            // Programs then draw for another size, which is no harm.
            let _ = tcsetwinsize(shell, window(size));
        }
        drop(state);
        self.changed.notify_all();
    }

    /// Passes on what was typed. Waits while the shell does not read, but not
    /// when the session ends.
    fn press(&self, mut keys: &[u8]) {
        while !keys.is_empty() {
            let written = match &self.state().shell {
                Some(shell) => (&*shell).write(keys),
                None => return,
            };
            match written {
                Ok(length) => keys = &keys[length..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return,
            }
        }
    }

    /// Talks to one who connected.
    fn serve(self: &Arc<Self>, stream: UnixStream) -> io::Result<()> {
        if !is_same_user(&stream) {
            return Ok(());
        }
        let (kind, content) = receive(&stream)?;
        let answer = match kind {
            to_server::ATTACH => return self.attach(stream, &content),
            to_server::WHO => self.state().last.as_ref().map(|(_, name)| name.clone()),
            to_server::LEAVE => self.change(|state| {
                let (id, _) = state.last.clone()?;
                state.terminals.get_mut(&id)?.leaves = true;
                None
            }),
            to_server::ALL_LEAVE => self.change(|state| {
                state.terminals.values_mut().for_each(|terminal| terminal.leaves = true);
                None
            }),
            // For the shell it is as if the terminal was closed.
            to_server::STOP => self.change(|state| {
                state.shell = None;
                None
            }),
            _ => return Ok(()),
        };
        send(&stream, to_client::ANSWER, answer.unwrap_or_default().as_bytes())
    }

    fn attach(self: &Arc<Self>, stream: UnixStream, content: &[u8]) -> io::Result<()> {
        let (Some(size), Some((&watches, name))) =
            (unpack(content), content.get(4..).and_then(<[u8]>::split_first))
        else {
            return Ok(());
        };
        let name = crate::log::escape(&String::from_utf8_lossy(name));
        let id = self.change(|state| {
            state.next += 1;
            state.terminals.insert(state.next, Terminal { name, size, leaves: false });
            state.next
        });
        let (server, output) = (Arc::clone(self), stream.try_clone()?);
        std::thread::spawn(move || {
            // An error means that it left without saying so.
            let _ = server.show(id, &output);
            let _ = output.shutdown(std::net::Shutdown::Both);
        });
        while let Ok((kind, content)) = receive(&stream) {
            match kind {
                to_server::KEYS if watches == 0 => {
                    if content.contains(&b'\r') || content.contains(&b'\n') {
                        let mut state = self.state();
                        state.last = state.terminals.get(&id).map(|terminal| (id, terminal.name.clone()));
                    }
                    self.press(&content);
                }
                to_server::SIZE => {
                    if let (Some(size), Some(terminal)) =
                        (unpack(&content), self.state().terminals.get_mut(&id))
                    {
                        terminal.size = size;
                    }
                }
                _ => {}
            }
        }
        self.change(|state| state.terminals.remove(&id));
        Ok(())
    }

    /// Draws for one terminal until it leaves. If it is slow it only gets the
    /// last picture, and nobody else waits for it.
    fn show(&self, id: u64, output: &UnixStream) -> io::Result<()> {
        let mut version = 0;
        let mut before: Option<Picture> = None;
        loop {
            let mut state = self.state();
            while state.version == version {
                state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
            }
            version = state.version;
            // At first only what is on the screen now.
            let count = before.as_ref().map_or(usize::MAX, Picture::count);
            let (picture, gone) = state.screen.picture(count);
            let leaves = state.terminals.get(&id).is_none_or(|terminal| terminal.leaves);
            let ended = state.ended;
            drop(state);

            if before.as_ref() != Some(&picture) {
                send(output, to_client::SCREEN, picture.draw(before.as_ref(), &gone).as_bytes())?;
            }
            if leaves || ended.is_some() {
                send(output, to_client::SCREEN, picture.end().as_bytes())?;
            }
            if let Some(status) = ended {
                return send(output, to_client::ENDED, &status.to_le_bytes());
            }
            if leaves {
                return send(output, to_client::LEFT, &[]);
            }
            before = Some(picture);
        }
    }
}

/// The folder of the socket is closed to others already.
fn is_same_user(#[cfg_attr(not(target_os = "linux"), expect(unused))] stream: &UnixStream) -> bool {
    #[cfg(target_os = "linux")]
    return rustix::net::sockopt::socket_peercred(stream)
        .is_ok_and(|other| other.uid == rustix::process::geteuid());
    #[cfg(not(target_os = "linux"))]
    true
}

fn window((columns, rows): (u16, u16)) -> Winsize {
    Winsize { ws_col: columns, ws_row: rows, ws_xpixel: 0, ws_ypixel: 0 }
}

/// A new terminal: the end that the server has, and the one for the shell.
fn new_terminal(size: (u16, u16)) -> io::Result<(File, File)> {
    let ours: OwnedFd = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
    fcntl_setfd(&ours, FdFlags::CLOEXEC)?;
    grantpt(&ours)?;
    unlockpt(&ours)?;
    let name = ptsname(&ours, Vec::new())?.into_string().map_err(|_| io::ErrorKind::InvalidData)?;
    let flags = rustix::fs::OFlags::RDWR | rustix::fs::OFlags::NOCTTY | rustix::fs::OFlags::CLOEXEC;
    let theirs = rustix::fs::open(name, flags, rustix::fs::Mode::empty())?;
    // On macOS neither works before the other end is open.
    tcsetwinsize(&ours, window(size))?;
    ioctl_fionbio(&ours, true)?;
    Ok((ours.into(), theirs.into()))
}

/// Runs the shell of a session, until it ends. `args` are for it.
/// With a `limit` it is a job of a schedule.
pub fn serve(
    cell: &Path,
    number: u32,
    size: (u16, u16),
    limit: Option<Duration>,
    args: &[String],
) -> Result<()> {
    let failed = |error: io::Error| format!("the session cannot start: {error}");
    go_to_background()?;
    let path = socket(cell, number)?;
    let listener = UnixListener::bind(&path).map_err(at(&path))?;
    let result = run(&listener, &path, number, size, limit, args).map_err(failed);
    // Nobody can come any more.
    let _ = fs::remove_file(&path);
    let end = result?;
    if limit.is_some() {
        let name = args.iter().skip_while(|arg| *arg != "--name").nth(1).map_or("", String::as_str);
        let End { status, time, too_long, output } = end;
        return cron::ended(cell, &Ended { name, number, status, time, too_long, output: &output });
    }
    Ok(())
}

struct End {
    status: i32,
    time: Duration,
    too_long: bool,
    output: String,
}

fn run(
    listener: &UnixListener,
    path: &Path,
    number: u32,
    size: (u16, u16),
    limit: Option<Duration>,
    args: &[String],
) -> io::Result<End> {
    let start = Instant::now();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    let (ours, theirs) = new_terminal(size)?;
    let mut shell = crate::started::itself()?
        .args(["--session", &number.to_string()])
        .args(args)
        // What `Screen` understands.
        .env("TERM", "xterm-256color")
        .stdin(theirs.try_clone()?)
        .stdout(theirs.try_clone()?)
        .stderr(theirs)
        .spawn()?;
    let mut output = ours.try_clone()?;
    let state = State {
        screen: Screen::new(size, limit.is_some()),
        size,
        sized: Instant::now(),
        version: 1,
        terminals: BTreeMap::new(),
        next: 0,
        // A schedule types the command of a job.
        last: limit.map(|_| (0, "cron".to_string())),
        shell: Some(ours),
        ended: None,
    };
    let server = Arc::new(Server { state: Mutex::new(state), changed: Condvar::new() });
    let (listener, accepting) = (listener.try_clone()?, Arc::clone(&server));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let server = Arc::clone(&accepting);
            // One that is cut off is of no use to anybody.
            std::thread::spawn(move || server.serve(stream).ok());
        }
    });
    // The one who started it may come now.
    println!("ready");
    rustix::stdio::dup2_stdout(File::options().write(true).open("/dev/null")?)?;

    let mut buffer = [0; 65536];
    let mut too_long = false;
    while server.state().shell.is_some() {
        if limit.is_some_and(|limit| start.elapsed() > limit) {
            too_long = true;
            break;
        }
        server.fit();
        let mut from_shell = [PollFd::new(&output, PollFlags::IN)];
        if poll(&mut from_shell, Some(&PATIENCE)).unwrap_or(0) == 0 {
            continue;
        }
        match output.read(&mut buffer) {
            Ok(length @ 1..) => server.change(|state| state.screen.write(&buffer[..length])),
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
            // The shell has closed its end.
            _ => break,
        }
    }
    drop(output);
    server.state().shell = None;
    let status = wait(&mut shell)?;
    let time = start.elapsed();
    server.change(|state| state.ended = Some(status));
    let output = server.state().screen.text();
    // Each terminal is told before this process is gone.
    let start = Instant::now();
    let mut state = server.state();
    while !state.terminals.is_empty() && start.elapsed() < LAST_CHANCE {
        let waited = server.changed.wait_timeout(state, LAST_CHANCE);
        state = waited.unwrap_or_else(PoisonError::into_inner).0;
    }
    Ok(End { status, time, too_long, output })
}

fn wait(shell: &mut Child) -> io::Result<i32> {
    let start = Instant::now();
    loop {
        if let Some(status) = shell.try_wait()? {
            return Ok(status.code().unwrap_or(1));
        }
        if start.elapsed() > LAST_CHANCE {
            shell.kill()?;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
