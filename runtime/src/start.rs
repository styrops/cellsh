//! The functions to run other things in the same cell, and to wait. What is
//! started has no more rights than a command that a person types there.
//!
//! - `command_start(line, length, number_at) -> error` runs a command line in
//!   a session of its own. What it writes is read from the number like a file.
//! - `jobs_start(words, length, number_at) -> error` does the same for
//!   `list`, `add WHEN COMMAND` or `drop JOB`, with a line for each word.
//! - `command_status(number, at) -> error` waits for the end and gives the
//!   exit code. Closing the number ends what still runs.
//! - `wait(number, milliseconds) -> bits` waits for a key (1), if the program
//!   asked for each key with `terminal_raw`, or for something to read from the
//!   number of a command, a request or a box (2). The number -1 stands for nothing.

use std::time::{Duration, Instant};

use cellsh_shell::{NotStarted, Start};
use wasmtime::{Caller, Linker};

use crate::files::{Open, has_room, insert};
use crate::{BADF, FAULT, INVALID, IO, SUCCESS, State, memory, range, renew, write_u32};

const NOT_HERE: i32 = 1;
const TOO_MANY: i32 = 2;

const LONGEST_WAIT: u64 = 1000;

/// How much one program may have running at the same time.
const MAX_RUNNING: usize = 4;

fn start(
    caller: &mut Caller<'_, State>,
    (at, length): (u32, u32),
    number_at: u32,
    are_jobs: bool,
) -> Result<(), i32> {
    let memory = memory(caller).ok_or(FAULT)?;
    let data = memory.data(&*caller);
    let text = std::str::from_utf8(&data[range(data, at, length.into()).ok_or(FAULT)?]);
    let text = text.ok().filter(|text| !text.contains('\0')).ok_or(INVALID)?;
    // So nothing is started whose number has no place.
    range(data, number_at, 4).ok_or(FAULT)?;
    let state = caller.data();
    has_room(state)?;
    if state.open.values().filter(|open| matches!(open, Open::Running(_))).count() >= MAX_RUNNING {
        return Err(TOO_MANY);
    }
    let words: Vec<&str> = text.split('\n').collect();
    let what = if are_jobs { Start::Jobs(&words) } else { Start::Command(text) };
    let running = state.io.start(what).map_err(|reason| match reason {
        NotStarted::NotHere => NOT_HERE,
        NotStarted::TooDeep => TOO_MANY,
        NotStarted::Failed => IO,
    })?;
    let number = insert(caller.data_mut(), Open::Running(running))?;
    write_u32(caller, number_at, number).ok_or(FAULT)
}

fn status(caller: &mut Caller<'_, State>, number: u32, at: u32) -> Result<(), i32> {
    let Some(Open::Running(running)) = caller.data_mut().open.get_mut(&number) else { return Err(BADF) };
    let status = running.status();
    write_u32(caller, at, status as u32).ok_or(FAULT)
}

fn wait(caller: &mut Caller<'_, State>, number: u32, milliseconds: u32) -> i32 {
    let longest = Duration::from_millis(u64::from(milliseconds).min(LONGEST_WAIT));
    let state = caller.data_mut();
    let keys = state.raw;
    let mut other = state.open.get_mut(&number);
    let mut is_ready = || match &mut other {
        Some(Open::Answer(answer)) => answer.is_ready(),
        Some(Open::Taken(taken)) => taken.is_ready(),
        Some(Open::Running(running)) => running.is_ready(),
        _ => false,
    };
    let (key, ready) = state.io.wait(longest, keys, &mut is_ready);
    // It used its time to wait, so it may go on for as long.
    renew(caller);
    i32::from(key) | i32::from(ready) << 1
}

/// Waits for as long as this, or until the person ends the program.
pub fn pause(caller: &mut Caller<'_, State>, longest: Duration) {
    if longest.is_zero() {
        return;
    }
    let start = Instant::now();
    while let Some(rest) = longest.checked_sub(start.elapsed()).filter(|rest| !rest.is_zero()) {
        let io = &caller.data().io;
        if io.interrupted() {
            return;
        }
        io.wait(rest.min(Duration::from_millis(LONGEST_WAIT)), false, &mut || false);
    }
    // As with `wait`.
    renew(caller);
}

pub fn link(linker: &mut Linker<State>) -> wasmtime::Result<()> {
    const MODULE: &str = "cellsh";
    for (name, are_jobs) in [("command_start", false), ("jobs_start", true)] {
        linker.func_wrap(
            MODULE,
            name,
            move |mut caller: Caller<'_, State>, at: u32, length: u32, number_at: u32| {
                start(&mut caller, (at, length), number_at, are_jobs).err().unwrap_or(SUCCESS)
            },
        )?;
    }
    linker.func_wrap(MODULE, "command_status", |mut caller: Caller<'_, State>, number: u32, at: u32| {
        status(&mut caller, number, at).err().unwrap_or(SUCCESS)
    })?;
    linker.func_wrap(MODULE, "wait", |mut caller: Caller<'_, State>, number: u32, milliseconds: u32| {
        wait(&mut caller, number, milliseconds)
    })?;
    Ok(())
}
