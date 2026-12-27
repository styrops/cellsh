//! Runs the syntax tree.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Duration;

use crate::ast::*;
use crate::files::{Content, Files, Found, TOO_LARGE, absolute};
use crate::host::{Answer, Host, Io, NoAnswer, NotStarted, Running, Start, Stream, Taken, Terminal};
use crate::parser::{Parser, is_name};
use crate::text::{quote, quote_if_needed};
use crate::variables::{Key, Place, Scope, Value, Variable};

/// How deep functions, subshells and scripts may call each other.
const MAX_CALLS: usize = 1000;

/// Why normal running stops. Errors are reported before they are returned.
#[derive(Debug, Clone, PartialEq)]
pub enum Flow {
    Break(u32),
    Continue(u32),
    Return(i32),
    Exit(i32),
    /// Drops the current command line. The next one still runs.
    Abort,
    /// The person asked to stop.
    Interrupted,
}

pub type Status = Result<i32, Flow>;

#[derive(Debug, Clone)]
pub struct Options {
    pub allexport: bool,
    pub braceexpand: bool,
    pub errexit: bool,
    pub errtrace: bool,
    pub noclobber: bool,
    pub noexec: bool,
    pub noglob: bool,
    pub nounset: bool,
    pub pipefail: bool,
    pub xtrace: bool,
    pub dotglob: bool,
    pub extglob: bool,
    pub failglob: bool,
    pub globstar: bool,
    pub inherit_errexit: bool,
    pub lastpipe: bool,
    pub nocaseglob: bool,
    pub nocasematch: bool,
    pub nullglob: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            allexport: false,
            braceexpand: true,
            errexit: false,
            errtrace: false,
            noclobber: false,
            noexec: false,
            noglob: false,
            nounset: false,
            pipefail: false,
            xtrace: false,
            dotglob: false,
            extglob: false,
            failglob: false,
            globstar: false,
            inherit_errexit: false,
            lastpipe: false,
            nocaseglob: false,
            nocasematch: false,
            nullglob: false,
        }
    }
}

impl Options {
    /// Options of `set -o`, with their letter.
    pub fn set_options(&mut self) -> [(&'static str, char, &mut bool); 10] {
        [
            ("allexport", 'a', &mut self.allexport),
            ("braceexpand", 'B', &mut self.braceexpand),
            ("errexit", 'e', &mut self.errexit),
            ("errtrace", 'E', &mut self.errtrace),
            ("noclobber", 'C', &mut self.noclobber),
            ("noexec", 'n', &mut self.noexec),
            ("noglob", 'f', &mut self.noglob),
            ("nounset", 'u', &mut self.nounset),
            ("pipefail", ' ', &mut self.pipefail),
            ("xtrace", 'x', &mut self.xtrace),
        ]
    }

    /// Options of `shopt`.
    pub fn shell_options(&mut self) -> [(&'static str, &mut bool); 9] {
        [
            ("dotglob", &mut self.dotglob),
            ("extglob", &mut self.extglob),
            ("failglob", &mut self.failglob),
            ("globstar", &mut self.globstar),
            ("inherit_errexit", &mut self.inherit_errexit),
            ("lastpipe", &mut self.lastpipe),
            ("nocaseglob", &mut self.nocaseglob),
            ("nocasematch", &mut self.nocasematch),
            ("nullglob", &mut self.nullglob),
        ]
    }

    /// The value of `$-`.
    pub fn letters(&self) -> String {
        let mut letters: Vec<char> = self
            .clone()
            .set_options()
            .into_iter()
            .filter(|(_, letter, on)| **on && *letter != ' ')
            .map(|(_, letter, _)| letter)
            .collect();
        // Bash looks programs up only once unless `h` is off.
        letters.push('h');
        letters.sort_by_key(|letter| (letter.is_uppercase(), *letter));
        letters.into_iter().collect()
    }
}

#[derive(Debug, Clone)]
pub struct Call {
    pub name: String,
    pub source: String,
    pub line: usize,
}

/// Everything a subshell gets its own copy of.
#[derive(Clone)]
pub struct State {
    pub scopes: Vec<Scope>,
    pub functions: HashMap<String, Rc<Function>>,
    pub positional: Vec<String>,
    /// `$0`
    pub name: String,
    pub options: Options,
    pub folder: String,
    pub folder_stack: Vec<String>,
    pub fds: BTreeMap<u32, Stream>,
    pub traps: BTreeMap<String, String>,
    pub status: i32,
    pub pipe_status: Vec<i32>,
    pub last_background: Option<u32>,
    pub line: usize,
    pub subshell: u32,
    pub loops: u32,
    pub calls: Vec<Call>,
    /// Above zero where a failure is expected, such as after `if`.
    pub guard: u32,
    pub seconds_base: i64,
    pub random: Cell<u32>,
    pub last_random: Cell<u32>,
    /// Where `getopts` is inside a group such as `-abc`.
    pub option_position: usize,
}

pub struct Shell {
    pub state: State,
    pub files: Files,
    pub host: Rc<dyn Host>,
    pub interactive: bool,
    /// The exit code for errors that end the shell.
    pub fatal_code: i32,
    pub arith_depth: usize,
    /// Status of the last `$(...)`, for commands that only assign.
    pub substitution_status: Option<i32>,
    /// `>(...)` commands that run when their input is complete.
    pub waiting: Vec<Waiting>,
    /// The same for `exec > >(...)`, which lasts until the end.
    waiting_for_end: Vec<Waiting>,
    pub process_fds: Vec<u32>,
    pub jobs: BTreeMap<u32, i32>,
    depth: usize,
}

/// The command of a `>(...)`.
pub struct Waiting {
    pub input: Content,
    pub list: List,
    /// The open files from where it was written.
    pub fds: BTreeMap<u32, Stream>,
}

/// An argument of `declare` and its relatives.
pub enum Given {
    Text(String),
    Assignment(Assignment),
}

struct ProgramIo {
    /// Where the program is, which decides what it may do outside.
    program: String,
    files: Files,
    host: Rc<dyn Host>,
    streams: [Option<Stream>; 3],
    too_large: Rc<Cell<bool>>,
}

impl ProgramIo {
    /// Files are also for other sessions, which work while a program waits.
    fn shares(&self, stream: &Stream) {
        if matches!(stream, Stream::File(_)) {
            self.host.catch_up();
        }
    }
}

impl Io for ProgramIo {
    fn read(&mut self, buffer: &mut [u8]) -> usize {
        let Some(stream) = &self.streams[0] else { return 0 };
        self.shares(stream);
        stream.read(&*self.host, buffer)
    }

    fn write(&mut self, fd: u32, bytes: &[u8]) -> bool {
        let Some(stream) = &self.streams[fd as usize] else { return false };
        self.shares(stream);
        let result = stream.write(&*self.host, bytes);
        if result == Err(TOO_LARGE) {
            self.too_large.set(true);
        }
        result.is_ok()
    }

    fn files(&self) -> &Files {
        self.host.catch_up();
        &self.files
    }

    fn random(&self) -> u32 {
        self.host.random()
    }

    fn is_terminal(&self, fd: u32) -> bool {
        match self.streams.get(fd as usize) {
            Some(Some(Stream::Input)) => self.host.is_terminal(0),
            Some(Some(Stream::Output)) => self.host.is_terminal(1),
            Some(Some(Stream::Errors)) => self.host.is_terminal(2),
            _ => false,
        }
    }

    fn has_input(&self) -> bool {
        match self.streams.first() {
            Some(Some(Stream::Input)) => self.host.has_input(),
            Some(Some(Stream::File(_))) => true,
            _ => false,
        }
    }

    fn terminal(&self) -> Option<&dyn Terminal> {
        let is_person = self.is_terminal(0) && self.is_terminal(1);
        self.host.terminal().filter(|_| is_person)
    }

    fn interrupted(&self) -> bool {
        self.host.interrupted()
    }

    fn send(&self, head: &str, body: &[u8]) -> Result<Box<dyn Answer>, NoAnswer> {
        self.host.send(&self.program, head, body)
    }

    fn tell(&self, place: &str, value: &[u8]) -> Result<(), NoAnswer> {
        self.host.tell(&self.program, place, value)
    }

    fn take(&self, place: &str) -> Result<Box<dyn Taken>, NoAnswer> {
        self.host.take(&self.program, place)
    }

    fn start(&self, what: Start) -> Result<Box<dyn Running>, NotStarted> {
        self.host.start(&self.program, what)
    }

    fn wait(&self, longest: Duration, keys: bool, other: &mut dyn FnMut() -> bool) -> (bool, bool) {
        self.host.wait(longest, keys && self.terminal().is_some(), other)
    }
}

/// The program that the first line of a script names, with its options. `None`
/// for the shell itself.
fn interpreter_of(first: &str) -> Option<Vec<&str>> {
    let mut words = first.strip_prefix("#!")?.split_whitespace().peekable();
    let mut program = words.next()?;
    if program.ends_with("/env") {
        words.next_if_eq(&"-S");
        program = words.next()?;
    }
    let name = program.rsplit('/').next()?;
    (!name.is_empty() && !name.ends_with("sh")).then(|| [name].into_iter().chain(words).collect())
}

impl Shell {
    pub fn new(host: Rc<dyn Host>) -> Self {
        let now = host.now().as_secs() as i64;
        let random = host.random();
        let state = State {
            scopes: vec![Scope::default()],
            functions: HashMap::new(),
            positional: Vec::new(),
            name: "cellsh".to_string(),
            options: Options::default(),
            folder: "/".to_string(),
            folder_stack: Vec::new(),
            fds: BTreeMap::from([(0, Stream::Input), (1, Stream::Output), (2, Stream::Errors)]),
            traps: BTreeMap::new(),
            status: 0,
            pipe_status: vec![0],
            last_background: None,
            line: 1,
            subshell: 0,
            loops: 0,
            calls: Vec::new(),
            guard: 0,
            seconds_base: now,
            random: Cell::new(random),
            last_random: Cell::new(0),
            option_position: 1,
        };
        let mut shell = Shell {
            state,
            files: Files::default(),
            host,
            interactive: false,
            fatal_code: 1,
            arith_depth: 0,
            substitution_status: None,
            waiting: Vec::new(),
            waiting_for_end: Vec::new(),
            process_fds: Vec::new(),
            jobs: BTreeMap::new(),
            depth: 0,
        };
        for (name, text, exported) in [
            ("BASH_VERSION", "5.2.0-cellsh", false),
            ("HOME", "/home", true),
            ("HOSTNAME", "cell", false),
            ("IFS", " \t\n", false),
            ("OPTIND", "1", false),
            ("PATH", "/bin:/usr/bin", true),
            ("PS4", "+ ", false),
            ("PWD", "/", true),
        ] {
            let value = Some(Value::Text(text.to_string()));
            let variable = Variable { value, exported, ..Variable::default() };
            shell.state.scopes[0].variables.insert(name.to_string(), variable);
        }
        let version = ["5", "2", "0", "1", "release", "cellsh"];
        let items = (0..).zip(version.map(String::from)).collect();
        let variable = Variable { value: Some(Value::List(items)), ..Variable::default() };
        shell.state.scopes[0].variables.insert("BASH_VERSINFO".to_string(), variable);
        shell
    }

    // Reporting.

    pub fn report(&mut self, message: &str) {
        let text = format!("{}: line {}: {message}\n", self.state.name, self.state.line);
        if let Some(stream) = self.state.fds.get(&2) {
            // There is nowhere left to report a failure to.
            let _ = stream.write(&*self.host, text.as_bytes());
        }
    }

    pub fn abort(&mut self, message: &str) -> Flow {
        self.report(message);
        Flow::Abort
    }

    /// An error that ends the shell, unless a person is typing in it.
    pub fn fatal(&mut self, message: &str) -> Flow {
        self.report(message);
        if self.state.subshell > 0 {
            Flow::Exit(1)
        } else if self.interactive {
            Flow::Abort
        } else {
            Flow::Exit(self.fatal_code)
        }
    }

    /// Writes for a built-in command. Returns its exit code.
    pub fn print(&mut self, bytes: &[u8]) -> Status {
        self.print_to(1, bytes)
    }

    pub fn print_to(&mut self, fd: u32, bytes: &[u8]) -> Status {
        let result = match self.state.fds.get(&fd) {
            Some(stream) => stream.write(&*self.host, bytes),
            None => Err("Bad file descriptor"),
        };
        match result {
            Ok(()) => Ok(0),
            Err(reason) => {
                self.report(&format!("write error: {reason}"));
                if reason == "File too large" { Err(Flow::Exit(1)) } else { Ok(1) }
            }
        }
    }

    // Whole scripts.

    /// Runs a script from start to end and returns its exit code.
    pub fn run_script(&mut self, text: &str) -> i32 {
        let result = self.commands(text, 1, true);
        self.finish(result)
    }

    /// Runs what a person typed. `Some` is the exit code if the shell ends.
    pub fn run_line(&mut self, text: &str) -> Option<i32> {
        match self.commands(text, 1, true) {
            Err(Flow::Exit(_)) => Some(self.finish(Ok(self.state.status))),
            Err(Flow::Interrupted) => {
                self.state.status = 130;
                None
            }
            _ => None,
        }
    }

    pub fn finish(&mut self, result: Status) -> i32 {
        let mut status = match result {
            Ok(status) | Err(Flow::Exit(status) | Flow::Return(status)) => status,
            Err(Flow::Interrupted) => return 130,
            Err(_) => self.state.status,
        };
        status = self.exit_trap(status);
        for waiting in std::mem::take(&mut self.waiting_for_end) {
            // Its status is not visible to anyone, as in Bash.
            let _ = self.run_waiting(waiting);
        }
        status & 0xff
    }

    fn exit_trap(&mut self, status: i32) -> i32 {
        let Some(action) = self.state.traps.remove("EXIT") else { return status };
        self.state.status = status;
        match self.commands(&action, self.state.line, false) {
            Err(Flow::Exit(status)) => status,
            _ => status,
        }
    }

    /// Runs all commands in `text`. At the top of a script an error only
    /// drops one command line.
    fn commands(&mut self, text: &str, first_line: usize, top: bool) -> Status {
        let mut parser = Parser::new(text, first_line);
        let mut status = 0;
        loop {
            let start = parser.position();
            let list = match parser.next_command() {
                Ok(Some(list)) => list,
                Ok(None) => return Ok(status),
                Err(error) => {
                    let command = parser.since(start);
                    self.starts(&command, top)?;
                    self.state.line = error.line;
                    self.report(&error.message);
                    self.state.status = 2;
                    self.is_done(&command, top, 2);
                    return Ok(2);
                }
            };
            if self.state.options.noexec && !self.interactive {
                continue;
            }
            let command = parser.since(start);
            self.starts(&command, top)?;
            let result = self.list(&list);
            let code = match &result {
                Ok(status) | Err(Flow::Exit(status) | Flow::Return(status)) => *status,
                Err(Flow::Interrupted) => 130,
                Err(Flow::Abort) => 1,
                Err(_) => self.state.status,
            };
            self.is_done(&command, top, code);
            status = match result {
                Err(Flow::Abort) if top => {
                    self.state.status = 1;
                    1
                }
                Err(Flow::Exit(status)) => {
                    self.state.status = status;
                    return Err(Flow::Exit(status));
                }
                result => result?,
            };
        }
    }

    fn starts(&self, command: &str, top: bool) -> Result<(), Flow> {
        if top && self.state.subshell == 0 && !self.host.command_starts(command.trim()) {
            return Err(Flow::Exit(1));
        }
        Ok(())
    }

    fn is_done(&self, command: &str, top: bool, status: i32) {
        if top && self.state.subshell == 0 {
            self.host.command_done(command.trim(), status & 0xff);
        }
    }

    /// Runs text in the current shell, as `eval` does.
    pub fn evaluate(&mut self, text: &str) -> Status {
        let line = self.state.line;
        let result = self.nested(|shell| shell.commands(text, line, false));
        self.state.line = line;
        result
    }

    /// `source`
    pub fn source(&mut self, name: &str, text: &str, args: Vec<String>) -> Status {
        let line = self.state.line;
        let saved = (!args.is_empty()).then(|| std::mem::replace(&mut self.state.positional, args));
        self.state.calls.push(Call { name: "source".into(), source: name.into(), line });
        let result = self.nested(|shell| shell.commands(text, 1, false));
        self.state.calls.pop();
        if let Some(saved) = saved {
            self.state.positional = saved;
        }
        self.state.line = line;
        match result {
            Err(Flow::Return(status)) => Ok(status),
            result => result,
        }
    }

    fn nested<T>(&mut self, run: impl FnOnce(&mut Self) -> Result<T, Flow>) -> Result<T, Flow> {
        if self.depth >= MAX_CALLS {
            return Err(self.fatal("too many nested calls"));
        }
        self.depth += 1;
        let result = run(self);
        self.depth -= 1;
        result
    }

    /// Runs with a copy of the state, so nothing but files can change.
    pub fn subshell(&mut self, run: impl FnOnce(&mut Self) -> Status) -> Status {
        let saved = self.state.clone();
        self.state.subshell += 1;
        self.state.loops = 0;
        let errtrace = self.state.options.errtrace;
        self.state.traps.retain(|name, _| errtrace && name == "ERR");
        let result = self.nested(run);
        let status = match result {
            Ok(status) | Err(Flow::Exit(status) | Flow::Return(status)) => status,
            Err(Flow::Break(_) | Flow::Continue(_)) => 0,
            Err(Flow::Abort) => 1,
            Err(Flow::Interrupted) => {
                self.state = saved;
                return Err(Flow::Interrupted);
            }
        };
        let status = self.exit_trap(status) & 0xff;
        self.state = saved;
        self.state.status = status;
        Ok(status)
    }

    fn run_waiting(&mut self, waiting: Waiting) -> Status {
        self.subshell(|shell| {
            shell.state.fds = waiting.fds;
            shell.state.fds.insert(0, Stream::reader(waiting.input));
            shell.list(&waiting.list)
        })
    }

    // Lists and pipelines.

    pub fn list(&mut self, list: &List) -> Status {
        let mut status = 0;
        for item in list {
            status = if item.background { self.background(&item.chain)? } else { self.chain(&item.chain)? };
        }
        Ok(status)
    }

    /// `&`: runs to its end right away, so the order is always the same.
    fn background(&mut self, chain: &Chain) -> Status {
        let status = self.subshell(|shell| {
            shell.state.fds.insert(0, Stream::Null);
            shell.chain(chain)
        })?;
        let id = self.jobs.keys().next_back().map_or(2, |last| last + 1);
        self.jobs.insert(id, status);
        self.state.last_background = Some(id);
        self.state.status = 0;
        Ok(0)
    }

    fn chain(&mut self, chain: &Chain) -> Status {
        let mut status = self.pipeline(&chain.first, !chain.rest.is_empty())?;
        for (i, (join, pipeline)) in chain.rest.iter().enumerate() {
            if (*join == Join::And) == (status == 0) {
                status = self.pipeline(pipeline, i + 1 < chain.rest.len())?;
            }
        }
        Ok(status)
    }

    fn pipeline(&mut self, pipeline: &Pipeline, guarded: bool) -> Status {
        if !pipeline.timed {
            return self.untimed(pipeline, guarded);
        }
        let start = self.host.now();
        let result = self.untimed(pipeline, guarded);
        let seconds = self.host.now().saturating_sub(start).as_secs_f64();
        let line = format!("\nreal\t{}m{:.3}s\n", seconds as u64 / 60, seconds % 60.0);
        self.print_to(2, line.as_bytes())?;
        result
    }

    fn untimed(&mut self, pipeline: &Pipeline, guarded: bool) -> Status {
        let guard = self.state.guard;
        let trapped = self.state.traps.contains_key("ERR");
        self.state.guard += u32::from(guarded || pipeline.negate);
        let result = match &pipeline.stages[..] {
            [stage] => self.command(&stage.command),
            stages => self.stages(stages),
        };
        self.state.guard = guard;
        let mut status = result?;
        let [first, others @ ..] = &pipeline.stages[..] else { return Ok(status) };
        // A brace group that fails has already been dealt with inside.
        let own = !others.is_empty()
            || matches!(
                first.command.kind,
                Kind::Simple { .. } | Kind::Subshell(_) | Kind::Arith(_) | Kind::Condition(_)
            );
        if others.is_empty() && own {
            self.state.pipe_status = vec![status];
        }
        if pipeline.negate {
            status = i32::from(status == 0);
        } else if status != 0 && own && self.state.guard == 0 && !guarded {
            self.state.status = status;
            self.failed(status, trapped)?;
        }
        self.state.status = status;
        Ok(status)
    }

    /// A command failed where nobody checks it. `trapped` tells whether there
    /// was an ERR trap before it started.
    fn failed(&mut self, status: i32, trapped: bool) -> Result<(), Flow> {
        if trapped && let Some(action) = self.state.traps.get("ERR").cloned() {
            self.state.guard += 1;
            let result = self.evaluate(&action);
            self.state.guard -= 1;
            result?;
            self.state.status = status;
        }
        if self.state.options.errexit { Err(Flow::Exit(status)) } else { Ok(()) }
    }

    /// The stages run one after the other, each on the full output of the
    /// one before.
    fn stages(&mut self, stages: &[Stage]) -> Status {
        let mut input: Option<Content> = None;
        let mut statuses = Vec::new();
        for (i, stage) in stages.iter().enumerate() {
            let last = i + 1 == stages.len();
            let output = (!last).then(Content::default);
            let source = input.take().map(Stream::reader);
            let target = output.clone().map(|content| Stream::open(content, false, true, true));
            let connect = |shell: &mut Shell| {
                if let Some(source) = source {
                    shell.state.fds.insert(0, source);
                }
                if let Some(target) = target {
                    if stage.pipe_errors {
                        shell.state.fds.insert(2, target.clone());
                    }
                    shell.state.fds.insert(1, target);
                }
            };
            let status = if last && self.state.options.lastpipe {
                let saved = self.state.fds.clone();
                connect(self);
                let result = self.command(&stage.command);
                self.state.fds = saved;
                result?
            } else {
                self.subshell(|shell| {
                    connect(shell);
                    shell.command(&stage.command)
                })?
            };
            statuses.push(status);
            input = output;
        }
        let last = statuses.last().copied().unwrap_or(0);
        let failed = statuses.iter().rev().copied().find(|status| *status != 0);
        self.state.pipe_status = statuses;
        Ok(if self.state.options.pipefail { failed.unwrap_or(0) } else { last })
    }

    // Commands.

    fn command(&mut self, command: &Command) -> Status {
        if self.host.interrupted() {
            return Err(Flow::Interrupted);
        }
        self.state.line = command.line;
        let fds = self.process_fds.len();
        let waiting = self.waiting.len();
        let result = match &command.kind {
            Kind::Simple { assignments, args } => self.simple(assignments, args, &command.redirects),
            Kind::Function(function) => {
                self.state.functions.insert(function.name.clone(), Rc::clone(function));
                Ok(0)
            }
            kind if command.redirects.is_empty() => self.compound(kind),
            kind => {
                let saved = self.state.fds.clone();
                let result = match self.redirect(&command.redirects) {
                    Ok(true) => self.compound(kind),
                    Ok(false) => Ok(1),
                    Err(flow) => Err(flow),
                };
                self.state.fds = saved;
                result
            }
        };
        // `exec` may have taken over the ones from before.
        for fd in self.process_fds.split_off(fds.min(self.process_fds.len())) {
            self.state.fds.remove(&fd);
        }
        for waiting in self.waiting.split_off(waiting.min(self.waiting.len())) {
            self.run_waiting(waiting)?;
        }
        if let Ok(status) = result {
            self.state.status = status;
        }
        result
    }

    fn compound(&mut self, kind: &Kind) -> Status {
        match kind {
            Kind::Simple { .. } | Kind::Function(_) => Ok(0),
            Kind::Subshell(list) => self.subshell(|shell| shell.list(list)),
            Kind::Group(list) => self.list(list),
            Kind::If { branches, otherwise } => {
                for (condition, body) in branches {
                    if self.guarded(condition)? == 0 {
                        return self.list(body);
                    }
                }
                otherwise.as_ref().map_or(Ok(0), |body| self.list(body))
            }
            Kind::While { until, condition, body } => {
                let mut status = 0;
                loop {
                    let (go, stop) = self.in_loop(|shell| {
                        let go = (shell.guarded(condition)? == 0) != *until;
                        Ok(i32::from(go))
                    })?;
                    if stop || go == Some(0) {
                        return Ok(status);
                    }
                    if go.is_none() {
                        continue;
                    }
                    let (result, stop) = self.in_loop(|shell| shell.list(body))?;
                    status = result.unwrap_or(0);
                    if stop {
                        return Ok(status);
                    }
                }
            }
            Kind::For { name, words, body } => {
                let words = self.loop_words(words.as_ref())?;
                let mut status = 0;
                for word in words {
                    self.set(name, &word)?;
                    let (result, stop) = self.in_loop(|shell| shell.list(body))?;
                    status = result.unwrap_or(0);
                    if stop {
                        break;
                    }
                }
                Ok(status)
            }
            Kind::ForArith { init, condition, step, body } => {
                self.arith_word(init)?;
                let mut status = 0;
                while condition.is_empty() || self.arith_word(condition)? != 0 {
                    let (result, stop) = self.in_loop(|shell| shell.list(body))?;
                    status = result.unwrap_or(0);
                    if stop {
                        break;
                    }
                    self.arith_word(step)?;
                }
                Ok(status)
            }
            Kind::Select { name, words, body } => self.select(name, words.as_ref(), body),
            Kind::Case { word, arms } => {
                let text = self.expand_text(word)?;
                let mut status = 0;
                let mut fall_through = false;
                for arm in arms {
                    let mut hit = fall_through;
                    for pattern in &arm.patterns {
                        hit = hit || self.expand_pattern(pattern, false)?.matches(&text);
                    }
                    if !hit {
                        continue;
                    }
                    status = self.list(&arm.body)?;
                    fall_through = arm.end == ArmEnd::FallThrough;
                    if arm.end == ArmEnd::Stop {
                        break;
                    }
                }
                Ok(status)
            }
            Kind::Arith(word) => match self.arith_word(word) {
                Ok(value) => Ok(i32::from(value == 0)),
                Err(Flow::Abort) => Ok(1),
                Err(flow) => Err(flow),
            },
            Kind::Condition(condition) => Ok(i32::from(!self.condition(condition)?)),
        }
    }

    fn arith_word(&mut self, word: &Word) -> Result<i64, Flow> {
        let text = self.expand_document(word)?;
        self.arith(&text)
    }

    /// Runs a list whose failure is not an error.
    fn guarded(&mut self, list: &List) -> Status {
        self.state.guard += 1;
        let result = self.list(list);
        self.state.guard -= 1;
        result
    }

    /// Handles `break` and `continue`. Returns the status, if the body ran to
    /// its end, and whether the loop stops.
    fn in_loop(&mut self, run: impl FnOnce(&mut Self) -> Status) -> Result<(Option<i32>, bool), Flow> {
        if self.host.interrupted() {
            return Err(Flow::Interrupted);
        }
        let guard = self.state.guard;
        self.state.loops += 1;
        let result = run(self);
        self.state.loops -= 1;
        match result {
            Ok(status) => Ok((Some(status), false)),
            Err(Flow::Break(1)) => {
                self.state.guard = guard;
                Ok((None, true))
            }
            Err(Flow::Continue(1)) => {
                self.state.guard = guard;
                Ok((None, false))
            }
            Err(Flow::Break(levels)) => Err(Flow::Break(levels - 1)),
            Err(Flow::Continue(levels)) => Err(Flow::Continue(levels - 1)),
            Err(flow) => Err(flow),
        }
    }

    fn loop_words(&mut self, words: Option<&Vec<Word>>) -> Result<Vec<String>, Flow> {
        match words {
            Some(words) => self.expand_words(words),
            None => Ok(self.state.positional.clone()),
        }
    }

    fn select(&mut self, name: &str, words: Option<&Vec<Word>>, body: &List) -> Status {
        let words = self.loop_words(words)?;
        let mut status = 0;
        let mut show = true;
        while !words.is_empty() {
            let mut text = String::new();
            if show {
                for (i, word) in words.iter().enumerate() {
                    text.push_str(&format!("{}) {word}\n", i + 1));
                }
            }
            text.push_str(&self.text("PS3").unwrap_or_else(|| "#? ".to_string()));
            self.print_to(2, text.as_bytes())?;
            let Some(line) = self.read_line(0)? else {
                self.print(b"\n")?;
                return Ok(1);
            };
            self.set("REPLY", &line)?;
            show = line.is_empty();
            if show {
                continue;
            }
            let chosen = line.trim().parse::<usize>().ok().and_then(|n| words.get(n.wrapping_sub(1)));
            let chosen = chosen.cloned().unwrap_or_default();
            self.set(name, &chosen)?;
            let (result, stop) = self.in_loop(|shell| shell.list(body))?;
            status = result.unwrap_or(0);
            if stop {
                break;
            }
        }
        Ok(status)
    }

    // Simple commands.

    fn simple(&mut self, assignments: &[Assignment], args: &[Arg], redirects: &[Redirect]) -> Status {
        self.substitution_status = None;
        let mut words: Vec<String> = Vec::new();
        let mut given = Vec::new();
        for arg in args {
            match arg {
                Arg::Word(word) => {
                    let start = words.len();
                    self.expand_word(word, &mut words)?;
                    given.extend(words[start..].iter().cloned().map(Given::Text));
                }
                Arg::Assignment(assignment) => given.push(Given::Assignment(assignment.clone())),
            }
        }

        let saved = self.state.fds.clone();
        if words.is_empty() {
            let done = self.redirect(redirects);
            self.state.fds = saved;
            if !done? {
                return Ok(1);
            }
            for assignment in assignments {
                self.assign(assignment, true)?;
            }
            return Ok(self.substitution_status.unwrap_or(0));
        }

        if self.state.options.xtrace {
            let line: Vec<String> = words.iter().map(|word| quote_if_needed(word)).collect();
            self.trace(&line.join(" "));
        }
        let keep = words[0] == "exec" && words.len() == 1;
        match self.redirect(redirects) {
            Ok(true) => {}
            Ok(false) => {
                self.state.fds = saved;
                return Ok(1);
            }
            Err(flow) => {
                self.state.fds = saved;
                return Err(flow);
            }
        }
        if keep {
            self.process_fds.clear();
            self.waiting_for_end.append(&mut self.waiting);
            return Ok(0);
        }

        let scopes = self.state.scopes.len();
        let result = self.with_assignments(assignments, |shell| {
            if let Some(function) = shell.state.functions.get(&words[0]).cloned() {
                return shell.call(&function, words[1..].to_vec());
            }
            if let Some(result) = shell.declaring(&words[0], &given) {
                return result;
            }
            shell.run_unnamed(&words)
        });
        self.state.scopes.truncate(scopes);
        self.state.fds = saved;
        result
    }

    /// `NAME=value command`: the value only holds for this command.
    fn with_assignments(
        &mut self,
        assignments: &[Assignment],
        run: impl FnOnce(&mut Self) -> Status,
    ) -> Status {
        if !assignments.is_empty() {
            let mut scope = Scope::default();
            for assignment in assignments {
                let AssignedValue::Scalar(word) = &assignment.value else {
                    return Err(self.abort("an array cannot be set for one command"));
                };
                if self.variable(&assignment.name).is_some_and(|variable| variable.readonly) {
                    self.report(&format!("{}: readonly variable", assignment.name));
                    continue;
                }
                let mut text = self.expand_assigned(word)?;
                if assignment.append {
                    text = self.text_or_empty(&assignment.name) + &text;
                }
                let value = Some(Value::Text(text));
                let variable = Variable { value, exported: true, ..Variable::default() };
                scope.variables.insert(assignment.name.clone(), variable);
            }
            self.state.scopes.push(scope);
        }
        run(self)
    }

    /// Runs a built-in command or a program, but not a function.
    pub fn run_unnamed(&mut self, words: &[String]) -> Status {
        match self.builtin(&words[0], &words[1..]) {
            Some(result) => result,
            None => self.program(words),
        }
    }

    pub fn trace(&mut self, line: &str) {
        let start = self.text_or_empty("PS4");
        if let Some(stream) = self.state.fds.get(&2) {
            // Tracing must not change what the script does.
            let _ = stream.write(&*self.host, format!("{start}{line}\n").as_bytes());
        }
    }

    pub fn call(&mut self, function: &Rc<Function>, args: Vec<String>) -> Status {
        let line = self.state.line;
        let positional = std::mem::replace(&mut self.state.positional, args);
        let loops = std::mem::take(&mut self.state.loops);
        let guard = self.state.guard;
        let scopes = self.state.scopes.len();
        let source = self.state.calls.last().map_or(&self.state.name, |call| &call.source).clone();
        self.state.calls.push(Call { name: function.name.clone(), source, line });
        self.state.scopes.push(Scope { is_function: true, ..Scope::default() });
        // A function only sees its own ERR trap, unless `set -E` is on.
        let trap = if self.state.options.errtrace { None } else { self.state.traps.remove("ERR") };
        let result = self.nested(|shell| shell.command(&function.body));
        if let Some(trap) = trap {
            self.state.traps.entry("ERR".to_string()).or_insert(trap);
        }
        self.state.scopes.truncate(scopes);
        self.state.calls.pop();
        self.state.guard = guard;
        self.state.loops = loops;
        self.state.positional = positional;
        self.state.line = line;
        match result {
            Err(Flow::Return(status)) => Ok(status),
            result => result,
        }
    }

    // Programs.

    /// Where a program is, by name or path.
    pub fn find_program(&self, name: &str) -> Option<(String, Content)> {
        let file = |path: &str| match self.files.find(&absolute(&self.state.folder, path)) {
            Some(Found::File(content)) => Some((path.to_string(), content)),
            _ => None,
        };
        if name.contains('/') {
            return file(name);
        }
        let path = self.text_or_empty("PATH");
        path.split(':').find_map(|folder| {
            let folder = if folder.is_empty() { "." } else { folder };
            file(&format!("{}/{name}", folder.trim_end_matches('/')))
        })
    }

    pub fn program(&mut self, words: &[String]) -> Status {
        let name = &words[0];
        let Some((path, content)) = self.find_program(name) else {
            let is_folder =
                name.contains('/') && self.files.list(&absolute(&self.state.folder, name)).is_some();
            if is_folder {
                self.report(&format!("{name}: Is a directory"));
                return Ok(126);
            }
            let reason = if name.contains('/') { "No such file or directory" } else { "command not found" };
            self.report(&format!("{name}: {reason}"));
            return Ok(127);
        };
        // A copy, since a program can write to its own file.
        let bytes = content.bytes.borrow().clone();
        if bytes.starts_with(b"\0asm") {
            let too_large = Rc::new(Cell::new(false));
            let stream = |fd: u32| self.state.fds.get(&fd).cloned();
            let io = ProgramIo {
                program: absolute(&self.state.folder, &path),
                files: self.files.clone(),
                host: Rc::clone(&self.host),
                streams: [stream(0), stream(1), stream(2)],
                too_large: Rc::clone(&too_large),
            };
            // This is how a program knows the folder it runs in.
            let mut environment = self.environment();
            environment.retain(|(name, _)| name != "PWD");
            environment.push(("PWD".to_string(), self.state.folder.clone()));
            let result = self.host.run(&bytes, words, &environment, Box::new(io));
            return match result {
                _ if too_large.get() => {
                    self.report(&format!("{name}: write error: File too large"));
                    Err(Flow::Exit(1))
                }
                Ok(status) => Ok(status & 0xff),
                Err(reason) => {
                    self.report(&format!("{name}: {reason}"));
                    Ok(126)
                }
            };
        }
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) if !text.contains('\0') && !text.starts_with("\x7fELF") => text.to_string(),
            _ => {
                let reason = if bytes.starts_with(b"\x7fELF") {
                    "this is a Linux program, cells only run WebAssembly programs"
                } else {
                    "not a program"
                };
                self.report(&format!("{name}: {reason}"));
                return Ok(126);
            }
        };
        let first = text.lines().next().unwrap_or_default();
        if let Some(interpreter) = interpreter_of(first) {
            // Where it is on other computers does not matter. In a cell it is
            // the program with this name.
            // It can be a shell script, but no other, since those could name
            // each other for ever.
            let is_program = |(_, content): (String, Content)| {
                let bytes = content.bytes.borrow();
                let first = bytes.split(|byte| *byte == b'\n').next().unwrap_or_default();
                interpreter_of(&String::from_utf8_lossy(first)).is_none()
            };
            if !self.find_program(interpreter[0]).is_some_and(is_program) {
                self.report(&format!("{name}: {first}: there is no program {}", interpreter[0]));
                return Ok(126);
            }
            let interpreter = interpreter.into_iter().map(str::to_string);
            let words: Vec<String> = interpreter.chain([path]).chain(words[1..].iter().cloned()).collect();
            return self.program(&words);
        }
        self.script(&path, &text, words[1..].to_vec())
    }

    /// A script file gets a fresh shell with only the exported variables.
    fn script(&mut self, path: &str, text: &str, args: Vec<String>) -> Status {
        let environment = self.environment();
        self.subshell(|shell| {
            let fresh = Shell::new(Rc::clone(&shell.host)).state;
            let old = std::mem::replace(&mut shell.state, fresh);
            shell.state.fds = old.fds;
            shell.state.folder = old.folder;
            shell.state.subshell = old.subshell;
            shell.state.name = path.to_string();
            shell.state.positional = args;
            for (name, text) in environment {
                let variable = shell.variable_mut(&name);
                variable.value = Some(Value::Text(text));
                variable.exported = true;
            }
            shell.commands(text, 1, true)
        })
    }

    // Assignments.

    pub fn assign(&mut self, assignment: &Assignment, trace: bool) -> Result<(), Flow> {
        let name = self.resolve(&assignment.name);
        let sign = if assignment.append { "+=" } else { "=" };
        match &assignment.value {
            AssignedValue::Scalar(word) => {
                let text = self.expand_assigned(word)?;
                let index = match &assignment.index {
                    Some(word) => {
                        let index = self.expand_text(word)?;
                        Some(self.key(&name, &index)?)
                    }
                    None => None,
                };
                if trace && self.state.options.xtrace {
                    let shown = if text.is_empty() { text.clone() } else { quote_if_needed(&text) };
                    self.trace(&format!("{}{sign}{shown}", assignment.name));
                }
                self.write_place(&Place { name, index }, &text, assignment.append)
            }
            AssignedValue::Array(elements) => {
                let mut items: Vec<(Option<String>, bool, String)> = Vec::new();
                for element in elements {
                    if let Some(index) = &element.index {
                        let index = self.expand_text(index)?;
                        let text = self.expand_assigned(&element.value)?;
                        items.push((Some(index), element.append, text));
                    } else {
                        let mut words = Vec::new();
                        self.expand_word(&element.value, &mut words)?;
                        items.extend(words.into_iter().map(|word| (None, false, word)));
                    }
                }
                if trace && self.state.options.xtrace {
                    let shown: Vec<String> = items.iter().map(|(_, _, v)| quote_if_needed(v)).collect();
                    self.trace(&format!("{}{sign}({})", assignment.name, shown.join(" ")));
                }
                self.assign_items(&name, items, assignment.append)
            }
        }
    }

    fn assign_items(
        &mut self,
        name: &str,
        items: Vec<(Option<String>, bool, String)>,
        append: bool,
    ) -> Result<(), Flow> {
        if self.variable(name).is_some_and(|variable| variable.readonly) {
            return Err(self.abort(&format!("{name}: readonly variable")));
        }
        let is_map = self.is_map(name);
        let old = self.elements(name);
        let variable = self.variable_mut(name);
        variable.value =
            Some(if is_map { Value::Map(BTreeMap::new()) } else { Value::List(BTreeMap::new()) });
        let mut next = 0;
        if append {
            for (key, text) in old {
                if let Key::Number(number) = key {
                    next = number + 1;
                }
                self.write_raw(name, key, text);
            }
        }
        if is_map && items.iter().all(|(key, _, _)| key.is_none()) {
            // `map=(key value key value)`
            for pair in items.chunks(2) {
                let value = pair.get(1).map(|(_, _, value)| value.clone()).unwrap_or_default();
                let place = Place { name: name.to_string(), index: Some(Key::Text(pair[0].2.clone())) };
                self.write_place(&place, &value, false)?;
            }
            return Ok(());
        }
        for (key, append, text) in items {
            let key = match key {
                Some(key) => self.key(name, &key)?,
                None if is_map => {
                    self.report(&format!(
                        "{name}: {text}: must use subscript when assigning associative array"
                    ));
                    continue;
                }
                None => Key::Number(next),
            };
            if let Key::Number(number) = key {
                next = number + 1;
            }
            self.write_place(&Place { name: name.to_string(), index: Some(key) }, &text, append)?;
        }
        Ok(())
    }

    fn write_raw(&mut self, name: &str, key: Key, text: String) {
        match (&mut self.variable_mut(name).value, key) {
            (Some(Value::List(items)), Key::Number(number)) => {
                items.insert(number, text);
            }
            (Some(Value::Map(items)), Key::Text(key)) => {
                items.insert(key, text);
            }
            _ => {}
        }
    }

    // Redirects.

    /// Applies redirects in order. False if one failed, which was reported.
    fn redirect(&mut self, redirects: &[Redirect]) -> Result<bool, Flow> {
        for redirect in redirects {
            if !self.redirect_one(redirect)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn redirect_one(&mut self, redirect: &Redirect) -> Result<bool, Flow> {
        let default = match redirect.kind {
            RedirectKind::Read(_)
            | RedirectKind::ReadWrite(_)
            | RedirectKind::CopyInput(_)
            | RedirectKind::HereDocument(_)
            | RedirectKind::HereString(_) => 0,
            _ => 1,
        };
        let mut fd = redirect.fd.unwrap_or(default);
        if let Some(name) = &redirect.variable {
            let closes = |word: &Word| matches!(&word[..], [Part::Literal(text)] if text == "-");
            if let RedirectKind::CopyInput(word) | RedirectKind::CopyOutput(word) = &redirect.kind
                && closes(word)
            {
                fd = self.text_or_empty(name).parse().unwrap_or(u32::MAX);
            } else {
                fd = (10..).find(|fd| !self.state.fds.contains_key(fd)).unwrap_or(10);
                self.set(name, &fd.to_string())?;
            }
        }
        let content = |text: String| {
            let content = Content::default();
            *content.bytes.borrow_mut() = text.into_bytes();
            Stream::reader(content)
        };
        let stream = match &redirect.kind {
            RedirectKind::HereDocument(body) => {
                let text = match body.get() {
                    Some(body) => match &body[..] {
                        [Part::Quoted(text)] => text.clone(),
                        _ => self.expand_document(body)?,
                    },
                    None => String::new(),
                };
                Some(content(text))
            }
            RedirectKind::HereString(word) => Some(content(self.expand_text(word)? + "\n")),
            RedirectKind::CopyInput(word) | RedirectKind::CopyOutput(word) => {
                let target = self.expand_text(word)?;
                let output = matches!(redirect.kind, RedirectKind::CopyOutput(_));
                let (number, moved) = match target.strip_suffix('-') {
                    Some(number) => (number, true),
                    None => (target.as_str(), false),
                };
                if target == "-" {
                    self.state.fds.remove(&fd);
                    return Ok(true);
                } else if let Ok(from) = number.parse::<u32>() {
                    let Some(stream) = self.state.fds.get(&from).cloned() else {
                        self.report(&format!("{from}: Bad file descriptor"));
                        return Ok(false);
                    };
                    if moved {
                        self.state.fds.remove(&from);
                    }
                    Some(stream)
                } else if output && redirect.fd.is_none() {
                    let stream = self.open(&target, Mode::Write { force: false })?;
                    if let Some(stream) = &stream {
                        self.state.fds.insert(2, stream.clone());
                    }
                    stream
                } else {
                    self.report(&format!("{target}: ambiguous redirect"));
                    return Ok(false);
                }
            }
            RedirectKind::Read(word) => self.open_word(word, Mode::Read)?,
            RedirectKind::ReadWrite(word) => self.open_word(word, Mode::ReadWrite)?,
            RedirectKind::Write { target, force } => self.open_word(target, Mode::Write { force: *force })?,
            RedirectKind::Append(word) => self.open_word(word, Mode::Append)?,
            RedirectKind::Both { target, append } => {
                let mode = if *append { Mode::Append } else { Mode::Write { force: false } };
                let stream = self.open_word(target, mode)?;
                if let Some(stream) = &stream {
                    self.state.fds.insert(2, stream.clone());
                }
                stream
            }
        };
        let Some(stream) = stream else { return Ok(false) };
        self.state.fds.insert(fd, stream);
        Ok(true)
    }

    fn open_word(&mut self, word: &Word, mode: Mode) -> Result<Option<Stream>, Flow> {
        let mut names = Vec::new();
        self.expand_word(word, &mut names)?;
        match &names[..] {
            [name] => self.open(name, mode),
            _ => {
                self.report("ambiguous redirect");
                Ok(None)
            }
        }
    }

    /// Opens a file for a redirect. `None` if it failed, which was reported.
    fn open(&mut self, name: &str, mode: Mode) -> Result<Option<Stream>, Flow> {
        let path = absolute(&self.state.folder, name);
        let number = match path.as_str() {
            "/dev/stdin" => Some(0),
            "/dev/stdout" => Some(1),
            "/dev/stderr" => Some(2),
            _ => path.strip_prefix("/dev/fd/").and_then(|number| number.parse().ok()),
        };
        let result = if path == "/dev/null" {
            Ok(Stream::Null)
        } else if let Some(number) = number {
            self.state.fds.get(&number).cloned().ok_or("No such file or directory")
        } else if path.starts_with("/dev/") || name.is_empty() {
            Err("No such file or directory")
        } else if mode == Mode::Read {
            match self.files.find(&path) {
                Some(Found::File(content)) => Ok(Stream::reader(content)),
                Some(Found::Folder) => Err("Is a directory"),
                None => Err("No such file or directory"),
            }
        } else {
            let exists = self.files.find(&path).is_some();
            let protects = self.state.options.noclobber && mode == Mode::Write { force: false };
            if exists && protects {
                Err("cannot overwrite existing file")
            } else {
                self.files.create(&path).map(|content| {
                    if matches!(mode, Mode::Write { .. }) {
                        content.bytes.borrow_mut().clear();
                        content.touch();
                    }
                    Stream::open(content, mode == Mode::ReadWrite, true, mode == Mode::Append)
                })
            }
        };
        match result {
            Ok(stream) => Ok(Some(stream)),
            Err(reason) => {
                self.report(&format!("{name}: {reason}"));
                Ok(None)
            }
        }
    }

    /// `$(<file)`
    pub fn copy_file(&mut self, name: &str) -> Status {
        let Some(stream) = self.open(name, Mode::Read)? else { return Ok(1) };
        let mut buffer = [0; 8192];
        loop {
            let length = stream.read(&*self.host, &mut buffer);
            if length == 0 {
                return Ok(0);
            }
            self.print(&buffer[..length])?;
        }
    }

    // Conditions.

    fn condition(&mut self, condition: &Condition) -> Result<bool, Flow> {
        Ok(match condition {
            Condition::Not(inner) => !self.condition(inner)?,
            Condition::And(left, right) => self.condition(left)? && self.condition(right)?,
            Condition::Or(left, right) => self.condition(left)? || self.condition(right)?,
            Condition::Word(word) => !self.expand_text(word)?.is_empty(),
            Condition::Unary(operator, word) => {
                let text = self.expand_text(word)?;
                self.unary_test(operator, &text)?
            }
            Condition::Binary(operator, left, right) => {
                let left = self.expand_text(left)?;
                match operator.as_str() {
                    "=" | "==" => self.expand_pattern(right, true)?.matches(&left),
                    "!=" => !self.expand_pattern(right, true)?.matches(&left),
                    "=~" => {
                        let pattern = self.expand_regex(right)?;
                        self.regex_test(&left, &pattern)?
                    }
                    "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => {
                        let right = self.expand_text(right)?;
                        let (left, right) = (self.arith(&left)?, self.arith(&right)?);
                        compare(operator, left, right)
                    }
                    _ => {
                        let right = self.expand_text(right)?;
                        self.binary_test(operator, &left, &right)
                    }
                }
            }
        })
    }

    fn regex_test(&mut self, text: &str, pattern: &str) -> Result<bool, Flow> {
        let ignore_case = self.state.options.nocasematch;
        let compiled = regex::RegexBuilder::new(&extended_regex(pattern))
            .case_insensitive(ignore_case)
            .dot_matches_new_line(true)
            .build();
        let Ok(compiled) = compiled else {
            return Err(
                self.abort(&format!("{pattern}: this regular expression is not valid or not supported"))
            );
        };
        let groups = compiled.captures(text).map(|captures| {
            let group = |found: Option<regex::Match>| found.map_or("", |m| m.as_str()).to_string();
            captures.iter().map(group).collect::<Vec<_>>()
        });
        let matched = groups.is_some();
        self.set_list("BASH_REMATCH", groups.unwrap_or_default())?;
        Ok(matched)
    }

    pub fn unary_test(&mut self, operator: &str, text: &str) -> Result<bool, Flow> {
        let path = absolute(&self.state.folder, text);
        let found = if text.is_empty() { None } else { self.files.find(&path) };
        let device = path == "/dev/null" || path.starts_with("/dev/fd/") || path.starts_with("/dev/std");
        Ok(match operator {
            "-z" => text.is_empty(),
            "-n" => !text.is_empty(),
            "-a" | "-e" | "-r" => found.is_some() || device,
            "-w" => found.is_some() && self.files.is_writable(&path) || device,
            "-f" => matches!(found, Some(Found::File(_))),
            "-d" => matches!(found, Some(Found::Folder)),
            "-s" => match found {
                Some(Found::File(content)) => !content.bytes.borrow().is_empty(),
                Some(Found::Folder) => true,
                None => false,
            },
            "-x" => match found {
                Some(Found::File(content)) => {
                    let bytes = content.bytes.borrow();
                    bytes.starts_with(b"\0asm") || bytes.starts_with(b"#!")
                }
                Some(Found::Folder) => true,
                None => false,
            },
            "-c" => device,
            "-O" | "-G" | "-N" => found.is_some(),
            "-t" => {
                let stream = text.parse().ok().and_then(|fd: u32| self.state.fds.get(&fd));
                match stream {
                    Some(Stream::Input) => self.host.is_terminal(0),
                    Some(Stream::Output) => self.host.is_terminal(1),
                    Some(Stream::Errors) => self.host.is_terminal(2),
                    _ => false,
                }
            }
            "-v" => match text.strip_suffix(']').and_then(|text| text.split_once('[')) {
                Some((name, "@" | "*")) => !self.elements(&self.resolve(name)).is_empty(),
                Some((name, index)) => {
                    let name = self.resolve(name);
                    let key = self.key(&name, index)?;
                    self.read_place(&Place { name, index: Some(key) }).is_some()
                }
                None => self.text(&self.resolve(text)).is_some(),
            },
            "-R" => self.variable(text).is_some_and(|variable| variable.reference),
            "-o" => {
                let mut options = self.state.options.clone();
                options.set_options().iter().any(|(name, _, on)| *name == text && **on)
            }
            // Links, sockets and special permissions do not exist in a cell.
            _ => false,
        })
    }

    pub fn binary_test(&mut self, operator: &str, left: &str, right: &str) -> bool {
        let find = |path: &str| match self.files.find(&absolute(&self.state.folder, path)) {
            Some(Found::File(content)) => Some(content),
            _ => None,
        };
        match operator {
            "=" | "==" => left == right,
            "!=" => left != right,
            "<" => left < right,
            ">" => left > right,
            "-ef" => {
                matches!((find(left), find(right)), (Some(left), Some(right)) if Rc::ptr_eq(&left, &right))
            }
            _ => {
                let age = |path| find(path).map(|content| content.changed.get());
                if operator == "-nt" { age(left) > age(right) } else { age(left) < age(right) }
            }
        }
    }

    // Checks used by built-in commands.

    pub fn check_name(&mut self, name: &str) -> bool {
        let ok = is_name(name);
        if !ok {
            self.report(&format!("{}: not a valid identifier", quote(name).replace('\'', "`")));
        }
        ok
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Read,
    ReadWrite,
    Write { force: bool },
    Append,
}

pub fn compare(operator: &str, left: i64, right: i64) -> bool {
    match operator {
        "-eq" => left == right,
        "-ne" => left != right,
        "-lt" => left < right,
        "-le" => left <= right,
        "-gt" => left > right,
        _ => left >= right,
    }
}

/// Inside brackets, `[` and signs doubled as `&&` are plain text for Bash
/// but not for the regex library.
fn extended_regex(pattern: &str) -> String {
    let mut out = String::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '\\' {
            out.extend(chars.next());
            continue;
        }
        if c != '[' {
            continue;
        }
        if chars.peek() == Some(&'^') {
            out.extend(chars.next());
        }
        if chars.peek() == Some(&']') {
            chars.next();
            out.push_str("\\]");
        }
        while let Some(c) = chars.next() {
            match c {
                ']' => {
                    out.push(c);
                    break;
                }
                '[' if chars.peek() == Some(&':') => {
                    out.push('[');
                    for c in chars.by_ref() {
                        out.push(c);
                        if c == ']' {
                            break;
                        }
                    }
                }
                '[' | '&' | '~' => out.extend(['\\', c]),
                '\\' => {
                    // Quoted text arrives with a backslash already.
                    out.push('\\');
                    match chars.peek() {
                        Some(c) if c.is_ascii_punctuation() => out.extend(chars.next()),
                        _ => out.push('\\'),
                    }
                }
                _ => out.push(c),
            }
        }
    }
    out
}
