//! `ping [-c count] cell`

use std::io::{self, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use cellsh_cell::http::{Failure, send};
use cellsh_cell::wait;

const PROGRAM: programs::Program =
    programs::Program { name: "ping", usage: "[-c COUNT] CELL", letters: "c:", names: &[], failure: 2 };

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let count = args.options.iter().rev().find(|(option, _)| *option == 'c');
    let count = match count.map_or(Ok(3), |(_, count)| count.parse::<u32>()) {
        Ok(count) if count > 0 => count,
        _ => return PROGRAM.wrong("-c needs a number"),
    };
    let [name] = args.rest.as_slice() else { return PROGRAM.wrong("one cell has to be given") };
    let mut answers = 0;
    for number in 1..=count {
        if number > 1 {
            wait(None, Duration::from_secs(1));
        }
        let start = Instant::now();
        let answer = send("GET", &format!("cell://{name}/"), &[], b"").and_then(|sent| sent.answer());
        let line = match answer {
            Ok(answer) if answer.status == 200 => {
                answers += 1;
                format!("{name} is there, {:.1} ms", start.elapsed().as_secs_f64() * 1000.0)
            }
            Ok(_) | Err(Failure::Silent) => format!("{name} does not answer"),
            Err(failure) => {
                eprintln!("ping: {name}: {failure}");
                return ExitCode::from(2);
            }
        };
        // Nobody may read it any more.
        if writeln!(io::stdout(), "{line}").is_err() {
            break;
        }
    }
    if answers > 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
