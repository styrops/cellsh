//! `sleep time ...`

use std::process::ExitCode;
use std::time::{Duration, Instant};

use cellsh_cell::wait;

const PROGRAM: programs::Program = programs::Program {
    name: "sleep",
    usage: "TIME ...
  TIME is a number of seconds, or one with s, m, h or d after it",
    letters: "+",
    names: &[],
    failure: 1,
};

fn time(text: &str) -> Option<Duration> {
    if matches!(text, "infinity" | "inf") {
        return Some(Duration::MAX);
    }
    let (number, unit) = match text.char_indices().next_back()? {
        (at, 's') => (&text[..at], 1.0),
        (at, 'm') => (&text[..at], 60.0),
        (at, 'h') => (&text[..at], 3600.0),
        (at, 'd') => (&text[..at], 86400.0),
        _ => (text, 1.0),
    };
    Duration::try_from_secs_f64(number.parse::<f64>().ok()? * unit).ok()
}

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    if args.rest.is_empty() {
        return PROGRAM.wrong("a time is missing");
    }
    let mut longest = Duration::ZERO;
    for text in &args.rest {
        let Some(time) = time(text) else { return PROGRAM.wrong(&format!("{text}: this is not a time")) };
        longest = longest.saturating_add(time);
    }
    let start = Instant::now();
    while let Some(left) = longest.checked_sub(start.elapsed()).filter(|left| !left.is_zero()) {
        // At least a millisecond, or it would not wait at all.
        wait(None, left.max(Duration::from_millis(1)));
    }
    ExitCode::SUCCESS
}
