//! What time it is, and how a program waits for a time. The person can end it
//! meanwhile, and other sessions work in the cell.

use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use wasmtime::{Caller, Linker};

use crate::start::pause;
use crate::{FAULT, INVALID, NOT_SUPPORTED, SUCCESS, State, WASI, memory, range, write, write_u32};

/// The time of day, and the time since some moment, which never goes back.
const REAL: u32 = 0;
const MONOTONIC: u32 = 1;

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The size of what a program waits for, and of what it is told, as WASI has it.
const ASKED: usize = 48;
const TOLD: u32 = 32;
const MAX_ASKED: u32 = 100;
const IS_CLOCK: u8 = 0;
const IS_MOMENT: u8 = 1;

fn time(clock: u32) -> Option<Duration> {
    match clock {
        REAL => Some(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()),
        MONOTONIC => Some(START.elapsed()),
        _ => None,
    }
}

/// Waits for the first of some times. A program waits for other things with
/// `wait`, so nothing else can be asked for here.
fn poll(
    caller: &mut Caller<'_, State>,
    asked_at: u32,
    told_at: u32,
    count: u32,
    count_at: u32,
) -> Result<(), i32> {
    if count == 0 || count > MAX_ASKED {
        return Err(INVALID);
    }
    let mut times = Vec::new();
    {
        let memory = memory(caller).ok_or(FAULT)?;
        let data = memory.data(&*caller);
        let asked = &data[range(data, asked_at, u64::from(count) * ASKED as u64).ok_or(FAULT)?];
        range(data, told_at, u64::from(count) * u64::from(TOLD)).ok_or(FAULT)?;
        for asked in asked.as_chunks::<ASKED>().0 {
            if asked[8] != IS_CLOCK {
                return Err(NOT_SUPPORTED);
            }
            let number = |at: usize| u64::from_le_bytes(std::array::from_fn(|byte| asked[at + byte]));
            let now = time(number(16) as u32).ok_or(INVALID)?;
            let given = Duration::from_nanos(number(24));
            let longest = if asked[40] & IS_MOMENT != 0 { given.saturating_sub(now) } else { given };
            times.push((number(0), longest));
        }
    }
    let shortest = times.iter().map(|(_, longest)| *longest).min().unwrap_or_default();
    pause(caller, shortest);
    let mut told = 0;
    for (name, _) in times.iter().filter(|(_, longest)| *longest <= shortest) {
        let mut event = [0; TOLD as usize];
        event[..8].copy_from_slice(&name.to_le_bytes());
        write(caller, told_at + told * TOLD, &event).ok_or(FAULT)?;
        told += 1;
    }
    write_u32(caller, count_at, told).ok_or(FAULT)
}

pub fn link(linker: &mut Linker<State>) -> wasmtime::Result<()> {
    linker.func_wrap(
        WASI,
        "clock_time_get",
        |mut caller: Caller<'_, State>, clock: u32, _: u64, at: u32| {
            let Some(time) = time(clock) else { return INVALID };
            // Enough for some hundred years.
            let nanoseconds = time.as_nanos() as u64;
            if write(&mut caller, at, &nanoseconds.to_le_bytes()).is_some() { SUCCESS } else { FAULT }
        },
    )?;
    linker.func_wrap(WASI, "clock_res_get", |mut caller: Caller<'_, State>, clock: u32, at: u32| {
        if time(clock).is_none() {
            return INVALID;
        }
        if write(&mut caller, at, &1u64.to_le_bytes()).is_some() { SUCCESS } else { FAULT }
    })?;
    // There are no other threads.
    linker.func_wrap(WASI, "sched_yield", || SUCCESS)?;
    linker.func_wrap(
        WASI,
        "poll_oneoff",
        |mut caller: Caller<'_, State>, asked: u32, told: u32, count: u32, at: u32| {
            poll(&mut caller, asked, told, count, at).err().unwrap_or(SUCCESS)
        },
    )?;
    Ok(())
}
