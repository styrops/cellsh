//! The `cellsh` command: runs a shell in a cell that lasts, or in a new one
//! that is gone afterwards.

mod applied;
mod banks;
mod cells;
mod clean;
mod cron;
mod internet;
mod kubeconfig;
mod log;
mod login;
mod membrane;
mod mount;
mod network;
mod packages;
mod prompt;
mod repository;
mod root;
mod schedule;
mod services;
#[cfg_attr(not(unix), path = "session/none.rs")]
mod session;
mod started;
mod terminal;
mod turn;
mod unit;
mod up;
mod watch;

use rustix::fs::{FileType, fstat};
use rustix::stdio::stdin;
use std::alloc::System;
use std::cell::{Cell, RefCell};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cap::Cap;
use cellsh_runtime::Runtime;
use cellsh_shell::files::{Found, absolute};

use cellsh_shell::{
    Answer, Host, Io, NoAnswer, NotStarted, Running, Shell, Start, Taken, Terminal, quote_if_needed,
};

use banks::Access;
use log::Log;
use membrane::Membrane;
use mount::Mount;
use started::Started;
use turn::{Presence, Session, Turn};

const USAGE: &str =
    "usage: cellsh [OPTION ...] [CELL] [-c COMMAND [NAME [ARGUMENT ...]] | -n SCRIPT | SCRIPT [ARGUMENT ...]]
       cellsh CELL -a [TASK]     talk with the agent in the cell, or give it one task
       cellsh new|list|install|remove|upgrade|rules|log|login|bank|help ...
       cellsh sessions|attach|detach|stop CELL ...
       cellsh cron ...
       cellsh services ...
       cellsh network ...
       cellsh up|down|ps ...
options: --name NAME              call the session so, for `cellsh attach`
         --mount FILE.bank:/PATH  show a bank in the cell, read-only
         --mount FOLDER:/PATH     work in a git folder: each command that changes files is a commit
         --root FILE.bank         start from a bank with programs in /bin, needs --publisher
         --publisher ID           only accept releases by this publisher
         --passphrase-file FILE   for encrypted files, instead of asking";

/// Deeply nested scripts need far more than the usual stack. Only what is
/// used takes up memory.
const STACK: usize = 1024 * 1024 * 1024;

/// No script can use more memory than this. Going past it ends the process.
const MAX_MEMORY: usize = 2 * 1024 * 1024 * 1024;

#[global_allocator]
static MEMORY: Cap<System> = Cap::new(System, MAX_MEMORY);

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Whether a simple terminal waits at the prompt, where Ctrl-C leaves.
static WAITS_PLAINLY: AtomicBool = AtomicBool::new(false);

struct Machine {
    runtime: Runtime,
    screen: terminal::Screen,
    /// Set when the output has nowhere to go, such as a closed pipe.
    output_closed: Cell<bool>,
    mounts: RefCell<Vec<Mount>>,
    /// Only for a cell that lasts. Its files are the first of the mounts.
    shared: RefCell<Option<Shared>>,
    /// What runs, for the history.
    command: RefCell<String>,
    /// Set while there is nothing to do but wait, for a key or an answer.
    waits: Cell<bool>,
    /// When its files were saved last.
    saved: Cell<Instant>,
    /// If terminals can leave this session and come back.
    own: RefCell<Option<session::Own>>,
    itself: Weak<Machine>,
    /// Only a cell that lasts has one.
    log: RefCell<Option<Log>>,
    /// The way out. Without it everything is stopped.
    membrane: RefCell<Option<Rc<Membrane>>>,
}

/// A cell that other sessions may use too.
struct Shared {
    name: String,
    turn: Turn,
    session: Session,
    _presence: Presence,
}

/// How long to wait after a failure before others can have the turn again.
const AFTER_FAILURE: Duration = Duration::from_secs(5);

/// A command that runs for long is saved so often, also if nobody else looks at
/// the files. More would be lost if the power fails.
const SAVE_AGAIN: Duration = Duration::from_mins(5);

/// A person is told why nothing happens after this time.
const LONG: Duration = Duration::from_secs(2);

/// How often to look for something that a program waits for.
const LOOK: Duration = Duration::from_millis(20);

/// The longest text of a command that is kept in a commit.
const MAX_MESSAGE: usize = 4096;

impl Machine {
    /// Takes the turn, if this session does not have it, and what the others
    /// did in the meantime. False if `stop` said so first.
    fn hold(&self, stop: impl Fn() -> bool) -> Result<bool, String> {
        let shared = self.shared.borrow();
        let Some(shared) = shared.as_ref().filter(|shared| !shared.turn.is_held()) else { return Ok(true) };
        if !shared.turn.take(stop)? {
            return Ok(false);
        }
        match self.mounts.borrow_mut().first_mut() {
            Some(cell) => cell.catch_up().map(|()| true),
            None => Ok(true),
        }
    }

    /// Lets others work, while nothing runs here.
    fn rest(&self) {
        if let Some(shared) = &*self.shared.borrow() {
            shared.turn.give();
        }
    }

    /// Lets others work for a moment if they wait for it, in the middle of a
    /// command. What it changed so far is saved first. False if this session
    /// has to end what it does. One that waits does not take the turn back.
    fn pass_on(&self) -> bool {
        let is =
            |what: fn(&Turn) -> bool| self.shared.borrow().as_ref().is_some_and(|shared| what(&shared.turn));
        if !is(Turn::is_wanted) {
            if self.saved.get().elapsed() > SAVE_AGAIN && is(Turn::is_held) {
                // It says so if that fails, and tries again later.
                self.save_cell(&self.command.borrow(), false);
            }
            return true;
        }
        let saved = self.save_cell(&self.command.borrow(), false);
        if let Some(shared) = &*self.shared.borrow() {
            if !saved {
                shared.turn.keep(AFTER_FAILURE);
                return true;
            }
            if self.waits.get() {
                shared.turn.give();
                return true;
            }
            shared.turn.pass_on();
        }
        self.hold(|| INTERRUPTED.load(Ordering::Relaxed)).unwrap_or_else(|error| {
            eprintln!("cellsh: {error}");
            false
        })
    }

    /// Waits for something, while others work. A program that uses files
    /// afterwards has to [`Host::catch_up`] first.
    fn wait_alone<T>(&self, wait: impl FnOnce() -> T) -> T {
        self.waits.set(true);
        let result = wait();
        self.waits.set(false);
        result
    }

    /// Waits for something, while others work. False if it should end instead.
    fn wait_for<T>(&self, wait: impl FnOnce() -> T) -> (T, bool) {
        let result = self.wait_alone(wait);
        let goes_on = self.hold(|| INTERRUPTED.load(Ordering::Relaxed)).unwrap_or_else(|error| {
            eprintln!("cellsh: {error}");
            false
        });
        (result, goes_on)
    }

    /// Commits what changed in a cell that lasts, with who did it.
    fn save_cell(&self, command: &str, last: bool) -> bool {
        let shared = self.shared.borrow();
        let Some(shared) = &*shared else { return true };
        self.saved.set(Instant::now());
        let command: String = command.chars().take(MAX_MESSAGE).collect();
        let message = format!("{command}\n\nSession: {}", shared.session.number);
        self.mounts.borrow_mut().first_mut().is_none_or(|cell| cell.save(&message, last))
    }

    /// Commits what a command changed. False if that failed. The `last` time
    /// also what can wait.
    fn save(&self, command: &str, last: bool) -> bool {
        let mut saved = self.save_cell(command, last);
        let own = usize::from(self.shared.borrow().is_some());
        for mount in self.mounts.borrow_mut().iter_mut().skip(own) {
            saved &= mount.save(command, last);
        }
        saved
    }

    /// The terminal where the command was typed.
    fn who(&self) -> String {
        if self.shared.borrow().as_ref().is_some_and(|shared| shared.session.is_service()) {
            return "service".to_string();
        }
        let who = match &*self.own.borrow() {
            Some(own) => own.who(),
            None => session::terminal_name(),
        };
        who.filter(|who| !who.is_empty()).unwrap_or_else(|| "-".to_string())
    }

    /// Writes to the log. False if that failed.
    fn note(&self, write: impl FnOnce(&mut Log) -> Result<(), String>) -> bool {
        match self.log.borrow_mut().as_mut().map(write) {
            Some(Err(error)) => {
                eprintln!("cellsh: the command log cannot be written: {error}");
                false
            }
            _ => true,
        }
    }
}

/// What the cell is made of.
#[derive(Default)]
struct Setup {
    /// The folder of a cell that lasts, with its name.
    cell: Option<(String, PathBuf)>,
    /// The number of a session that the server started.
    session: Option<u32>,
    /// What the session is called, or empty.
    name: String,
    root: Option<String>,
    /// What to mount, and where.
    mounts: Vec<(String, String)>,
    access: Access,
}

impl Host for Machine {
    fn run(
        &self,
        program: &[u8],
        args: &[String],
        environment: &[(String, String)],
        io: Box<dyn Io>,
    ) -> Result<i32, String> {
        let result = self.runtime.run(program, args, environment, io).map_err(|error| error.to_string());
        self.catch_up();
        result
    }

    fn catch_up(&self) {
        // Others give the turn back soon, also if this one has to end.
        if let Err(error) = self.hold(|| false) {
            eprintln!("cellsh: {error}");
        }
    }

    fn read_input(&self, buffer: &mut [u8]) -> usize {
        let read = || terminal::read(&self.screen, buffer, || self.interrupted());
        match self.wait_for(read) {
            (length, true) => length,
            _ => 0,
        }
    }

    fn write_output(&self, bytes: &[u8]) -> bool {
        let mut output = io::stdout().lock();
        // A person sees everything at once, also half a line.
        let written = output.write_all(bytes).is_ok() && (!self.is_terminal(1) || output.flush().is_ok());
        self.output_closed.set(self.output_closed.get() || !written);
        written
    }

    fn write_errors(&self, bytes: &[u8]) -> bool {
        // Keeps the two in the order they were written.
        let flushed = io::stdout().lock().flush().is_ok();
        self.output_closed.set(self.output_closed.get() || !flushed);
        io::stderr().lock().write_all(bytes).is_ok()
    }

    fn now(&self) -> Duration {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
    }

    fn random(&self) -> u32 {
        // Every `RandomState` starts from fresh random keys.
        RandomState::new().hash_one(0u8) as u32
    }

    fn is_terminal(&self, fd: u32) -> bool {
        match fd {
            0 => io::stdin().is_terminal(),
            1 => io::stdout().is_terminal(),
            _ => io::stderr().is_terminal(),
        }
    }

    fn has_input(&self) -> bool {
        // A terminal is a device, and so is `/dev/null`.
        fstat(stdin()).is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) != FileType::CharacterDevice)
    }

    fn terminal(&self) -> Option<&dyn Terminal> {
        Some(self)
    }

    fn send(&self, program: &str, head: &str, body: &[u8]) -> Result<Box<dyn Answer>, NoAnswer> {
        let machine = Weak::clone(&self.itself);
        // The counters may only be used in turn.
        if !self.hold(|| INTERRUPTED.load(Ordering::Relaxed)).unwrap_or(false) {
            return Err(NoAnswer::Stopped);
        }
        let interrupted = Rc::new(move || machine.upgrade().is_none_or(|machine| machine.interrupted()));
        let membrane = self.membrane.borrow().clone().ok_or(NoAnswer::Stopped)?;
        let answer = membrane.send(program, head, body, interrupted)?;
        Ok(Box::new(Waiting { what: answer, machine: Weak::clone(&self.itself) }))
    }

    fn tell(&self, program: &str, place: &str, value: &[u8]) -> Result<(), NoAnswer> {
        self.membrane.borrow().clone().ok_or(NoAnswer::Stopped)?.tell(program, place, value)
    }

    fn take(&self, program: &str, place: &str) -> Result<Box<dyn Taken>, NoAnswer> {
        let machine = Weak::clone(&self.itself);
        let interrupted = Rc::new(move || machine.upgrade().is_none_or(|machine| machine.interrupted()));
        let membrane = self.membrane.borrow().clone().ok_or(NoAnswer::Stopped)?;
        let taken = membrane.take(program, place, interrupted)?;
        Ok(Box::new(Waiting { what: taken, machine: Weak::clone(&self.itself) }))
    }

    fn start(&self, _: &str, what: Start) -> Result<Box<dyn Running>, NotStarted> {
        let machine = Weak::clone(&self.itself);
        let interrupted = move || machine.upgrade().is_none_or(|machine| machine.interrupted());
        let shared = self.shared.borrow();
        let shared = shared.as_ref().ok_or(NotStarted::NotHere)?;
        // It should find what this program did so far.
        if shared.turn.is_held() && !self.save_cell(&self.command.borrow(), false) {
            return Err(NotStarted::Failed);
        }
        let chain = self.membrane.borrow().as_ref().map(|membrane| membrane.chain()).unwrap_or_default();
        let started = Started::new(&shared.name, &what, &chain, Box::new(interrupted))?;
        shared.turn.give();
        Ok(Box::new(Waiting { what: started, machine: Weak::clone(&self.itself) }))
    }

    fn wait(&self, longest: Duration, keys: bool, other: &mut dyn FnMut() -> bool) -> (bool, bool) {
        let start = Instant::now();
        self.wait_alone(|| {
            loop {
                let left = longest.saturating_sub(start.elapsed());
                let ready = other();
                let time = if ready { Duration::ZERO } else { left.min(LOOK) };
                let key = keys && self.screen.wait(time);
                if key || ready || left.is_zero() || self.interrupted() {
                    return (key, ready);
                }
                if !keys {
                    std::thread::sleep(time);
                }
            }
        })
    }

    fn interrupted(&self) -> bool {
        self.output_closed.get() || INTERRUPTED.load(Ordering::Relaxed) || !self.pass_on()
    }

    fn detach(&self) -> bool {
        self.own.borrow().as_ref().is_some_and(session::Own::leave)
    }

    fn command_starts(&self, command: &str) -> bool {
        match self.hold(|| INTERRUPTED.load(Ordering::Relaxed)) {
            Ok(true) => {}
            // The shell sees that itself.
            Ok(false) => return true,
            Err(error) => {
                eprintln!("cellsh: {error}");
                return false;
            }
        }
        self.command.replace(command.to_string());
        if let Some(shared) = &*self.shared.borrow() {
            shared.session.runs(command);
        }
        // Nothing runs that is not written down.
        self.note(|log| log.start(&self.who(), command))
    }

    fn command_done(&self, command: &str, status: i32) {
        // It is away if Ctrl-C came while others worked.
        if let Err(error) = self.hold(|| false) {
            eprintln!("cellsh: {error}");
        }
        // Both are reported there. Saving is tried again after the next
        // command, and that one does not start without the log.
        let _ = self.note(|log| log.end(status));
        let _ = self.save(command, false);
    }
}

/// Lets others work while something is on its way.
struct Waiting<T> {
    what: T,
    machine: Weak<Machine>,
}

impl<T: Answer + ?Sized> Answer for Waiting<Box<T>> {
    fn head(&mut self) -> Option<&str> {
        self.machine.upgrade()?.wait_alone(|| self.what.head())
    }

    fn read(&mut self, buffer: &mut [u8]) -> Option<usize> {
        self.machine.upgrade()?.wait_alone(|| self.what.read(buffer))
    }

    fn is_ready(&mut self) -> bool {
        self.what.is_ready()
    }
}

impl Taken for Waiting<Box<dyn Taken>> {
    fn answer(&mut self, status: u16, body: &[u8]) -> bool {
        self.what.answer(status, body)
    }
}

impl Running for Waiting<Started> {
    fn read(&mut self, buffer: &mut [u8]) -> usize {
        self.machine.upgrade().map_or(0, |machine| machine.wait_alone(|| self.what.read(buffer)))
    }

    fn is_ready(&mut self) -> bool {
        self.what.is_ready()
    }

    fn status(&mut self) -> i32 {
        self.machine.upgrade().map_or(130, |machine| machine.wait_alone(|| self.what.status()))
    }
}

impl Terminal for Machine {
    fn size(&self) -> (u16, u16) {
        self.screen.size()
    }

    fn set_raw(&self, raw: bool) -> bool {
        self.screen.set_raw(raw)
    }
}

fn main() -> ExitCode {
    let run = || match start() {
        // Only the lowest eight bits of an exit code count, as in Bash.
        Ok(status) => ExitCode::from(status as u8),
        Err(message) => {
            eprintln!("cellsh: {message}");
            ExitCode::from(2)
        }
    };
    match std::thread::Builder::new().stack_size(STACK).spawn(run).map(|thread| thread.join()) {
        Ok(Ok(code)) => code,
        _ => ExitCode::FAILURE,
    }
}

fn start() -> Result<i32, String> {
    started::follow_parent();
    let mut args = Vec::new();
    for arg in std::env::args_os().skip(1) {
        args.push(arg.into_string().map_err(|_| "arguments must be valid text")?);
    }
    if args.first().is_some_and(|arg| arg == "bank") {
        return banks::command(&args[1..]).map(|()| 0);
    }
    if args.first().is_some_and(|arg| arg == "login") {
        return login::command(&args[1..]).map(|()| 0);
    }
    if let Some(result) = cells::command(&args) {
        return result;
    }
    if let [flag, cell, words @ ..] = args.as_slice()
        && flag == started::JOBS
    {
        return match words.first().map(String::as_str) {
            Some("systemctl" | "journalctl") => services::for_program(cell, words),
            Some("cell") => network::for_program(cell, words),
            _ => cron::for_program(cell, words).map(|()| 0),
        };
    }
    if let [flag, cell, name] = args.as_slice()
        && flag == services::RUN
    {
        return run_service(cell, name);
    }
    if let [flag, folder] = args.as_slice()
        && flag == "--compile"
    {
        return cells::compile(folder.as_ref()).map(|()| 0);
    }
    if let [flag, cell, number, columns, rows, limit, rest @ ..] = args.as_slice()
        && flag == "--serve"
    {
        let size = (columns.parse().map_err(|_| USAGE)?, rows.parse().map_err(|_| USAGE)?);
        let number = number.parse().map_err(|_| USAGE)?;
        let limit = limit.parse().map_err(|_| USAGE)?;
        let limit = (limit > 0).then(|| Duration::from_secs(limit));
        // The one who started it reads it there.
        let _ =
            session::serve(cell.as_ref(), number, size, limit, rest).inspect_err(|error| println!("{error}"));
        return Ok(0);
    }
    let all = args.clone();
    let mut setup = Setup::default();
    let mut options = 0;
    while let Some(option) = args.get(options).filter(|arg| arg.starts_with("--") && *arg != "--version") {
        let value = args.get(options + 1).ok_or(USAGE)?.clone();
        match option.as_str() {
            "--mount" => {
                let (from, to) = value.rsplit_once(':').filter(|(_, to)| to.starts_with('/')).ok_or(USAGE)?;
                setup.mounts.push((from.to_string(), absolute("/", to)));
            }
            "--session" => setup.session = Some(value.parse().map_err(|_| USAGE)?),
            "--name" if cells::is_name(&value) && value.parse::<u32>().is_err() => setup.name = value,
            "--name" => return Err(format!("{value:?} cannot be the name of a session")),
            "--root" => setup.root = Some(value),
            "--publisher" => setup.access.publishers.push(value),
            "--passphrase-file" => setup.access.passphrase_file = Some(value.into()),
            _ => return Err(USAGE.to_string()),
        }
        options += 2;
    }
    let mut args = args.split_off(options);
    if let Some(folder) = args.first().and_then(|name| cells::find(name)) {
        setup.cell = Some((args.remove(0), folder));
    }
    if let Some((name, folder)) = &setup.cell
        && args.is_empty()
        && setup.session.is_none()
        && session::can_start()
    {
        let number = turn::new_number(folder)?;
        session::start(folder, number, session::size(), None, &all)?;
        return session::attach(folder, name, number, false);
    }
    let (mut shell, machine) = new_cell(&setup)?;
    let mut status = match args.split_first() {
        None if io::stdin().is_terminal() => prompt::talk(
            &mut shell,
            setup.cell.as_ref().map(|(name, _)| name.as_str()),
            &setup.mounts,
            setup.session.is_some(),
            || {
                INTERRUPTED.store(false, Ordering::Relaxed);
                machine.rest();
            },
            &WAITS_PLAINLY,
        )?,
        None => {
            // It may take long until all of it is there.
            machine.rest();
            let mut text = Vec::new();
            io::stdin().read_to_end(&mut text).map_err(|error| error.to_string())?;
            shell.run_script(&String::from_utf8_lossy(&text))
        }
        Some((flag, rest)) if flag == "-c" => {
            let (command, rest) = rest.split_first().ok_or(USAGE)?;
            if let Some((name, rest)) = rest.split_first() {
                shell.state.name = name.clone();
                shell.state.positional = rest.to_vec();
            }
            shell.fatal_code = 127;
            shell.run_script(command)
        }
        // The same as typing `agent` there, but each word stays as it is.
        Some((flag, rest)) if flag == "-a" => {
            let (name, _) = setup.cell.as_ref().ok_or("-a needs a cell, as in: cellsh work -a")?;
            if shell.find_program("agent").is_none() {
                return Err(format!("{name} has no program `agent`"));
            }
            let words: Vec<String> = rest.iter().map(|word| format!(" {}", quote_if_needed(word))).collect();
            shell.run_script(&format!("agent{}", words.concat()))
        }
        Some((flag, rest)) if flag == "-n" => {
            let path = rest.first().ok_or(USAGE)?;
            let text = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
            shell.state.name = path.clone();
            shell.state.options.noexec = true;
            shell.run_script(&String::from_utf8_lossy(&text))
        }
        Some((flag, _)) if flag == "--version" => {
            println!("cellsh {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some((flag, _)) if flag.starts_with('-') => return Err(USAGE.to_string()),
        Some((path, rest)) => {
            let text = std::fs::read(path).map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound
                    && !path.contains(['/', '.'])
                    && setup.cell.is_none()
                {
                    return format!("there is no cell or script {path}. `cellsh new {path}` makes a cell");
                }
                format!("{path}: {error}")
            })?;
            shell.state.name = path.clone();
            shell.state.positional = rest.to_vec();
            shell.run_script(&String::from_utf8_lossy(&text))
        }
    };
    end(&machine, &mut status)?;
    Ok(status)
}

fn end(machine: &Machine, status: &mut i32) -> Result<(), String> {
    // What was done while the shell ended.
    machine.hold(|| false)?;
    if !machine.save("End of the session", true) && *status == 0 {
        *status = 1;
    }
    // If the output is closed there is nobody left to tell.
    let _ = io::stdout().flush();
    Ok(())
}

/// Runs a service of a cell until it ends.
fn run_service(cell: &str, name: &str) -> Result<i32, String> {
    started::end_with_parent();
    let folder = cells::existing(cell)?;
    let unit = services::planned(&folder, name)?;
    let setup = Setup {
        cell: Some((cell.to_string(), folder)),
        name: format!("{name}{}", services::END),
        ..Setup::default()
    };
    let (mut shell, machine) = new_cell(&setup)?;
    if !matches!(shell.files.find(&unit.folder), Some(Found::Folder)) {
        return Err(format!("there is no folder {}", unit.folder));
    }
    shell.state.folder = absolute("/", &unit.folder);
    shell.set("PWD", &shell.state.folder.clone()).map_err(|_| "PWD cannot be set")?;
    for (name, value) in &unit.environment {
        shell.set(name, value).map_err(|_| format!("{name} cannot be set"))?;
        shell.variable_mut(name).exported = true;
    }
    shell.fatal_code = 127;
    let mut status = shell.run_script(&unit.command);
    end(&machine, &mut status)?;
    Ok(status)
}

fn new_cell(setup: &Setup) -> Result<(Shell, Rc<Machine>), String> {
    let runtime = cells::runtime()?;
    let machine = Rc::new_cyclic(|itself| Machine {
        runtime,
        screen: terminal::Screen::default(),
        output_closed: Cell::new(false),
        mounts: RefCell::default(),
        log: RefCell::default(),
        membrane: RefCell::default(),
        shared: RefCell::default(),
        command: RefCell::default(),
        waits: Cell::new(false),
        saved: Cell::new(Instant::now()),
        own: RefCell::default(),
        itself: Weak::clone(itself),
    });
    let wake = machine.runtime.waker();
    if setup.cell.is_some() {
        // So that programs that only compute let other sessions work too.
        let wake = machine.runtime.waker();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(terminal::PATIENCE);
                wake();
            }
        });
    }
    let on_interrupt = move || {
        if WAITS_PLAINLY.load(Ordering::Relaxed) {
            // What the commands before changed is saved already.
            std::process::exit(130);
        }
        INTERRUPTED.store(true, Ordering::Relaxed);
        wake();
    };
    ctrlc::set_handler(on_interrupt).map_err(|e| e.to_string())?;
    let mut shell = Shell::new(Rc::clone(&machine) as Rc<dyn Host>);
    let mut home = "/home";
    if let Some((name, folder)) = &setup.cell {
        if setup.root.is_some() {
            return Err("--root is for a new cell. This one has its programs already".to_string());
        }
        let mounts: Vec<&str> = setup.mounts.iter().map(|(_, to)| to.as_str()).collect();
        let number = match setup.session {
            Some(number) => {
                machine.own.replace(Some(session::Own::new(folder, number)?));
                number
            }
            None => turn::new_number(folder)?,
        };
        let session = Session::new(folder, number, &setup.name)?;
        let (start, told) = (Instant::now(), Cell::new(false));
        let stop = || {
            if start.elapsed() > LONG && !told.replace(true) {
                eprintln!("cellsh: waiting for another session in {name}, which is busy");
            }
            INTERRUPTED.load(Ordering::Relaxed)
        };
        let cell = cells::Cell::session(folder, &shell.files, &mounts, &stop)
            .map_err(|error| format!("{name}: {error}"))?;
        *machine.log.borrow_mut() = Some(Log::new(&shell.files, &cell.tree, number));
        machine.shared.replace(Some(Shared {
            name: name.clone(),
            turn: cell.turn,
            session,
            _presence: cell.presence,
        }));
        machine.membrane.replace(Some(Rc::new(Membrane::new(folder, cell.packages, number))));
        machine.mounts.borrow_mut().push(cell.mount);
        cells::protect(&shell.files)?;
        if let Some(hosts) = network::hosts(folder) {
            shell.files.put("/etc/hosts", hosts.into_bytes())?;
        }
        home = "/";
    } else if let Some(root) = &setup.root {
        if setup.access.publishers.is_empty() {
            return Err("--root needs --publisher, since the programs come from there".to_string());
        }
        let files = banks::contents(setup.access.read(root.as_ref())?.files);
        shell.files.mount("/", files, false)?;
    } else {
        cells::add_programs(&shell.files)?;
        shell.files.set_writable("/bin", false)?;
    }
    for folder in [home, "/tmp"] {
        shell.files.set_writable(folder, true).map_err(|error| format!("{folder}: {error}"))?;
    }
    for (number, (from, to)) in setup.mounts.iter().enumerate() {
        if let Some((_, other)) =
            setup.mounts[..number].iter().find(|(_, other)| to.starts_with(&format!("{other}/")))
        {
            return Err(format!("{to} is inside {other}, which is mounted too"));
        }
        if Path::new(from).is_dir() {
            let mount = Mount::new(&shell.files, to, from.as_ref())?;
            machine.mounts.borrow_mut().push(mount);
        } else {
            let files = banks::contents(setup.access.read(from.as_ref())?.files);
            shell.files.mount(to, files, false).map_err(|error| format!("{to}: {error}"))?;
        }
    }
    shell.state.folder = home.to_string();
    for name in ["HOME", "PWD"] {
        // Cannot fail: a new shell has no readonly variables.
        let _ = shell.set(name, home);
    }
    Ok((shell, machine))
}
