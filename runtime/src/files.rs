//! The WASI functions for files. A program sees the files of its cell, with
//! the root folder already open as number 3.

use std::collections::BTreeMap;

use cellsh_shell::files::{self, Content, Files, Found, absolute};
use cellsh_shell::{Answer, OpenFile, Running, Taken};
use wasmtime::{Caller, Linker};

use crate::{
    BADF, FAULT, INVALID, IO, NOT_SUPPORTED, SUCCESS, State, WASI, first_buffer, memory, range, renew, write,
};

/// The number of the root folder.
const ROOT: u32 = 3;
const MAX_OPEN: usize = 100;

const BUSY: i32 = 10;
const EXISTS: i32 = 20;
const TOO_LARGE: i32 = 22;
const IS_A_FOLDER: i32 = 31;
const TOO_MANY_OPEN: i32 = 33;
const NOT_FOUND: i32 = 44;
const NOT_A_FOLDER: i32 = 54;
const NOT_EMPTY: i32 = 55;
const READ_ONLY: i32 = 69;

const DEVICE: u8 = 2;
const STREAM: u8 = 6;
const FOLDER: u8 = 3;
const FILE: u8 = 4;

const CREATE: u32 = 1;
const ONLY_FOLDER: u32 = 2;
const ONLY_NEW: u32 = 4;
const EMPTY: u32 = 8;
const APPEND: u32 = 1;
const RIGHT_TO_SEEK: u64 = 1 << 2;
const RIGHT_TO_TELL: u64 = 1 << 5;
const RIGHT_TO_READ: u64 = 1 << 1;
const RIGHT_TO_WRITE: u64 = 1 << 6;

pub enum Open {
    File(OpenFile),
    Folder {
        path: String,
        /// The names in it when the program started to read them.
        names: Vec<String>,
    },
    /// The answer to a request.
    Answer(Box<dyn Answer>),
    /// Something from another cell.
    Taken(Box<dyn Taken>),
    /// Something else in the cell that the program started.
    Running(Box<dyn Running>),
}

pub fn opened() -> BTreeMap<u32, Open> {
    BTreeMap::from([(ROOT, Open::Folder { path: "/".to_string(), names: Vec::new() })])
}

fn number(reason: &str) -> i32 {
    match reason {
        files::NOT_FOUND => NOT_FOUND,
        files::NOT_A_FOLDER => NOT_A_FOLDER,
        files::IS_A_FOLDER => IS_A_FOLDER,
        files::EXISTS => EXISTS,
        files::NOT_EMPTY => NOT_EMPTY,
        files::READ_ONLY => READ_ONLY,
        files::BUSY => BUSY,
        files::TOO_LARGE => TOO_LARGE,
        _ => IO,
    }
}

type Outcome = Result<(), i32>;
type Program<'a> = Caller<'a, State>;

fn code(outcome: Outcome) -> i32 {
    outcome.err().unwrap_or(SUCCESS)
}

/// The path a program gave, seen from an open folder.
fn path(caller: &mut Program, fd: u32, start: u32, length: u32) -> Result<String, i32> {
    let memory = memory(caller).ok_or(FAULT)?;
    let data = memory.data(&*caller);
    let bytes = &data[range(data, start, length.into()).ok_or(FAULT)?];
    let name = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    if name.is_empty() {
        return Err(NOT_FOUND);
    }
    match caller.data().open.get(&fd) {
        // An absolute path would mean the same, so it cannot lead out.
        Some(Open::Folder { path, .. }) => Ok(absolute(path, name)),
        Some(_) => Err(NOT_A_FOLDER),
        None => Err(BADF),
    }
}

fn put(caller: &mut Program, at: u32, bytes: &[u8]) -> Outcome {
    write(caller, at, bytes).ok_or(FAULT)
}

/// Type, size and age. There are no dates: the age is a count of the changes
/// in the cell, which still tells what is newer.
fn describe(kind: u8, content: Option<&Content>) -> [u8; 64] {
    let mut stat = [0; 64];
    let (size, changed) =
        content.map_or((0, 0), |file| (file.bytes.borrow().len() as u64, file.changed.get()));
    stat[16] = kind;
    stat[24] = 1;
    stat[32..40].copy_from_slice(&size.to_le_bytes());
    for at in [40, 48, 56] {
        stat[at..at + 8].copy_from_slice(&changed.to_le_bytes());
    }
    stat
}

pub fn has_room(state: &State) -> Outcome {
    if state.open.len() < MAX_OPEN { Ok(()) } else { Err(TOO_MANY_OPEN) }
}

/// Gives what was opened the lowest number that is free.
pub fn insert(state: &mut State, entry: Open) -> Result<u32, i32> {
    has_room(state)?;
    let number = (ROOT + 1..).find(|number| !state.open.contains_key(number)).ok_or(TOO_MANY_OPEN)?;
    state.open.insert(number, entry);
    Ok(number)
}

fn is_standard(fd: u32) -> bool {
    fd < ROOT
}

fn read(caller: &mut Program, fd: u32, buffers: u32, count: u32, read_at: u32) -> Outcome {
    let memory = memory(caller).ok_or(FAULT)?;
    let (data, state) = memory.data_and_store_mut(&mut *caller);
    let (start, end) = first_buffer(data, buffers, count).ok_or(FAULT)?;
    let buffer = &mut data[start..end];
    let is_raw = fd == 0 && state.raw;
    if matches!(state.open.get(&fd), Some(Open::File(_))) {
        // Takes in what other sessions did.
        state.io.files();
    }
    let length = match state.open.get_mut(&fd) {
        _ if fd == 0 => state.io.read(buffer),
        Some(Open::File(file)) if file.readable => file.read(buffer),
        Some(Open::Answer(answer)) => answer.read(buffer).ok_or(IO)?,
        Some(Open::Taken(taken)) => taken.read(buffer).ok_or(IO)?,
        Some(Open::Running(running)) => running.read(buffer),
        Some(Open::Folder { .. }) => return Err(IS_A_FOLDER),
        _ => return Err(BADF),
    };
    if is_raw && length > 0 {
        // A person is there, so the program may go on for as long.
        renew(caller);
    }
    put(caller, read_at, &(length as u32).to_le_bytes())
}

fn write_to(caller: &mut Program, fd: u32, buffers: u32, count: u32, written_at: u32) -> Outcome {
    let memory = memory(caller).ok_or(FAULT)?;
    let (data, state) = memory.data_and_store_mut(&mut *caller);
    let (start, end) = first_buffer(data, buffers, count).ok_or(FAULT)?;
    let bytes = &data[start..end];
    if matches!(state.open.get(&fd), Some(Open::File(_))) {
        state.io.files();
    }
    match state.open.get(&fd) {
        _ if fd == 1 || fd == 2 => {
            if !state.io.write(fd, bytes) {
                return Err(IO);
            }
        }
        Some(Open::File(file)) if file.writable => file.write(bytes).map_err(number)?,
        _ => return Err(BADF),
    }
    put(caller, written_at, &((end - start) as u32).to_le_bytes())
}

#[allow(clippy::too_many_arguments)]
fn open(
    caller: &mut Program,
    fd: u32,
    start: u32,
    length: u32,
    how: u32,
    rights: u64,
    flags: u32,
    opened_at: u32,
) -> Outcome {
    let path = path(caller, fd, start, length)?;
    let files: Files = caller.data().io.files().clone();
    has_room(caller.data())?;
    let found = files.find(&path);
    let writable = rights & RIGHT_TO_WRITE != 0;
    let entry = match found {
        Some(_) if how & CREATE != 0 && how & ONLY_NEW != 0 => return Err(EXISTS),
        Some(Found::Folder) if writable || how & (CREATE | EMPTY) != 0 => return Err(IS_A_FOLDER),
        Some(Found::Folder) => {
            let names = files.list(&path).unwrap_or_default();
            Open::Folder { path, names }
        }
        Some(Found::File(_)) if how & ONLY_FOLDER != 0 => return Err(NOT_A_FOLDER),
        None if how & CREATE == 0 => return Err(NOT_FOUND),
        found => {
            let content = match found {
                Some(Found::File(content)) if !writable && how & EMPTY == 0 => content,
                _ => files.create(&path).map_err(number)?,
            };
            if how & EMPTY != 0 {
                content.bytes.borrow_mut().clear();
                content.touch();
            }
            let readable = rights & RIGHT_TO_READ != 0;
            Open::File(OpenFile::new(content, readable, writable, flags & APPEND != 0))
        }
    };
    let number = insert(caller.data_mut(), entry)?;
    put(caller, opened_at, &number.to_le_bytes())
}

fn seek(caller: &mut Program, fd: u32, offset: i64, from: u32, position_at: u32) -> Outcome {
    let Some(Open::File(file)) = caller.data().open.get(&fd) else { return Err(BADF) };
    let base = match from {
        0 => 0,
        1 => file.position.get(),
        2 => file.content.bytes.borrow().len(),
        _ => return Err(INVALID),
    };
    let position = (base as i64).checked_add(offset).filter(|position| (0..=1 << 40).contains(position));
    let position = position.ok_or(INVALID)?;
    file.position.set(position as usize);
    put(caller, position_at, &position.to_le_bytes())
}

/// Fills a buffer with entries. A cut-off entry at the end tells the program
/// to ask again from there.
fn list(caller: &mut Program, fd: u32, at: u32, size: u32, first: u64, used_at: u32) -> Outcome {
    let files = caller.data().io.files().clone();
    let Some(Open::Folder { path, names }) = caller.data_mut().open.get_mut(&fd) else { return Err(BADF) };
    if first == 0 {
        *names = files.list(path).ok_or(NOT_FOUND)?;
    }
    let mut bytes = Vec::new();
    for (next, name) in (1u64..).zip(names.iter()).skip(usize::try_from(first).unwrap_or(usize::MAX)) {
        if bytes.len() >= size as usize {
            break;
        }
        let kind = match files.find(&absolute(path, name)) {
            Some(Found::Folder) => FOLDER,
            _ => FILE,
        };
        bytes.extend(next.to_le_bytes());
        bytes.extend([0; 8]);
        bytes.extend((name.len() as u32).to_le_bytes());
        bytes.extend([kind, 0, 0, 0]);
        bytes.extend(name.as_bytes());
    }
    bytes.truncate(size as usize);
    put(caller, at, &bytes)?;
    put(caller, used_at, &(bytes.len() as u32).to_le_bytes())
}

pub fn link(linker: &mut Linker<State>) -> wasmtime::Result<()> {
    linker.func_wrap(
        WASI,
        "fd_read",
        |mut caller: Program, fd: u32, buffers: u32, count: u32, at: u32| {
            code(read(&mut caller, fd, buffers, count, at))
        },
    )?;
    linker.func_wrap(
        WASI,
        "fd_write",
        |mut caller: Program, fd: u32, buffers: u32, count: u32, at: u32| {
            code(write_to(&mut caller, fd, buffers, count, at))
        },
    )?;
    linker.func_wrap(WASI, "fd_prestat_get", |mut caller: Program, fd: u32, at: u32| {
        if fd != ROOT {
            return BADF;
        }
        // A folder with a name of one byte.
        code(put(&mut caller, at, &[0, 0, 0, 0, 1, 0, 0, 0]))
    })?;
    linker.func_wrap(
        WASI,
        "fd_prestat_dir_name",
        |mut caller: Program, fd: u32, at: u32, size: u32| match (fd, size) {
            (ROOT, 1..) => code(put(&mut caller, at, b"/")),
            (ROOT, 0) => INVALID,
            _ => BADF,
        },
    )?;
    linker.func_wrap(WASI, "fd_fdstat_get", |mut caller: Program, fd: u32, at: u32| {
        let is_terminal = is_standard(fd) && caller.data().io.is_terminal(fd);
        let (kind, append) = match caller.data().open.get(&fd) {
            _ if is_terminal => (DEVICE, false),
            _ if is_standard(fd) => (STREAM, false),
            Some(Open::File(file)) => (FILE, file.append),
            Some(Open::Folder { .. }) => (FOLDER, false),
            Some(Open::Answer(_) | Open::Taken(_) | Open::Running(_)) => (STREAM, false),
            None => return BADF,
        };
        let mut stat = [0xff; 24];
        stat[..8].copy_from_slice(&[kind, 0, append.into(), 0, 0, 0, 0, 0]);
        if is_terminal {
            // No position: this is how programs recognise a terminal.
            stat[8] = !((RIGHT_TO_SEEK | RIGHT_TO_TELL) as u8);
        }
        code(put(&mut caller, at, &stat))
    })?;
    linker.func_wrap(WASI, "fd_filestat_get", |mut caller: Program, fd: u32, at: u32| {
        let stat = match caller.data().open.get(&fd) {
            _ if fd == 0 && caller.data().io.has_input() => describe(STREAM, None),
            _ if is_standard(fd) => describe(DEVICE, None),
            Some(Open::File(file)) => describe(FILE, Some(&file.content)),
            Some(Open::Folder { .. }) => describe(FOLDER, None),
            Some(Open::Answer(_) | Open::Taken(_) | Open::Running(_)) => describe(STREAM, None),
            None => return BADF,
        };
        code(put(&mut caller, at, &stat))
    })?;
    linker.func_wrap(
        WASI,
        "path_filestat_get",
        |mut caller: Program, fd: u32, _: u32, start: u32, length: u32, at: u32| {
            code(path(&mut caller, fd, start, length).and_then(|path| {
                let stat = match caller.data().io.files().find(&path).ok_or(NOT_FOUND)? {
                    Found::File(content) => describe(FILE, Some(&content)),
                    Found::Folder => describe(FOLDER, None),
                };
                put(&mut caller, at, &stat)
            }))
        },
    )?;
    #[allow(clippy::too_many_arguments)]
    linker.func_wrap(
        WASI,
        "path_open",
        |mut caller: Program,
         fd: u32,
         _: u32,
         start: u32,
         length: u32,
         how: u32,
         rights: u64,
         _: u64,
         flags: u32,
         opened_at: u32| {
            code(open(&mut caller, fd, start, length, how, rights, flags, opened_at))
        },
    )?;
    linker.func_wrap(WASI, "fd_close", |mut caller: Program, fd: u32| {
        match is_standard(fd) || caller.data_mut().open.remove(&fd).is_some() {
            true => SUCCESS,
            false => BADF,
        }
    })?;
    linker.func_wrap(WASI, "fd_seek", |mut caller: Program, fd: u32, offset: i64, from: u32, at: u32| {
        code(seek(&mut caller, fd, offset, from, at))
    })?;
    linker.func_wrap(
        WASI,
        "fd_readdir",
        |mut caller: Program, fd: u32, at: u32, size: u32, first: u64, used_at: u32| {
            code(list(&mut caller, fd, at, size, first, used_at))
        },
    )?;
    for (name, change) in [
        ("path_create_directory", Files::create_folder as fn(&Files, &str) -> files::Result<()>),
        ("path_remove_directory", Files::remove_folder),
        ("path_unlink_file", Files::remove_file),
    ] {
        linker.func_wrap(WASI, name, move |mut caller: Program, fd: u32, start: u32, length: u32| {
            code(
                path(&mut caller, fd, start, length)
                    .and_then(|path| change(caller.data().io.files(), &path).map_err(number)),
            )
        })?;
    }
    linker.func_wrap(
        WASI,
        "path_rename",
        |mut caller: Program, fd: u32, start: u32, length: u32, to_fd: u32, to: u32, to_length: u32| {
            code(path(&mut caller, fd, start, length).and_then(|from| {
                let to = path(&mut caller, to_fd, to, to_length)?;
                caller.data().io.files().rename(&from, &to).map_err(number)
            }))
        },
    )?;
    linker.func_wrap(WASI, "fd_filestat_set_size", |mut caller: Program, fd: u32, size: u64| {
        caller.data_mut().io.files();
        code(match caller.data().open.get(&fd) {
            Some(Open::File(file)) if file.writable => file.resize(size).map_err(number),
            Some(Open::File(_)) => Err(INVALID),
            _ => Err(BADF),
        })
    })?;
    // cellsh itself decides when files are saved.
    linker.func_wrap(WASI, "fd_sync", |_: u32| SUCCESS)?;
    // Files have no dates, so there is nothing to change. Programs that copy
    // files do not expect that this fails.
    #[allow(clippy::too_many_arguments)]
    linker.func_wrap(
        WASI,
        "path_filestat_set_times",
        |mut caller: Program, fd: u32, _: u32, start: u32, length: u32, _: u64, _: u64, _: u32| {
            code(
                path(&mut caller, fd, start, length)
                    .and_then(|path| caller.data().io.files().find(&path).map(|_| ()).ok_or(NOT_FOUND)),
            )
        },
    )?;
    linker.func_wrap(WASI, "path_link", |_: u32, _: u32, _: u32, _: u32, _: u32, _: u32, _: u32| {
        NOT_SUPPORTED
    })?;
    // There are no links, so nothing is one.
    linker.func_wrap(WASI, "path_readlink", |_: u32, _: u32, _: u32, _: u32, _: u32, _: u32| INVALID)?;
    linker.func_wrap(WASI, "fd_fdstat_set_flags", |_: u32, _: u32| NOT_SUPPORTED)?;
    Ok(())
}
