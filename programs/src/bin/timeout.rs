//! `timeout seconds command [argument ...]`

use std::io::{self, Read, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use cellsh_cell::command::{self, quote};

const PROGRAM: programs::Program = programs::Program {
    name: "timeout",
    usage: "SECONDS COMMAND [ARGUMENT ...]",
    letters: "+",
    names: &[],
    failure: 125,
};

const TOO_LONG: u8 = 124;

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let [seconds, words @ ..] = args.rest.as_slice() else { return PROGRAM.wrong("a time is missing") };
    let time = seconds.trim_end_matches('s').parse().ok();
    let Some(time) = time.and_then(|seconds| Duration::try_from_secs_f64(seconds).ok()) else {
        return PROGRAM.wrong(&format!("{seconds}: this is not a number of seconds"));
    };
    if words.is_empty() {
        return PROGRAM.wrong("a command is missing");
    }
    let start = Instant::now();
    let folder = std::env::var("PWD").unwrap_or_else(|_| "/".to_string());
    let words: Vec<String> = words.iter().map(|word| quote(word)).collect();
    let mut command = match command::run(&format!("cd {} && {}", quote(&folder), words.join(" "))) {
        Ok(command) => command,
        Err(failure) => {
            eprintln!("timeout: {failure}");
            return ExitCode::from(125);
        }
    };
    let mut out = io::stdout().lock();
    let mut buffer = vec![0; 65536];
    loop {
        // As with others, no time means no limit.
        let left = if time.is_zero() { Duration::MAX } else { time.saturating_sub(start.elapsed()) };
        if left.is_zero() {
            return ExitCode::from(TOO_LONG);
        }
        if !cellsh_cell::wait(Some(&command), left).other {
            continue;
        }
        match command.read(&mut buffer) {
            Ok(0) => break,
            Ok(length) => {
                if out.write_all(&buffer[..length]).and_then(|()| out.flush()).is_err() {
                    return ExitCode::FAILURE;
                }
            }
            Err(error) => {
                PROGRAM.report(&words[0], &error);
                return ExitCode::from(125);
            }
        }
    }
    ExitCode::from(command.status() as u8)
}
