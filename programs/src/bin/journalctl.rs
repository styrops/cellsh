//! `journalctl -u service [-n count] [-f]`

use std::process::ExitCode;

const PROGRAM: programs::Program = programs::Program {
    name: "journalctl",
    usage: "-u SERVICE [-n COUNT] [-f]
  -u SERVICE  what this service wrote
  -n COUNT    only the last lines
  -f          go on with what is new, until Ctrl-C",
    letters: "u:n:fex",
    names: &[("unit", 'u'), ("lines", 'n'), ("follow", 'f'), ("no-pager", 'e'), ("pager-end", 'e')],
    failure: 2,
};

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let value = |letter| args.options.iter().rev().find(|(option, _)| *option == letter);
    let Some((_, service)) = value('u') else { return PROGRAM.wrong("a service has to be given with -u") };
    if !args.rest.is_empty() {
        return PROGRAM.wrong("it can only show one service");
    }
    let follows = args.has('f');
    let count = match value('n') {
        Some((_, count)) if count.parse::<u32>().is_ok() => count,
        Some(_) => return PROGRAM.wrong("-n needs a number"),
        None if follows => "10",
        None => "1000000",
    };
    PROGRAM.ask_cellsh(&["journalctl", service, count, if follows { "follow" } else { "" }])
}
