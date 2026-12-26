//! `date [-u] [-d time] [-I] [+format]`

use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use cellsh_shell::time_text;

const PROGRAM: programs::Program = programs::Program {
    name: "date",
    usage: "[-d TIME] [-I | +FORMAT]
  -d TIME  not now, but @SECONDS since 1970
  -I       only the day, such as 2026-12-31. `--iso-8601=seconds` has the time too
Times are always in UTC.",
    letters: "uId:",
    names: &[("utc", 'u'), ("universal", 'u'), ("date", 'd'), ("iso-8601", 'i')],
    failure: 1,
};

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let mut seconds = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let mut format = "%a %b %e %H:%M:%S %Z %Y".to_string();
    for (option, value) in &args.options {
        match (option, value.as_str()) {
            ('d', "now") => {}
            ('d', value) => match value.strip_prefix('@').and_then(|value| value.parse().ok()) {
                Some(given) if (-1_i64 << 40..1 << 40).contains(&given) => seconds = given,
                _ => return PROGRAM.wrong(&format!("{value}: only @SECONDS is understood here")),
            },
            ('I', _) | ('i', "" | "date") => format = "%F".to_string(),
            ('i', "seconds") => format = "%FT%T+00:00".to_string(),
            ('i', "minutes") => format = "%FT%R+00:00".to_string(),
            ('i', value) => return PROGRAM.wrong(&format!("{value}: this is not date, minutes or seconds")),
            _ => {}
        }
    }
    match args.rest.as_slice() {
        [] => {}
        [word] if word.starts_with('+') => format = word[1..].to_string(),
        _ => return PROGRAM.wrong("the time cannot be set, and a format begins with +"),
    }
    // An empty format is an empty line, and not the usual one of `printf`.
    let text = if format.is_empty() { Ok(String::new()) } else { time_text(&format, seconds) };
    match text {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => PROGRAM.wrong(&error),
    }
}
