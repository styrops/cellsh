//! Runs mangled scripts, to see that no input can crash the shell.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use cellsh_shell::{
    Answer, Host, Io, NoAnswer, NotStarted, Running, Shell, Start, Taken, Terminal, is_incomplete,
};

/// Has no programs, and stops a script after a number of steps.
struct Nothing {
    steps: Cell<u32>,
}

impl Host for Nothing {
    fn command_starts(&self, _: &str) -> bool {
        true
    }

    fn detach(&self) -> bool {
        false
    }

    fn command_done(&self, _: &str, _: i32) {}

    fn terminal(&self) -> Option<&dyn Terminal> {
        None
    }

    fn catch_up(&self) {}

    fn send(&self, _: &str, _: &str, _: &[u8]) -> Result<Box<dyn Answer>, NoAnswer> {
        Err(NoAnswer::Stopped)
    }

    fn tell(&self, _: &str, _: &str, _: &[u8]) -> Result<(), NoAnswer> {
        Err(NoAnswer::Stopped)
    }

    fn take(&self, _: &str, _: &str) -> Result<Box<dyn Taken>, NoAnswer> {
        Err(NoAnswer::Stopped)
    }

    fn start(&self, _: &str, _: Start) -> Result<Box<dyn Running>, NotStarted> {
        Err(NotStarted::NotHere)
    }

    fn wait(&self, _: Duration, _: bool, _: &mut dyn FnMut() -> bool) -> (bool, bool) {
        (false, false)
    }

    fn run(&self, _: &[u8], _: &[String], _: &[(String, String)], _: Box<dyn Io>) -> Result<i32, String> {
        Ok(0)
    }

    fn read_input(&self, _: &mut [u8]) -> usize {
        0
    }

    fn write_output(&self, _: &[u8]) -> bool {
        true
    }

    fn write_errors(&self, _: &[u8]) -> bool {
        true
    }

    fn now(&self) -> Duration {
        Duration::from_secs(1_800_000_000)
    }

    fn random(&self) -> u32 {
        1
    }

    fn is_terminal(&self, _: u32) -> bool {
        false
    }

    fn has_input(&self) -> bool {
        false
    }

    fn interrupted(&self) -> bool {
        self.steps.set(self.steps.get() + 1);
        self.steps.get() > 3000
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit.max(1) as u64) as usize
    }
}

const PIECES: &[&str] = &[
    "\"",
    "'",
    "`",
    "$(",
    "$((",
    "))",
    ")",
    "(",
    "((",
    "${",
    "}",
    "{",
    "[",
    "]",
    "[[",
    "]]",
    "\\",
    "\n",
    ";",
    ";;",
    "&",
    "&&",
    "|",
    "||",
    "<",
    ">",
    "<<E\n",
    "<<<",
    "<(",
    ">(",
    "*",
    "?",
    "@(",
    "!(",
    "~",
    "#",
    "%",
    "/",
    ":",
    "-",
    "=",
    "+=",
    "$",
    "$@",
    "$*",
    "${#",
    "${!",
    "[@]",
    "[-1]",
    "é",
    "\u{1F600}",
    "\0",
    " ",
    "0",
    "-1",
    "9223372036854775807",
    "-9223372036854775808",
    "if",
    "then",
    "fi",
    "do",
    "done",
    "case",
    "esac",
    "in",
    "for",
    "while",
    "function",
    "local",
    "declare -A",
    "declare -n",
    "eval",
    "exec",
    "read",
    "trap",
    "return",
    "break",
    "set -e",
    "set -u",
    "unset",
    "IFS=",
    "**",
    "<<",
    ">>",
    "x",
    "a",
];

fn mangle(random: &mut Random, scripts: &[Vec<char>]) -> String {
    let script = &scripts[random.below(scripts.len())];
    let start = random.below(script.len());
    let length = random.below(400);
    let mut text: Vec<char> = script[start..].iter().copied().take(length).collect();
    for _ in 0..random.below(8) {
        let at = random.below(text.len() + 1);
        match random.below(3) {
            0 => {
                let end = (at + random.below(10)).min(text.len());
                text.drain(at..end);
            }
            1 => {
                let piece = PIECES[random.below(PIECES.len())];
                text.splice(at..at, piece.chars());
            }
            _ => {
                let from = random.below(text.len() + 1);
                let copy: Vec<char> = text[from..].iter().copied().take(random.below(30)).collect();
                text.splice(at..at, copy);
            }
        }
    }
    text.into_iter().collect()
}

#[test]
fn mangled_scripts_do_not_crash_the_shell() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cli/tests/scripts");
    let mut paths: Vec<_> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect();
    paths.sort();
    let scripts: Vec<Vec<char>> =
        paths.iter().map(|path| std::fs::read_to_string(path).unwrap().chars().collect()).collect();
    let number = |name: &str, otherwise| std::env::var(name).map_or(otherwise, |text| text.parse().unwrap());
    let mut random = Random(number("SEED", 88_172_645_463_325_252));
    for _ in 0..number("ROUNDS", 3000) {
        let text = mangle(&mut random, &scripts);
        let copy = text.clone();
        let thread = std::thread::Builder::new().stack_size(1024 * 1024 * 1024).spawn(move || {
            is_incomplete(&copy);
            let mut shell = Shell::new(Rc::new(Nothing { steps: Cell::new(0) }));
            shell.files.create("/a.txt").unwrap();
            shell.run_script(&copy);
        });
        assert!(thread.unwrap().join().is_ok(), "this script crashed the shell:\n{text}");
    }
}
