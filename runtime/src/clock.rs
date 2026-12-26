//! What time it is. Programs cannot wait for a time, since nothing would end
//! them meanwhile.

use std::sync::LazyLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use wasmtime::{Caller, Linker};

use crate::{FAULT, INVALID, NOT_SUPPORTED, SUCCESS, State, WASI, write};

/// The time of day, and the time since some moment, which never goes back.
const REAL: u32 = 0;
const MONOTONIC: u32 = 1;

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

pub fn link(linker: &mut Linker<State>) -> wasmtime::Result<()> {
    linker.func_wrap(
        WASI,
        "clock_time_get",
        |mut caller: Caller<'_, State>, clock: u32, _: u64, at: u32| {
            let time = match clock {
                REAL => SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default(),
                MONOTONIC => START.elapsed(),
                _ => return INVALID,
            };
            // Enough for some hundred years.
            let nanoseconds = time.as_nanos() as u64;
            if write(&mut caller, at, &nanoseconds.to_le_bytes()).is_some() { SUCCESS } else { FAULT }
        },
    )?;
    // There are no other threads.
    linker.func_wrap(WASI, "sched_yield", || SUCCESS)?;
    linker.func_wrap(WASI, "poll_oneoff", |_: u32, _: u32, _: u32, _: u32| NOT_SUPPORTED)?;
    Ok(())
}
