//! Runs WebAssembly programs, sealed off from everything but their arguments,
//! their exported variables, their three standard streams and the files of
//! their cell.
//!
//! The functions defined in [`linker`], [`clock`], [`files`], [`http`],
//! [`start`] and [`terminal`] are all a program can reach. A program that asks for anything else does not
//! start.

mod clock;
mod compiled;
mod files;
mod http;
mod mailbox;
mod start;
mod terminal;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;

use cellsh_shell::Io;
pub use compiled::Compiled;
use wasmtime::{
    Caller, Config, Engine, Extern, InstancePre, Linker, Memory, Store, StoreLimits, StoreLimitsBuilder,
    Trap, UnknownImportError, UpdateDeadline,
};

/// About half a minute.
const MAX_INSTRUCTIONS: u64 = 600_000_000_000;
const MAX_MEMORY: usize = 64 * 1024 * 1024;
const MAX_MODULES: usize = 100;

const WASI: &str = "wasi_snapshot_preview1";

// Error numbers from the WASI preview 1 specification.
const SUCCESS: i32 = 0;
const BADF: i32 = 8;
const FAULT: i32 = 21;
const INVALID: i32 = 28;
const IO: i32 = 29;
const NOT_SUPPORTED: i32 = 58;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The file is not a WebAssembly program.
    NotAProgram,
    /// The program asks for something the runtime does not offer.
    NotAllowed(String),
    TooManyInstructions,
    Interrupted,
    Crashed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotAProgram => write!(f, "not a valid WebAssembly program"),
            Error::NotAllowed(what) => write!(f, "asks for {what}, which is not allowed"),
            Error::TooManyInstructions => write!(f, "stopped: ran for too long"),
            Error::Interrupted => write!(f, "interrupted"),
            Error::Crashed(why) => write!(f, "crashed: {why}"),
        }
    }
}

impl std::error::Error for Error {}

struct State {
    args: Vec<Vec<u8>>,
    environment: Vec<Vec<u8>>,
    io: Box<dyn Io>,
    open: BTreeMap<u32, files::Open>,
    limits: StoreLimits,
    /// Whether the program gets each key at once.
    raw: bool,
    /// How much it may do without waiting for something.
    instructions: u64,
}

/// Lets a program that waited go on for as long as a new one.
fn renew(caller: &mut Caller<'_, State>) {
    let instructions = caller.data().instructions;
    // This only fails if nothing is counted.
    let _ = caller.set_fuel(instructions);
}

/// Ends the program from inside a host call.
#[derive(Debug)]
struct Exit(i32);

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "exit {}", self.0)
    }
}

impl std::error::Error for Exit {}

pub struct Runtime {
    engine: Engine,
    linker: Linker<State>,
    compiled: Compiled,
    /// Programs that are ready to run.
    modules: RefCell<HashMap<Vec<u8>, InstancePre<State>>>,
    instructions: u64,
}

impl Runtime {
    pub fn new(compiled: Compiled) -> Result<Self, Error> {
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config).map_err(crashed)?;
        let linker = linker(&engine).map_err(crashed)?;
        Ok(Runtime { engine, linker, compiled, modules: RefCell::default(), instructions: MAX_INSTRUCTIONS })
    }

    /// Stops programs earlier.
    pub fn with_limit(self, instructions: u64) -> Self {
        Runtime { instructions, ..self }
    }

    /// Makes the program that is running ask whether it is interrupted, when
    /// called from any thread.
    pub fn waker(&self) -> impl Fn() + Send + 'static {
        let engine = self.engine.clone();
        move || engine.increment_epoch()
    }

    /// Compiles a program if that was not done before, without running it.
    pub fn compile(&self, program: &[u8]) -> Result<(), Error> {
        self.prepare(program).map(|_| ())
    }

    fn prepare(&self, program: &[u8]) -> Result<InstancePre<State>, Error> {
        if let Some(ready) = self.modules.borrow().get(program) {
            return Ok(ready.clone());
        }
        let module = self.compiled.module(&self.engine, program).map_err(|_| Error::NotAProgram)?;
        let ready = self.linker.instantiate_pre(&module).map_err(|error| {
            Error::NotAllowed(match error.downcast_ref::<UnknownImportError>() {
                Some(import) => format!("{}.{}", import.module(), import.name()),
                None => error.root_cause().to_string(),
            })
        })?;
        let mut modules = self.modules.borrow_mut();
        if modules.len() >= MAX_MODULES {
            modules.clear();
        }
        modules.insert(program.to_vec(), ready.clone());
        Ok(ready)
    }

    /// Runs a program and returns its exit code. The first argument is its
    /// own name.
    pub fn run(
        &self,
        program: &[u8],
        args: &[String],
        environment: &[(String, String)],
        io: Box<dyn Io>,
    ) -> Result<i32, Error> {
        let ready = self.prepare(program)?;
        let state = State {
            args: args.iter().map(|arg| arg.as_bytes().to_vec()).collect(),
            environment: environment
                .iter()
                .map(|(name, value)| format!("{name}={value}").into_bytes())
                .collect(),
            io,
            open: files::opened(),
            raw: false,
            instructions: self.instructions,
            limits: StoreLimitsBuilder::new().memory_size(MAX_MEMORY).table_elements(100_000).build(),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback(|store| {
            if store.data().io.interrupted() {
                return Err(Trap::Interrupt.into());
            }
            Ok(UpdateDeadline::Continue(1))
        });
        store.set_fuel(self.instructions).map_err(crashed)?;

        let result = ready
            .instantiate(&mut store)
            .and_then(|instance| instance.get_typed_func::<(), ()>(&mut store, "_start"))
            .and_then(|start| start.call(&mut store, ()));
        terminal::restore(store.data_mut());
        match result {
            Ok(()) => Ok(0),
            Err(error) => match (error.downcast_ref::<Exit>(), error.downcast_ref::<Trap>()) {
                (Some(Exit(code)), _) => Ok(*code),
                (_, Some(Trap::Interrupt)) => Err(Error::Interrupted),
                (_, Some(Trap::OutOfFuel)) => Err(Error::TooManyInstructions),
                _ => Err(crashed(error)),
            },
        }
    }
}

fn crashed(error: wasmtime::Error) -> Error {
    Error::Crashed(error.root_cause().to_string())
}

fn linker(engine: &Engine) -> wasmtime::Result<Linker<State>> {
    let mut linker = Linker::new(engine);
    linker.func_wrap(WASI, "args_sizes_get", |mut caller: Caller<'_, State>, count: u32, size: u32| {
        let texts = caller.data().args.clone();
        text_sizes(&mut caller, &texts, count, size)
    })?;
    linker.func_wrap(WASI, "args_get", |mut caller: Caller<'_, State>, pointers: u32, text: u32| {
        let texts = caller.data().args.clone();
        write_texts(&mut caller, texts, pointers, text)
    })?;
    linker.func_wrap(WASI, "environ_sizes_get", |mut caller: Caller<'_, State>, count: u32, size: u32| {
        let texts = caller.data().environment.clone();
        text_sizes(&mut caller, &texts, count, size)
    })?;
    linker.func_wrap(WASI, "environ_get", |mut caller: Caller<'_, State>, pointers: u32, text: u32| {
        let texts = caller.data().environment.clone();
        write_texts(&mut caller, texts, pointers, text)
    })?;
    linker.func_wrap(WASI, "random_get", random)?;
    clock::link(&mut linker)?;
    files::link(&mut linker)?;
    http::link(&mut linker)?;
    mailbox::link(&mut linker)?;
    start::link(&mut linker)?;
    terminal::link(&mut linker)?;
    linker.func_wrap(WASI, "proc_exit", |code: i32| -> wasmtime::Result<()> {
        Err(wasmtime::Error::new(Exit(code)))
    })?;
    Ok(linker)
}

fn random(mut caller: Caller<'_, State>, at: u32, length: u32) -> i32 {
    let Some(memory) = memory(&mut caller) else { return FAULT };
    let (data, state) = memory.data_and_store_mut(&mut caller);
    let Some(range) = range(data, at, length.into()) else { return FAULT };
    for part in data[range].chunks_mut(4) {
        part.copy_from_slice(&state.io.random().to_le_bytes()[..part.len()]);
    }
    SUCCESS
}

fn text_sizes(caller: &mut Caller<'_, State>, texts: &[Vec<u8>], count_at: u32, size_at: u32) -> i32 {
    let size: usize = texts.iter().map(|text| text.len() + 1).sum();
    let written = write_u32(caller, count_at, texts.len() as u32)
        .and_then(|()| write_u32(caller, size_at, size as u32));
    if written.is_some() { SUCCESS } else { FAULT }
}

fn write_texts(
    caller: &mut Caller<'_, State>,
    texts: Vec<Vec<u8>>,
    mut pointers_at: u32,
    mut text_at: u32,
) -> i32 {
    for mut text in texts {
        text.push(0);
        let written = write_u32(caller, pointers_at, text_at).and_then(|()| write(caller, text_at, &text));
        if written.is_none() {
            return FAULT;
        }
        // Every write is checked, so a wrapped address does no harm.
        pointers_at = pointers_at.wrapping_add(4);
        text_at = text_at.wrapping_add(text.len() as u32);
    }
    SUCCESS
}

/// Uses the first buffer that is not empty. The program calls again for more.
fn first_buffer(memory: &[u8], buffers: u32, count: u32) -> Option<(usize, usize)> {
    let table = range(memory, buffers, u64::from(count) * 8)?;
    let (start, length) = memory[table]
        .as_chunks::<8>()
        .0
        .iter()
        .map(|[a, b, c, d, rest @ ..]| (u32::from_le_bytes([*a, *b, *c, *d]), u32::from_le_bytes(*rest)))
        .find(|(_, length)| *length > 0)
        .unwrap_or((0, 0));
    let range = range(memory, start, u64::from(length))?;
    Some((range.start, range.end))
}

fn memory(caller: &mut Caller<'_, State>) -> Option<Memory> {
    caller.get_export("memory").and_then(Extern::into_memory)
}

/// The place of a buffer, if all of it lies inside the memory.
fn range(memory: &[u8], start: u32, length: u64) -> Option<std::ops::Range<usize>> {
    let end = u64::from(start) + length;
    (end <= memory.len() as u64).then_some(start as usize..end as usize)
}

fn write(caller: &mut Caller<'_, State>, at: u32, bytes: &[u8]) -> Option<()> {
    memory(caller)?.write(caller, at as usize, bytes).ok()
}

fn write_u32(caller: &mut Caller<'_, State>, at: u32, value: u32) -> Option<()> {
    write(caller, at, &value.to_le_bytes())
}
