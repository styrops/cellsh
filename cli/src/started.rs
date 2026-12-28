//! What programs start: other sessions of the same cell. Each is a process of
//! its own, with no more rights than a command that a person types there.

use std::io::{self, Read, pipe};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, sync_channel};
use std::time::{Duration, Instant};

use cellsh_shell::{NotStarted, Running, Start};

use crate::network::CHAIN;

/// Tells a session how many programs started each other before it.
pub const DEPTH: &str = "CELLSH_DEPTH";
const MAX_DEPTH: u32 = 3;

/// The hidden command that a program's look at its jobs becomes.
pub const JOBS: &str = "--jobs";

const PART: usize = 16 * 1024;

/// How often to look whether the person pressed Ctrl-C.
const LOOK: Duration = Duration::from_millis(20);

/// How long a session may take to save what it did, when it has to end.
const PATIENCE: Duration = Duration::from_secs(3);

fn depth() -> u32 {
    std::env::var(DEPTH).ok().and_then(|depth| depth.parse().ok()).unwrap_or(0)
}

/// For a session that a program started: it ends with the one it is for.
pub fn follow_parent() {
    if depth() > 0 {
        end_with_parent();
    }
}

pub fn end_with_parent() {
    // Without this it only goes on for longer than anybody needs it.
    #[cfg(target_os = "linux")]
    let _ = rustix::process::set_parent_process_death_signal(Some(rustix::process::Signal::TERM));
    // Other systems do not tell, so this looks. An orphan gets another parent.
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use rustix::process::{Signal, getpid, getppid, kill_process};
        let parent = getppid();
        let _ = std::thread::Builder::new().spawn(move || {
            while getppid() == parent {
                std::thread::sleep(Duration::from_millis(200));
            }
            let _ = kill_process(getpid(), Signal::TERM);
        });
    }
}

/// Starts cellsh again, as it is now. Its file may be another one since an
/// update, or gone, but what runs goes on with what it began with.
pub fn itself() -> io::Result<Command> {
    let path = std::env::current_exe()?;
    if cfg!(target_os = "linux") && !path.exists() {
        return Ok(Command::new("/proc/self/exe"));
    }
    Ok(Command::new(path))
}

pub struct Started {
    child: Child,
    output: Receiver<Vec<u8>>,
    part: Vec<u8>,
    used: usize,
    is_over: bool,
    interrupted: Box<dyn Fn() -> bool>,
}

impl Started {
    pub fn new(
        cell: &str,
        what: &Start,
        chain: &[String],
        interrupted: Box<dyn Fn() -> bool>,
    ) -> Result<Self, NotStarted> {
        if depth() >= MAX_DEPTH {
            return Err(NotStarted::TooDeep);
        }
        Self::spawn(cell, what, chain, interrupted).map_err(|error| {
            eprintln!("cellsh: nothing can be started: {error}");
            NotStarted::Failed
        })
    }

    fn spawn(
        cell: &str,
        what: &Start,
        chain: &[String],
        interrupted: Box<dyn Fn() -> bool>,
    ) -> io::Result<Self> {
        let (mut from, to) = pipe()?;
        let mut command = itself()?;
        match what {
            Start::Command(line) => command.args([cell, "-c", line]),
            Start::Jobs(words) => command.args([JOBS, cell]).args(*words),
        };
        command.env(DEPTH, (depth() + 1).to_string());
        // What led to the program also led to this.
        command.env(CHAIN, chain.join(","));
        command.stdin(Stdio::null()).stdout(to.try_clone()?).stderr(to);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Ctrl-C is for the program, which decides what becomes of this.
            command.process_group(0);
        }
        let child = command.spawn()?;
        // Otherwise the output never ends, since this could still write.
        drop(command);
        let (part_to, output) = sync_channel(4);
        std::thread::Builder::new().spawn(move || {
            loop {
                let mut part = vec![0; PART];
                let Ok(length @ 1..) = from.read(&mut part) else { return };
                part.truncate(length);
                if part_to.send(part).is_err() {
                    return;
                }
            }
        })?;
        Ok(Started { child, output, part: Vec::new(), used: 0, is_over: false, interrupted })
    }

    fn is_empty(&self) -> bool {
        self.used == self.part.len()
    }

    #[cfg(unix)]
    fn signal(&self, signal: rustix::process::Signal) {
        // It may have ended by itself.
        let _ = rustix::process::kill_process_group(rustix::process::Pid::from_child(&self.child), signal);
    }
}

impl Running for Started {
    fn read(&mut self, buffer: &mut [u8]) -> usize {
        while self.is_empty() && !self.is_over {
            match self.output.recv_timeout(LOOK) {
                Ok(part) => (self.part, self.used) = (part, 0),
                Err(RecvTimeoutError::Disconnected) => self.is_over = true,
                Err(RecvTimeoutError::Timeout) if (self.interrupted)() => return 0,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        let rest = &self.part[self.used..];
        let length = rest.len().min(buffer.len());
        buffer[..length].copy_from_slice(&rest[..length]);
        self.used += length;
        length
    }

    fn is_ready(&mut self) -> bool {
        if self.is_empty() && !self.is_over {
            match self.output.try_recv() {
                Ok(part) => (self.part, self.used) = (part, 0),
                Err(TryRecvError::Disconnected) => self.is_over = true,
                Err(TryRecvError::Empty) => return false,
            }
        }
        true
    }

    fn status(&mut self) -> i32 {
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return status.code().unwrap_or(137),
                Ok(None) if !(self.interrupted)() => std::thread::sleep(LOOK),
                _ => return 130,
            }
        }
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        // It must not wait for somebody to read what it writes.
        self.output = sync_channel(0).1;
        let start = Instant::now();
        #[cfg(unix)]
        if matches!(self.child.try_wait(), Ok(None)) {
            self.signal(rustix::process::Signal::TERM);
        }
        while cfg!(unix) && matches!(self.child.try_wait(), Ok(None)) {
            if start.elapsed() > PATIENCE {
                #[cfg(unix)]
                self.signal(rustix::process::Signal::KILL);
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        // Does nothing if it is over.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
