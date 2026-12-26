//! What the programs have in common.

pub mod http;
pub mod pattern;
pub mod terminal;
pub mod vim;

use std::fmt::Display;
use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;

use cellsh_cell::command;

/// The arguments of a program, sorted into options and the rest.
pub struct Args {
    /// Each option by its letter, with its value or an empty text.
    pub options: Vec<(char, String)>,
    pub rest: Vec<String>,
}

pub struct Program {
    pub name: &'static str,
    pub usage: &'static str,
    /// The letters of the options. A colon after one means it has a value,
    /// `#` that `-5` is an option of its own, and `+` that there are none
    /// after the first other word.
    pub letters: &'static str,
    /// Longer names for the letters.
    pub names: &'static [(&'static str, char)],
    /// The exit code when the arguments are wrong or nothing can be written.
    pub failure: u8,
}

impl Program {
    /// Reads the arguments and goes to the folder the shell is in. An error
    /// is the exit code to end with.
    pub fn start(&self) -> Result<Args, ExitCode> {
        self.enter_folder();
        let mut args = Args { options: Vec::new(), rest: Vec::new() };
        let mut given = arguments().into_iter();
        while let Some(arg) = given.next() {
            if arg == "--" {
                args.rest.extend(given);
                break;
            }
            if arg == "--help" {
                println!("usage: {} {}", self.name, self.usage);
                return Err(ExitCode::SUCCESS);
            }
            if let Some(long) = arg.strip_prefix("--") {
                let (name, value) =
                    long.split_once('=').map_or((long, None), |(name, value)| (name, Some(value)));
                let Some((_, letter)) = self.names.iter().find(|(known, _)| *known == name) else {
                    return Err(self.wrong(&format!("there is no option --{name}")));
                };
                let value = match value {
                    None if self.has_value(*letter) => given.next(),
                    value => Some(value.unwrap_or_default().to_string()),
                };
                let Some(value) = value else { return Err(self.wrong(&format!("--{name} needs a value"))) };
                args.options.push((*letter, value));
                continue;
            }
            let Some(letters) = arg.strip_prefix('-').filter(|letters| !letters.is_empty()) else {
                args.rest.push(arg);
                if self.letters.contains('+') {
                    args.rest.extend(given);
                    break;
                }
                continue;
            };
            if self.letters.contains('#') && letters.bytes().all(|byte| byte.is_ascii_digit()) {
                args.options.push(('#', letters.to_string()));
                continue;
            }
            for (at, letter) in letters.char_indices() {
                if !self.letters.contains(letter) || ":#+".contains(letter) {
                    return Err(self.wrong(&format!("there is no option -{letter}")));
                }
                if !self.has_value(letter) {
                    args.options.push((letter, String::new()));
                    continue;
                }
                let attached = &letters[at + letter.len_utf8()..];
                let value = if attached.is_empty() { given.next() } else { Some(attached.to_string()) };
                let Some(value) = value else { return Err(self.wrong(&format!("-{letter} needs a value"))) };
                args.options.push((letter, value));
                break;
            }
        }
        Ok(args)
    }

    /// Without this, relative paths would start at the root folder.
    pub fn enter_folder(&self) {
        let folder = std::env::var("PWD").unwrap_or_default();
        if let Err(error) = std::env::set_current_dir(&folder) {
            self.report(&folder, &error);
        }
    }

    fn has_value(&self, letter: char) -> bool {
        self.letters.split(letter).nth(1).is_some_and(|rest| rest.starts_with(':'))
    }

    pub fn wrong(&self, message: &str) -> ExitCode {
        eprintln!("{}: {message}\nusage: {} {}", self.name, self.name, self.usage);
        ExitCode::from(self.failure)
    }

    pub fn report(&self, path: &str, error: &io::Error) {
        eprintln!("{}: {path}: {}", self.name, reason(error));
    }

    /// Lets cellsh do what this program cannot, such as planning a job, and
    /// shows what it says.
    pub fn ask_cellsh(&self, words: &[&str]) -> ExitCode {
        let mut command = match command::jobs(words) {
            Ok(command) => command,
            Err(failure) => {
                eprintln!("{}: {failure}", self.name);
                return ExitCode::FAILURE;
            }
        };
        let mut buffer = vec![0; 65536];
        let mut out = io::stdout().lock();
        loop {
            match command.read(&mut buffer) {
                Ok(0) => break,
                // Somebody may watch what is new.
                Ok(length) => {
                    if let Err(error) = out.write_all(&buffer[..length]).and_then(|()| out.flush()) {
                        return self.cannot_write(&error);
                    }
                }
                Err(error) => return self.cannot_write(&error),
            }
        }
        ExitCode::from(command.status() as u8)
    }

    /// Writes out what is left and gives the exit code.
    pub fn end(&self, mut out: impl Write, code: u8) -> ExitCode {
        match out.flush() {
            Ok(()) => ExitCode::from(code),
            Err(error) => self.cannot_write(&error),
        }
    }

    pub fn cannot_write(&self, error: &io::Error) -> ExitCode {
        eprintln!("{}: write error: {}", self.name, reason(error));
        ExitCode::from(self.failure)
    }
}

impl Args {
    pub fn has(&self, letter: char) -> bool {
        self.options.iter().any(|(option, _)| *option == letter)
    }

    /// Whether to use colours. The letter is the one of `--color`.
    pub fn colors(&self, letter: char) -> bool {
        let wanted = self.options.iter().rev().find(|(option, _)| *option == letter);
        match wanted.map(|(_, value)| value.as_str()) {
            Some("always" | "yes" | "force") => true,
            Some("never" | "no" | "none") => false,
            _ => io::stdout().is_terminal() && std::env::var("NO_COLOR").unwrap_or_default().is_empty(),
        }
    }
}

pub fn arguments() -> Vec<String> {
    std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect()
}

/// An error in the words of Unix, without its number.
pub fn reason(error: &io::Error) -> impl Display {
    let text = error.to_string();
    text.split(" (os error").next().unwrap_or_default().to_string()
}

/// All of a file, or of standard input for `-`.
pub fn read(path: &str) -> io::Result<Vec<u8>> {
    if path != "-" {
        return std::fs::read(path);
    }
    let mut data = Vec::new();
    io::stdin().lock().read_to_end(&mut data)?;
    Ok(data)
}

/// A path inside a folder, written as the user wrote the folder.
pub fn join(folder: &str, name: &str) -> String {
    if folder.ends_with('/') { format!("{folder}{name}") } else { format!("{folder}/{name}") }
}

/// The names in a folder, sorted, and whether each is a folder.
pub fn list(folder: &str) -> io::Result<Vec<(String, bool)>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        entries.push((entry.file_name().to_string_lossy().into_owned(), entry.file_type()?.is_dir()));
    }
    entries.sort();
    Ok(entries)
}
