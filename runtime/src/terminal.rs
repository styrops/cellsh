//! The functions for programs that fill the screen, such as an editor. WASI
//! has none, so these are in a module of their own, `cellsh`:
//!
//! - `terminal_size(at) -> error` writes columns and rows as two u16.
//! - `terminal_raw(on) -> error` gives the program each key at once.
//! - `terminal_wait(milliseconds) -> 0 or 1` waits for a key.

use std::time::Duration;

use wasmtime::{Caller, Linker};

use crate::{FAULT, SUCCESS, State, write};

const NOT_A_TERMINAL: i32 = 59;
const LONGEST_WAIT: u64 = 1000;

/// Leaves the second screen, shows the cursor and forgets the colours.
const RESET: &[u8] = b"\x1b[?2026l\x1b[?2004l\x1b[?1049l\x1b[?25h\x1b[0 q\x1b[0m";

pub fn link(linker: &mut Linker<State>) -> wasmtime::Result<()> {
    const MODULE: &str = "cellsh";
    linker.func_wrap(MODULE, "terminal_size", |mut caller: Caller<'_, State>, at: u32| {
        let Some((columns, rows)) = caller.data().io.terminal().map(|terminal| terminal.size()) else {
            return NOT_A_TERMINAL;
        };
        let ([a, b], [c, d]) = (columns.to_le_bytes(), rows.to_le_bytes());
        if write(&mut caller, at, &[a, b, c, d]).is_some() { SUCCESS } else { FAULT }
    })?;
    linker.func_wrap(MODULE, "terminal_raw", |mut caller: Caller<'_, State>, on: u32| {
        let on = on != 0;
        if !caller.data().io.terminal().is_some_and(|terminal| terminal.set_raw(on)) {
            return NOT_A_TERMINAL;
        }
        caller.data_mut().raw = on;
        SUCCESS
    })?;
    linker.func_wrap(MODULE, "terminal_wait", |caller: Caller<'_, State>, milliseconds: u32| {
        let longest = Duration::from_millis(u64::from(milliseconds).min(LONGEST_WAIT));
        i32::from(caller.data().io.terminal().is_some_and(|terminal| terminal.wait(longest)))
    })?;
    Ok(())
}

/// Brings the terminal back if the program ended without doing it.
pub fn restore(state: &mut State) {
    if std::mem::take(&mut state.raw) {
        // Nothing more can be done if the terminal is gone.
        let _ = state.io.write(1, RESET);
        let _ = state.io.terminal().is_some_and(|terminal| terminal.set_raw(false));
    }
}
