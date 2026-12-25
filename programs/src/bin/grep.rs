//! `grep`, with the options of GNU grep that are used the most.

use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use cellsh_shell::pattern::Pattern;
use programs::pattern::translate;
use regex::bytes::{Regex, RegexBuilder};

const INCLUDE: char = '\u{1}';
const EXCLUDE: char = '\u{2}';
const EXCLUDE_FOLDER: char = '\u{3}';
const COLOR: char = '\u{4}';

// The same colours as GNU grep.
const MATCH: &str = "01;31";
const NAME: &str = "35";
const NUMBER: &str = "32";
const MARK: &str = "36";

const PROGRAM: programs::Program = programs::Program {
    name: "grep",
    usage: "[-EFGPivwxcnoqshHlLrRaI] [-m N] [-A N] [-B N] [-C N] [--include=P] [--exclude=P] [--exclude-dir=P] \
            [-e PATTERN | -f FILE | PATTERN] [FILE ...]",
    letters: "EFGPivwxcnoqshHlLrRaIye:f:m:A:B:C:#",
    names: &[
        ("extended-regexp", 'E'),
        ("fixed-strings", 'F'),
        ("basic-regexp", 'G'),
        ("perl-regexp", 'P'),
        ("ignore-case", 'i'),
        ("invert-match", 'v'),
        ("word-regexp", 'w'),
        ("line-regexp", 'x'),
        ("count", 'c'),
        ("line-number", 'n'),
        ("only-matching", 'o'),
        ("quiet", 'q'),
        ("silent", 'q'),
        ("no-messages", 's'),
        ("no-filename", 'h'),
        ("with-filename", 'H'),
        ("files-with-matches", 'l'),
        ("files-without-match", 'L'),
        ("recursive", 'r'),
        ("text", 'a'),
        ("regexp", 'e'),
        ("file", 'f'),
        ("max-count", 'm'),
        ("after-context", 'A'),
        ("before-context", 'B'),
        ("context", 'C'),
        ("include", INCLUDE),
        ("exclude", EXCLUDE),
        ("exclude-dir", EXCLUDE_FOLDER),
        ("color", COLOR),
        ("colour", COLOR),
    ],
    failure: 2,
};

struct Grep<W> {
    out: W,
    args: programs::Args,
    regex: Regex,
    names: bool,
    colors: bool,
    most: usize,
    before: usize,
    after: usize,
    /// Whether lines around a match were asked for, even if none.
    context: bool,
    include: Vec<Pattern>,
    exclude: Vec<Pattern>,
    exclude_folders: Vec<Pattern>,
    found: bool,
    failed: bool,
    /// Whether lines were shown, so groups are kept apart.
    shown: bool,
}

fn main() -> ExitCode {
    let mut args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let mut patterns = Vec::new();
    let (mut most, mut before, mut after) = (usize::MAX, 0, 0);
    let (mut include, mut exclude, mut exclude_folders) = (Vec::new(), Vec::new(), Vec::new());
    for (option, value) in &args.options {
        let place = match option {
            'e' => {
                patterns.extend(value.split('\n').map(str::to_string));
                continue;
            }
            'f' => match programs::read(value) {
                Ok(data) => {
                    patterns.extend(String::from_utf8_lossy(&data).lines().map(str::to_string));
                    continue;
                }
                Err(error) => {
                    PROGRAM.report(value, &error);
                    return ExitCode::from(2);
                }
            },
            &INCLUDE | &EXCLUDE | &EXCLUDE_FOLDER => {
                let list = match *option {
                    INCLUDE => &mut include,
                    EXCLUDE => &mut exclude,
                    _ => &mut exclude_folders,
                };
                list.push(Pattern::new(value.trim_end_matches('/'), false, false));
                continue;
            }
            'm' => &mut most,
            'A' => &mut after,
            'B' => &mut before,
            'C' | '#' => &mut before,
            _ => continue,
        };
        let Ok(number) = value.parse() else { return PROGRAM.wrong(&format!("{value:?} is not a number")) };
        *place = number;
        if matches!(option, 'C' | '#') {
            after = number;
        }
    }
    if !args.has('e') && !args.has('f') {
        if args.rest.is_empty() {
            return PROGRAM.wrong("which pattern?");
        }
        patterns.extend(args.rest.remove(0).split('\n').map(str::to_string));
    }
    let regex = match compile(&patterns, &args) {
        Ok(regex) => regex,
        Err(message) => {
            eprintln!("grep: {message}");
            return ExitCode::from(2);
        }
    };
    let recursive = args.has('r') || args.has('R');
    let paths = std::mem::take(&mut args.rest);
    let context = "ABC#".contains(|option| args.has(option));
    let mut grep = Grep {
        out: BufWriter::new(io::stdout().lock()),
        colors: args.colors(COLOR),
        names: !args.has('h') && (args.has('H') || recursive || paths.len() > 1),
        args,
        regex,
        most,
        before,
        after,
        context,
        include,
        exclude,
        exclude_folders,
        found: false,
        failed: false,
        shown: false,
    };
    let result = if !paths.is_empty() {
        paths.iter().try_for_each(|path| grep.path(path, recursive))
    } else if recursive {
        // Without a path, names are shown without `./`.
        grep.folder("")
    } else {
        grep.file("-")
    };
    if let Err(error) = result {
        return PROGRAM.cannot_write(&error);
    }
    let code = match (grep.found, grep.failed) {
        (true, _) if grep.args.has('q') => 0,
        (_, true) => 2,
        (found, false) => u8::from(!found),
    };
    PROGRAM.end(grep.out, code)
}

fn compile(patterns: &[String], args: &programs::Args) -> Result<Regex, String> {
    let kind = args.options.iter().rev().map(|(option, _)| *option).find(|option| "EFGP".contains(*option));
    let mut choices = Vec::new();
    for pattern in patterns {
        choices.push(match kind {
            Some('F') => regex::escape(pattern),
            Some('P') => format!("(?:{pattern})"),
            kind => format!("(?:{})", translate(pattern, kind == Some('E'))?),
        });
    }
    let mut whole = choices.join("|");
    if patterns.is_empty() {
        // An empty list of patterns matches nothing.
        whole = r"[^\s\S]".to_string();
    }
    if args.has('x') {
        whole = format!(r"\A(?:{whole})\z");
    } else if args.has('w') {
        whole = format!(r"\b{{start-half}}(?:{whole})\b{{end-half}}");
    }
    RegexBuilder::new(&whole)
        .case_insensitive(args.has('i') || args.has('y'))
        .build()
        .map_err(|_| format!("{}: this pattern is not valid or not supported", patterns.join("\n")))
}

impl<W: Write> Grep<W> {
    fn fail(&mut self, path: &str, error: &io::Error) {
        self.failed = true;
        if !self.args.has('s') {
            PROGRAM.report(path, error);
        }
    }

    fn done(&self) -> bool {
        self.found && self.args.has('q')
    }

    fn path(&mut self, path: &str, recursive: bool) -> io::Result<()> {
        let is_folder = path != "-" && std::fs::metadata(path).is_ok_and(|found| found.is_dir());
        if is_folder && recursive {
            return self.folder(path);
        }
        if is_folder {
            self.failed = true;
            if !self.args.has('s') {
                eprintln!("grep: {path}: Is a directory");
            }
            return Ok(());
        }
        self.file(path)
    }

    fn folder(&mut self, folder: &str) -> io::Result<()> {
        let entries = match programs::list(if folder.is_empty() { "." } else { folder }) {
            Ok(entries) => entries,
            Err(error) => {
                self.fail(folder, &error);
                return Ok(());
            }
        };
        let matches = |patterns: &[Pattern], name: &str| patterns.iter().any(|pattern| pattern.matches(name));
        for (name, is_folder) in entries {
            if self.done() {
                break;
            }
            let path = if folder.is_empty() { name.clone() } else { programs::join(folder, &name) };
            if is_folder {
                if !matches(&self.exclude_folders, &name) {
                    self.folder(&path)?;
                }
            } else if !matches(&self.exclude, &name)
                && (self.include.is_empty() || matches(&self.include, &name))
            {
                self.file(&path)?;
            }
        }
        Ok(())
    }

    fn file(&mut self, path: &str) -> io::Result<()> {
        if self.done() {
            return Ok(());
        }
        let data = match programs::read(path) {
            Ok(data) => data,
            Err(error) => {
                self.fail(path, &error);
                return Ok(());
            }
        };
        let name = if path == "-" { "(standard input)" } else { path };
        let is_binary = data.contains(&0) && !self.args.has('a');
        if is_binary && self.args.has('I') {
            return Ok(());
        }
        let (listing, counting) = (self.args.has('l') || self.args.has('L'), self.args.has('c'));
        let quiet = self.args.has('q') || listing || counting;
        let most = if self.args.has('q') || listing || is_binary && !counting {
            self.most.min(1)
        } else {
            self.most
        };

        let lines: Vec<&[u8]> = data.split_inclusive(|&byte| byte == b'\n').collect();
        let mut count = 0;
        // The first line that was not shown, and the end of what follows a match.
        let (mut next, mut follow) = (0, 0);
        for (at, line) in lines.iter().enumerate() {
            let text = line.strip_suffix(b"\n").unwrap_or(line);
            let matched = count < most && self.regex.is_match(text) != self.args.has('v');
            count += usize::from(matched);
            if quiet || is_binary {
                if count >= most {
                    break;
                }
                continue;
            }
            if matched {
                let first = at.saturating_sub(self.before).max(next);
                let apart = first > next || next == 0;
                if self.context && self.shown && apart {
                    self.colored("--", MARK)?;
                    self.out.write_all(b"\n")?;
                }
                for (number, line) in lines.iter().enumerate().take(at).skip(first) {
                    self.show(name, number, '-', line)?;
                }
                if !self.args.has('o') {
                    self.show(name, at, ':', line)?;
                } else if !self.args.has('v') {
                    let regex = self.regex.clone();
                    for part in regex.find_iter(text).filter(|part| !part.is_empty()) {
                        self.show(name, at, ':', part.as_bytes())?;
                    }
                }
                next = at + 1;
                follow = at + 1 + self.after;
                self.shown = true;
            } else if at < follow {
                self.show(name, at, '-', line)?;
                next = at + 1;
            } else if count >= most {
                break;
            }
        }
        let matched = count > 0;
        self.found |= matched;
        if self.args.has('q') {
            return Ok(());
        }
        if listing {
            if matched != self.args.has('L') {
                self.colored(name, NAME)?;
                self.out.write_all(b"\n")?;
            }
        } else if counting {
            if self.names {
                self.colored(name, NAME)?;
                self.colored(":", MARK)?;
            }
            writeln!(self.out, "{count}")?;
        } else if is_binary && matched {
            self.out.flush()?;
            eprintln!("grep: {name}: binary file matches");
        }
        Ok(())
    }

    fn show(&mut self, name: &str, number: usize, mark: char, line: &[u8]) -> io::Result<()> {
        if self.args.has('o') && mark == '-' {
            return Ok(());
        }
        let sign = mark.to_string();
        if self.names {
            self.colored(name, NAME)?;
            self.colored(&sign, MARK)?;
        }
        if self.args.has('n') {
            self.colored(&(number + 1).to_string(), NUMBER)?;
            self.colored(&sign, MARK)?;
        }
        let text = line.strip_suffix(b"\n").unwrap_or(line);
        // With -v the matches are in the lines around.
        if self.colors && (mark == ':') != self.args.has('v') {
            let regex = self.regex.clone();
            let mut last = 0;
            for part in regex.find_iter(text).filter(|part| !part.is_empty()) {
                self.out.write_all(&text[last..part.start()])?;
                write!(self.out, "\x1b[{MATCH}m\x1b[K")?;
                self.out.write_all(part.as_bytes())?;
                self.out.write_all(b"\x1b[m\x1b[K")?;
                last = part.end();
            }
            self.out.write_all(&text[last..])?;
        } else {
            self.out.write_all(text)?;
        }
        self.out.write_all(b"\n")
    }

    fn colored(&mut self, text: &str, color: &str) -> io::Result<()> {
        match self.colors {
            true => write!(self.out, "\x1b[{color}m\x1b[K{text}\x1b[m\x1b[K"),
            false => self.out.write_all(text.as_bytes()),
        }
    }
}
