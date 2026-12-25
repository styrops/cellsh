//! `head [-n lines | -c bytes] [-qv] [file ...]`

use std::io::{self, Read, Write};
use std::process::ExitCode;

const PROGRAM: programs::Program = programs::Program {
    name: "head",
    usage: "[-n LINES | -c BYTES] [-qv] [FILE ...]",
    letters: "n:c:qv#",
    names: &[("lines", 'n'), ("bytes", 'c'), ("quiet", 'q'), ("silent", 'q'), ("verbose", 'v')],
    failure: 1,
};

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let (mut lines, mut count, mut from_end) = (true, 10, false);
    for (option, value) in &args.options {
        if !matches!(option, 'n' | 'c' | '#') {
            continue;
        }
        lines = *option != 'c';
        // `-n -5` leaves out the last five.
        from_end = value.starts_with('-');
        let Ok(number) = value.trim_start_matches(['-', '+']).parse::<usize>() else {
            return PROGRAM.wrong(&format!("{value:?} is not a number"));
        };
        count = number;
    }
    let paths = if args.rest.is_empty() { vec!["-".to_string()] } else { args.rest.clone() };
    let titles = args.has('v') || paths.len() > 1 && !args.has('q');
    let mut out = io::stdout().lock();
    let mut code = 0;
    let mut first = true;
    for path in &paths {
        let data = match read(path, lines, count, from_end) {
            Ok(data) => data,
            Err(error) => {
                PROGRAM.report(path, &error);
                code = 1;
                continue;
            }
        };
        let mut result = Ok(());
        if titles {
            let name = if path == "-" { "standard input" } else { path };
            result = writeln!(out, "{}==> {name} <==", if first { "" } else { "\n" });
            first = false;
        }
        if let Err(error) = result.and_then(|()| out.write_all(&data)) {
            return PROGRAM.cannot_write(&error);
        }
    }
    PROGRAM.end(out, code)
}

fn read(path: &str, lines: bool, count: usize, from_end: bool) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    if !from_end {
        // Stops reading as soon as there is enough.
        let mut input: Box<dyn Read> =
            if path == "-" { Box::new(io::stdin().lock()) } else { Box::new(std::fs::File::open(path)?) };
        let mut buffer = [0; 8192];
        let mut seen = 0;
        loop {
            let length = input.read(&mut buffer)?;
            for &byte in &buffer[..length] {
                if seen == count {
                    return Ok(data);
                }
                data.push(byte);
                seen += usize::from(!lines || byte == b'\n');
            }
            if length == 0 {
                return Ok(data);
            }
        }
    }
    data = programs::read(path)?;
    let keep = if lines {
        let all: Vec<&[u8]> = data.split_inclusive(|&byte| byte == b'\n').collect();
        all[..all.len().saturating_sub(count)].iter().map(|line| line.len()).sum()
    } else {
        data.len().saturating_sub(count)
    };
    data.truncate(keep);
    Ok(data)
}
