//! `echo [-neE] [text ...]`, as in Bash.

use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<Vec<u8>> = std::env::args_os().skip(1).map(|arg| arg.into_encoded_bytes()).collect();
    let mut newline = true;
    let mut escapes = false;
    let mut first = 0;
    for arg in &args {
        // `-nx` is text, since `x` is not an option.
        let [b'-', flags @ ..] = &arg[..] else { break };
        if flags.is_empty() || !flags.iter().all(|flag| b"neE".contains(flag)) {
            break;
        }
        for flag in flags {
            match flag {
                b'n' => newline = false,
                b'e' => escapes = true,
                _ => escapes = false,
            }
        }
        first += 1;
    }

    let text = args[first..].join(&b' ');
    let mut out = Vec::with_capacity(text.len() + 1);
    if !escapes || unescape(&text, &mut out) {
        if !escapes {
            out = text;
        }
        if newline {
            out.push(b'\n');
        }
    }
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(&out).and_then(|()| stdout.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            // If this fails too, the exit code still tells.
            let _ = writeln!(std::io::stderr(), "echo: write error");
            ExitCode::FAILURE
        }
    }
}

/// Returns false if `\c` ended the output.
fn unescape(text: &[u8], out: &mut Vec<u8>) -> bool {
    let mut position = 0;
    while let Some(&byte) = text.get(position) {
        position += 1;
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        let Some(&kind) = text.get(position) else {
            out.push(b'\\');
            break;
        };
        position += 1;
        let mut number = |radix: u32, most: usize| {
            let start = position;
            let mut value = 0;
            while position < start + most
                && let Some(digit) = text.get(position).and_then(|byte| (*byte as char).to_digit(radix))
            {
                value = value * radix + digit;
                position += 1;
            }
            (position > start).then_some(value)
        };
        match kind {
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'c' => return false,
            b'e' | b'E' => out.push(27),
            b'f' => out.push(12),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'v' => out.push(11),
            b'\\' => out.push(b'\\'),
            b'0' => out.push(number(8, 3).unwrap_or(0) as u8),
            b'x' => match number(16, 2) {
                Some(value) => out.push(value as u8),
                None => out.extend(b"\\x"),
            },
            b'u' | b'U' => match number(16, if kind == b'u' { 4 } else { 8 }) {
                Some(value) => {
                    let c = char::from_u32(value).unwrap_or(char::REPLACEMENT_CHARACTER);
                    out.extend(c.to_string().bytes());
                }
                None => out.extend([b'\\', kind]),
            },
            _ => out.extend([b'\\', kind]),
        }
    }
    true
}
