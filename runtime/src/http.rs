//! The functions for requests to the world outside. They are all a program
//! has: there are no connections. What is sent, and whether, is decided
//! outside of the program.
//!
//! - `http_send(head, head_length, body, body_length, number_at) -> error`
//!   sends a request, and does not wait for the answer. The head is text: a
//!   line with the method and the address, then a line for each header. The
//!   body of the answer is read from the number like a file.
//! - `http_head(number, at, size, length_at) -> error` waits for the answer
//!   and writes its status and headers, a line for each. If `size` is too small it
//!   writes only the length.

use cellsh_shell::NoAnswer;
use wasmtime::{Caller, Linker};

use crate::files::{Open, has_room, insert};
use crate::{BADF, FAULT, MAX_INSTRUCTIONS, SUCCESS, State, memory, range, write, write_u32};

pub const STOPPED: i32 = 1;
const SILENT: i32 = 2;
pub const UNCLEAR: i32 = 3;

fn send(
    caller: &mut Caller<'_, State>,
    head: (u32, u32),
    body: (u32, u32),
    number_at: u32,
) -> Result<(), i32> {
    let memory = memory(caller).ok_or(FAULT)?;
    let data = memory.data(&*caller);
    let bytes = |(start, length): (u32, u32)| Some(&data[range(data, start, length.into())?]);
    let head = std::str::from_utf8(bytes(head).ok_or(FAULT)?).map_err(|_| UNCLEAR)?;
    let body = bytes(body).ok_or(FAULT)?;
    // So nothing is sent whose answer has no place.
    range(data, number_at, 4).ok_or(FAULT)?;
    has_room(caller.data())?;
    let answer = caller.data().io.send(head, body).map_err(|reason| match reason {
        NoAnswer::Stopped => STOPPED,
        NoAnswer::Unclear => UNCLEAR,
    })?;
    let number = insert(caller.data_mut(), Open::Answer(answer))?;
    write_u32(caller, number_at, number).ok_or(FAULT)
}

fn head(caller: &mut Caller<'_, State>, fd: u32, at: u32, size: u32, length_at: u32) -> Result<(), i32> {
    let head = match caller.data_mut().open.get_mut(&fd) {
        Some(Open::Answer(answer)) => answer.head(),
        Some(Open::Taken(taken)) => taken.head(),
        _ => return Err(BADF),
    };
    let head = head.ok_or(SILENT)?.to_string();
    // It used its time to wait, so it may go on for as long.
    let _ = caller.set_fuel(MAX_INSTRUCTIONS);
    if head.len() <= size as usize {
        write(caller, at, head.as_bytes()).ok_or(FAULT)?;
    }
    write_u32(caller, length_at, head.len() as u32).ok_or(FAULT)
}

pub fn link(linker: &mut Linker<State>) -> wasmtime::Result<()> {
    const MODULE: &str = "cellsh";
    linker.func_wrap(
        MODULE,
        "http_send",
        |mut caller: Caller<'_, State>, head: u32, head_length: u32, body: u32, body_length: u32, at: u32| {
            send(&mut caller, (head, head_length), (body, body_length), at).err().unwrap_or(SUCCESS)
        },
    )?;
    linker.func_wrap(
        MODULE,
        "http_head",
        |mut caller: Caller<'_, State>, fd: u32, at: u32, size: u32, length_at: u32| {
            head(&mut caller, fd, at, size, length_at).err().unwrap_or(SUCCESS)
        },
    )?;
    Ok(())
}
