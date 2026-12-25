//! `vim [+line] [file]`

use std::io::{self, Read, Write};
use std::process::ExitCode;

use programs::vim::{Editor, keys};
use programs::{reason, terminal};

const PROGRAM: programs::Program =
    programs::Program { name: "vim", usage: "[+LINE] [FILE]", letters: "", names: &[], failure: 1 };

/// How long a lone escape byte may wait for the rest of a key.
const ESCAPE: u32 = 25;

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let (lines, files): (Vec<String>, Vec<String>) =
        args.rest.into_iter().partition(|arg| arg.starts_with('+'));
    if files.len() > 1 {
        return PROGRAM.wrong("it opens one file at a time");
    }
    if files.first().is_some_and(|path| std::fs::metadata(path).is_ok_and(|found| found.is_dir())) {
        return PROGRAM.wrong(&format!("{} is a directory", files[0]));
    }
    if !terminal::set_raw(true) {
        eprintln!("vim: it needs a terminal. In a script, use other commands to change files");
        return ExitCode::FAILURE;
    }
    let mut editor = Editor::new(files.first().map(String::as_str));
    if let Some(line) = lines.last() {
        let line = if line == "+" { "$" } else { &line[1..] };
        [":", line, "\r"].concat().chars().for_each(|c| {
            editor.press(if c == '\r' { keys::Key::Enter } else { keys::Key::Char(c) });
        });
    }
    let result = run(&mut editor);
    // The terminal is gone if this fails, and there is nobody to tell.
    let _ = write(b"\x1b[?2004l\x1b[0 q\x1b[?1049l");
    terminal::set_raw(false);
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("vim: {}", reason(&error));
            ExitCode::FAILURE
        }
    }
}

fn write(bytes: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(bytes)?;
    out.flush()
}

fn run(editor: &mut Editor) -> io::Result<()> {
    write(b"\x1b[?1049h\x1b[?2004h")?;
    let mut input = io::stdin().lock();
    let mut bytes = Vec::new();
    let mut size = (0, 0);
    let mut is_drawn = false;
    while !editor.has_quit() {
        let now = terminal::size().unwrap_or((80, 24));
        if !is_drawn || now != size {
            size = now;
            write(editor.draw(size.0, size.1).as_bytes())?;
            is_drawn = true;
        }
        let more = terminal::wait(if bytes.is_empty() { 500 } else { ESCAPE });
        if more {
            // Large enough that nothing stays in the buffer of the library.
            let mut buffer = [0; 16384];
            let length = input.read(&mut buffer)?;
            if length == 0 {
                return Err(io::Error::other("the terminal is gone"));
            }
            bytes.extend_from_slice(&buffer[..length]);
        }
        for key in keys::read(&mut bytes, !more) {
            editor.press(key);
            is_drawn = false;
            if editor.has_quit() {
                break;
            }
        }
    }
    Ok(())
}
