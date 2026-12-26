//! The functions for what other cells ask of this one. Which boxes there are,
//! and for which program, is in the rules.
//!
//! - `box_tell(name, name_length, value, value_length) -> error` keeps a value in
//!   JSON, which other cells get when they ask.
//! - `box_take(name, name_length, number_at) -> error` waits for the next thing
//!   in a box. `http_head` gives the name of the cell that sent it, and in a
//!   second line `again` if somebody had it before and did not answer. The content is
//!   read from the number like a file.
//! - `box_answer(number, status, body, body_length) -> error` tells how it went.
//!   Closing the number without it says that this is not known.

use cellsh_shell::NoAnswer;
use wasmtime::{Caller, Linker};

use crate::files::{Open, has_room, insert};
use crate::http::{STOPPED, UNCLEAR};
use crate::{BADF, FAULT, IO, SUCCESS, State, memory, range, write_u32};

type Text = (u32, u32);

fn reason(reason: NoAnswer) -> i32 {
    match reason {
        NoAnswer::Stopped => STOPPED,
        NoAnswer::Unclear => UNCLEAR,
    }
}

/// Copies something out of the memory of the program.
fn bytes(caller: &mut Caller<'_, State>, (at, length): Text) -> Result<Vec<u8>, i32> {
    let memory = memory(caller).ok_or(FAULT)?;
    let data = memory.data(&*caller);
    Ok(data[range(data, at, length.into()).ok_or(FAULT)?].to_vec())
}

fn name(caller: &mut Caller<'_, State>, at: Text) -> Result<String, i32> {
    String::from_utf8(bytes(caller, at)?).map_err(|_| UNCLEAR)
}

fn tell(caller: &mut Caller<'_, State>, place: Text, value: Text) -> Result<(), i32> {
    let (place, value) = (name(caller, place)?, bytes(caller, value)?);
    caller.data().io.tell(&place, &value).map_err(reason)
}

fn take(caller: &mut Caller<'_, State>, place: Text, number_at: u32) -> Result<(), i32> {
    let place = name(caller, place)?;
    // So nothing is taken whose number has no place.
    bytes(caller, (number_at, 4))?;
    has_room(caller.data())?;
    let taken = caller.data().io.take(&place).map_err(reason)?;
    let number = insert(caller.data_mut(), Open::Taken(taken))?;
    write_u32(caller, number_at, number).ok_or(FAULT)
}

fn answer(caller: &mut Caller<'_, State>, number: u32, status: u32, body: Text) -> Result<(), i32> {
    let body = bytes(caller, body)?;
    let Some(Open::Taken(taken)) = caller.data_mut().open.get_mut(&number) else { return Err(BADF) };
    let status = u16::try_from(status).map_err(|_| UNCLEAR)?;
    if taken.answer(status, &body) { Ok(()) } else { Err(IO) }
}

pub fn link(linker: &mut Linker<State>) -> wasmtime::Result<()> {
    const MODULE: &str = "cellsh";
    linker.func_wrap(
        MODULE,
        "box_tell",
        |mut caller: Caller<'_, State>, name: u32, name_length: u32, value: u32, length: u32| {
            tell(&mut caller, (name, name_length), (value, length)).err().unwrap_or(SUCCESS)
        },
    )?;
    linker.func_wrap(
        MODULE,
        "box_take",
        |mut caller: Caller<'_, State>, name: u32, length: u32, number_at: u32| {
            take(&mut caller, (name, length), number_at).err().unwrap_or(SUCCESS)
        },
    )?;
    linker.func_wrap(
        MODULE,
        "box_answer",
        |mut caller: Caller<'_, State>, number: u32, status: u32, body: u32, length: u32| {
            answer(&mut caller, number, status, (body, length)).err().unwrap_or(SUCCESS)
        },
    )?;
    Ok(())
}
