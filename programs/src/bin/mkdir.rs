//! `mkdir [-pv] folder ...`

use std::process::ExitCode;

const PROGRAM: programs::Program = programs::Program {
    name: "mkdir",
    usage: "[-pv] FOLDER ...",
    letters: "pv",
    names: &[("parents", 'p'), ("verbose", 'v')],
    failure: 1,
};

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    if args.rest.is_empty() {
        return PROGRAM.wrong("which folder?");
    }
    let mut code = ExitCode::SUCCESS;
    for path in &args.rest {
        let result = if args.has('p') { std::fs::create_dir_all(path) } else { std::fs::create_dir(path) };
        match result {
            Ok(()) if args.has('v') => println!("mkdir: created directory '{path}'"),
            Ok(()) => {}
            Err(error) => {
                eprintln!("mkdir: cannot create directory '{path}': {}", programs::reason(&error));
                code = ExitCode::FAILURE;
            }
        }
    }
    code
}
