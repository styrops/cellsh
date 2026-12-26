//! What a program can do in a cell besides reading and writing files: send
//! requests, answer other cells, run commands, plan jobs, and wait for several
//! things at once.
//! Only cellsh has these functions. Elsewhere all of them fail.

pub mod command;
pub mod http;
pub mod mailbox;

use std::os::fd::{AsFd, AsRawFd};
use std::time::Duration;

#[cfg(target_arch = "wasm32")]
mod cell {
    #[link(wasm_import_module = "cellsh")]
    unsafe extern "C" {
        pub fn http_send(
            head: *const u8,
            head_length: usize,
            body: *const u8,
            body_length: usize,
            number: *mut u32,
        ) -> i32;
        pub fn http_head(number: i32, at: *mut u8, size: usize, length: *mut u32) -> i32;
        pub fn command_start(line: *const u8, length: usize, number: *mut u32) -> i32;
        pub fn jobs_start(words: *const u8, length: usize, number: *mut u32) -> i32;
        pub fn command_status(number: i32, at: *mut i32) -> i32;
        pub fn wait(number: i32, milliseconds: u32) -> i32;
        pub fn box_tell(name: *const u8, name_length: usize, value: *const u8, length: usize) -> i32;
        pub fn box_take(name: *const u8, length: usize, number: *mut u32) -> i32;
        pub fn box_answer(number: i32, status: u32, body: *const u8, length: usize) -> i32;
    }
}

/// Outside of a cell nothing can be done.
#[cfg(not(target_arch = "wasm32"))]
mod cell {
    const NOT_HERE: i32 = 1;

    pub unsafe extern "C" fn http_send(_: *const u8, _: usize, _: *const u8, _: usize, _: *mut u32) -> i32 {
        NOT_HERE
    }
    pub unsafe extern "C" fn http_head(_: i32, _: *mut u8, _: usize, _: *mut u32) -> i32 {
        NOT_HERE
    }
    pub unsafe extern "C" fn command_start(_: *const u8, _: usize, _: *mut u32) -> i32 {
        NOT_HERE
    }
    pub unsafe extern "C" fn jobs_start(_: *const u8, _: usize, _: *mut u32) -> i32 {
        NOT_HERE
    }
    pub unsafe extern "C" fn command_status(_: i32, _: *mut i32) -> i32 {
        NOT_HERE
    }
    pub unsafe extern "C" fn wait(_: i32, _: u32) -> i32 {
        0
    }
    pub unsafe extern "C" fn box_tell(_: *const u8, _: usize, _: *const u8, _: usize) -> i32 {
        NOT_HERE
    }
    pub unsafe extern "C" fn box_take(_: *const u8, _: usize, _: *mut u32) -> i32 {
        NOT_HERE
    }
    pub unsafe extern "C" fn box_answer(_: i32, _: u32, _: *const u8, _: usize) -> i32 {
        NOT_HERE
    }
}

/// What there is after a [`wait`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ready {
    /// A key was pressed. Only in a program that asked for each key at once.
    pub key: bool,
    /// The other thing has something to read, or has ended.
    pub other: bool,
}

/// Waits for a key, if the program asked for each key at once, or for something new from an answer or a command, but no
/// longer than a second. Other sessions work in the cell meanwhile.
pub fn wait(other: Option<&dyn AsFd>, longest: Duration) -> Ready {
    let number = other.map_or(-1, |other| other.as_fd().as_raw_fd());
    let milliseconds = u32::try_from(longest.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: the function touches no memory.
    let ready = unsafe { cell::wait(number, milliseconds) };
    Ready { key: ready & 1 != 0, other: ready & 2 != 0 }
}
