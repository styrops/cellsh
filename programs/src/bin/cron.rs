//! `cron list | add when command | drop job`

use std::io;
use std::process::ExitCode;

use cellsh_cell::command;

const PROGRAM: programs::Program = programs::Program {
    name: "cron",
    usage: "list                       the jobs that programs planned
       cron add 'M H D M W' 'COMMAND'  run a command at such times
       cron drop JOB                   take a job away, by its number in the list",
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
    if !matches!(words.as_slice(), ["list"] | ["add", _, _] | ["drop", _]) {
        return PROGRAM.wrong("one of the three has to be given");
    }
    let mut command = match command::jobs(&words) {
        Ok(command) => command,
        Err(failure) => {
            eprintln!("cron: {failure}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = io::copy(&mut command, &mut io::stdout().lock()) {
        PROGRAM.report("write error", &error);
        return ExitCode::FAILURE;
    }
    ExitCode::from(command.status() as u8)
}
