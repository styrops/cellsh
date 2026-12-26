//! `mailbox set box [json] | take box [json]`

use std::io::{self, Read, Write};
use std::process::ExitCode;

use cellsh_cell::mailbox;

const PROGRAM: programs::Program = programs::Program {
    name: "mailbox",
    usage: "set BOX [JSON]        what other cells get when they ask, from standard input without JSON
       mailbox take BOX [JSON]  wait for something from another cell, write it and answer",
    letters: "+",
    names: &[],
    failure: 2,
};

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let words: Vec<&str> = args.rest.iter().map(String::as_str).collect();
    let done = match words.as_slice() {
        ["set", place] => {
            let mut json = String::new();
            if let Err(error) = io::stdin().read_to_string(&mut json) {
                PROGRAM.report("standard input", &error);
                return ExitCode::FAILURE;
            }
            mailbox::set(place, &json)
        }
        ["set", place, json] => mailbox::set(place, json),
        ["take", place] => return take(place, ""),
        ["take", place, json] => return take(place, json),
        _ => return PROGRAM.wrong("set or take has to be given, and a box"),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("mailbox: {failure}");
            ExitCode::FAILURE
        }
    }
}

fn take(place: &str, json: &str) -> ExitCode {
    let request = match mailbox::take(place) {
        Ok(request) => request,
        Err(failure) => {
            eprintln!("mailbox: {failure}");
            return ExitCode::FAILURE;
        }
    };
    // It is only answered when it is written, so nothing is lost.
    if let Err(error) = writeln!(io::stdout(), "{}", request.body) {
        PROGRAM.report("write error", &error);
        return ExitCode::FAILURE;
    }
    match request.answer(200, json) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("mailbox: {failure}");
            ExitCode::FAILURE
        }
    }
}
