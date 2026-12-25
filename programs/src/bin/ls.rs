//! `ls [-aAdFlprRSth1] [path ...]`. In columns for a person, and otherwise
//! one name on each line.

use std::cmp::Reverse;
use std::fs::Metadata;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::process::ExitCode;
use std::time::SystemTime;

use programs::terminal;
use unicode_width::UnicodeWidthStr;

const COLOR: char = '\u{1}';
const FOLDER: &str = "\x1b[1;34m";
const PLAIN: &str = "\x1b[0m";

const PROGRAM: programs::Program = programs::Program {
    name: "ls",
    usage: "[-aAdFhlprRSt1] [PATH ...]",
    letters: "aAdFhlprRSt1",
    names: &[
        ("all", 'a'),
        ("almost-all", 'A'),
        ("directory", 'd'),
        ("classify", 'F'),
        ("human-readable", 'h'),
        ("reverse", 'r'),
        ("recursive", 'R'),
        ("color", COLOR),
    ],
    failure: 2,
};

struct Entry {
    name: String,
    is_folder: bool,
    size: u64,
    changed: SystemTime,
}

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let mut out = BufWriter::new(io::stdout().lock());
    let mut code = 0;
    let paths = if args.rest.is_empty() { vec![".".to_string()] } else { args.rest.clone() };
    let mut files = Vec::new();
    let mut folders = Vec::new();
    for path in paths {
        match std::fs::metadata(&path) {
            Ok(found) if found.is_dir() && !args.has('d') => folders.push(path),
            Ok(found) => files.push(entry(path, &found)),
            Err(error) => {
                eprintln!("ls: cannot access '{path}': {}", programs::reason(&error));
                code = 2;
            }
        }
    }
    let titles = files.len() + folders.len() > 1 || args.has('R');
    let mut separate = !files.is_empty();
    let mut result = show(&mut out, &args, files);
    folders.sort();
    folders.reverse();
    while let (Some(folder), Ok(())) = (folders.pop(), &result) {
        let entries = match read(&folder, &args) {
            Ok(entries) => entries,
            Err(error) => {
                PROGRAM.report(&folder, &error);
                code = 2;
                continue;
            }
        };
        if args.has('R') {
            let inside =
                entries.iter().filter(|entry| entry.is_folder && entry.name != "." && entry.name != "..");
            folders.extend(inside.rev().map(|entry| programs::join(&folder, &entry.name)));
        }
        if titles {
            result = writeln!(out, "{}{folder}:", if separate { "\n" } else { "" });
            separate = true;
        }
        result = result.and_then(|()| show(&mut out, &args, entries));
    }
    match result {
        Ok(()) => PROGRAM.end(out, code),
        Err(error) => PROGRAM.cannot_write(&error),
    }
}

fn entry(name: String, found: &Metadata) -> Entry {
    let changed = found.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    Entry { name, is_folder: found.is_dir(), size: found.len(), changed }
}

fn read(folder: &str, args: &programs::Args) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    if args.has('a') {
        for name in [".", ".."] {
            entries.push(entry(name.to_string(), &std::fs::metadata(programs::join(folder, name))?));
        }
    }
    for (name, _) in programs::list(folder)? {
        if !name.starts_with('.') || args.has('a') || args.has('A') {
            let found = std::fs::metadata(programs::join(folder, &name))?;
            entries.push(entry(name, &found));
        }
    }
    sort(&mut entries, args);
    Ok(entries)
}

fn sort(entries: &mut [Entry], args: &programs::Args) {
    if args.has('S') {
        entries.sort_by_key(|entry| Reverse(entry.size));
    } else if args.has('t') {
        entries.sort_by_key(|entry| Reverse(entry.changed));
    } else {
        entries.sort_by(|a, b| a.name.cmp(&b.name));
    }
    if args.has('r') {
        entries.reverse();
    }
}

fn show(out: &mut impl Write, args: &programs::Args, mut entries: Vec<Entry>) -> io::Result<()> {
    sort(&mut entries, args);
    let sizes: Vec<String> = entries
        .iter()
        .map(|entry| match entry.is_folder {
            true => "-".to_string(),
            false if args.has('h') => readable(entry.size),
            false => entry.size.to_string(),
        })
        .collect();
    let width_of_sizes = sizes.iter().map(String::len).max().unwrap_or(0);
    let colors = args.colors(COLOR);
    let is_person = io::stdout().is_terminal();
    let columns = terminal::size().filter(|_| is_person && !args.has('l') && !args.has('1'));
    if let Some((columns, _)) = columns {
        return show_columns(out, args, &entries, columns, colors);
    }
    for (entry, size) in entries.iter().zip(&sizes) {
        if args.has('l') {
            write!(out, "{} {size:>width_of_sizes$} ", if entry.is_folder { 'd' } else { '-' })?;
        }
        writeln!(out, "{}", label(entry, args, colors))?;
    }
    Ok(())
}

fn label(entry: &Entry, args: &programs::Args, colors: bool) -> String {
    let end = if entry.is_folder && (args.has('p') || args.has('F')) { "/" } else { "" };
    match entry.is_folder && colors {
        true => format!("{FOLDER}{}{PLAIN}{end}", entry.name),
        false => format!("{}{end}", entry.name),
    }
}

/// As few rows as fit, read from top to bottom.
fn show_columns(
    out: &mut impl Write,
    args: &programs::Args,
    entries: &[Entry],
    space: usize,
    colors: bool,
) -> io::Result<()> {
    const GAP: usize = 2;
    let widths: Vec<usize> = entries.iter().map(|entry| label(entry, args, false).width()).collect();
    let columns = |rows: usize| -> Vec<usize> {
        widths.chunks(rows).map(|column| column.iter().max().map_or(0, |widest| widest + GAP)).collect()
    };
    let fits = |rows: &usize| columns(*rows).iter().sum::<usize>() <= space + GAP;
    let Some(rows) = (1..=entries.len()).find(fits).or((!entries.is_empty()).then_some(entries.len())) else {
        return Ok(());
    };
    let columns = columns(rows);
    for row in 0..rows {
        for (column, width) in columns.iter().enumerate() {
            let at = column * rows + row;
            let Some(entry) = entries.get(at) else { break };
            let gap = if at + rows < entries.len() { width - widths[at] } else { 0 };
            write!(out, "{}{:gap$}", label(entry, args, colors), "")?;
        }
        writeln!(out)?;
    }
    Ok(())
}

fn readable(size: u64) -> String {
    let mut value = size as f64;
    let mut unit = "";
    for next in ["K", "M", "G"] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if unit.is_empty() || value >= 10.0 {
        format!("{}{unit}", value.ceil())
    } else {
        format!("{value:.1}{unit}")
    }
}
