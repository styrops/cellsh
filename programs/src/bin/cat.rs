//! `cat [-nbs] [file ...]`

use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

const PROGRAM: programs::Program = programs::Program {
    name: "cat",
    usage: "[-nbs] [FILE ...]",
    letters: "nbsu",
    names: &[("number", 'n'), ("number-nonblank", 'b'), ("squeeze-blank", 's')],
    failure: 1,
};

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let (all, filled, squeeze) = (args.has('n'), args.has('b'), args.has('s'));
    let paths = if args.rest.is_empty() { vec!["-".to_string()] } else { args.rest };
    let mut out = BufWriter::new(io::stdout().lock());
    let mut code = 0;
    let mut number = 0;
    let mut was_empty = false;
    let mut at_start = true;
    for path in &paths {
        let data = match programs::read(path) {
            Ok(data) => data,
            Err(error) => {
                PROGRAM.report(path, &error);
                code = 1;
                continue;
            }
        };
        let result = if !(all || filled || squeeze) {
            out.write_all(&data)
        } else {
            data.split_inclusive(|&byte| byte == b'\n').try_for_each(|line| {
                let is_empty = line == b"\n" && at_start;
                if squeeze && is_empty && was_empty {
                    return Ok(());
                }
                if at_start && (filled && !is_empty || all && !filled) {
                    number += 1;
                    write!(out, "{number:6}\t")?;
                }
                was_empty = is_empty;
                at_start = line.ends_with(b"\n");
                out.write_all(line)
            })
        };
        if let Err(error) = result {
            return PROGRAM.cannot_write(&error);
        }
    }
    PROGRAM.end(out, code)
}
