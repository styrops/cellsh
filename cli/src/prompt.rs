//! The prompt for a person: colours while typing, completion with Tab, and
//! suggestions from what was typed before.

use std::borrow::Cow::{self, Borrowed, Owned};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cellsh_shell::files::{Files, absolute};
use cellsh_shell::highlight::{Kind, Language, Open};
use cellsh_shell::{BUILTINS, KEYWORDS, Shell, is_incomplete};
use rustyline::completion::{Completer, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::{CmdKind, Highlighter};
use rustyline::hint::{Hinter, HistoryHinter};
use rustyline::history::MemHistory;
use rustyline::validate::{ValidationContext, ValidationResult, Validator};
use rustyline::{CompletionType, Config, Context, Editor, Helper};

const UNKNOWN: &str = "91";
const FAINT: &str = "90";

/// Commands that take longer show how long they took.
const SLOW: Duration = Duration::from_secs(2);

/// Signs that a file name needs a backslash for.
const SPECIAL: &str = " \t\"'\\$`&|;()<>*?[]{}#!~";

/// What the prompt knows of the cell while a person types.
struct Knowledge {
    files: Files,
    folder: String,
    home: String,
    commands: BTreeSet<String>,
    variables: Vec<String>,
    colors: bool,
    suggestions: HistoryHinter,
    /// Whether the line that is typed has anything in it.
    has_text: Cell<bool>,
}

impl Knowledge {
    fn look(shell: &Shell, colors: bool) -> Self {
        let mut commands: BTreeSet<String> =
            BUILTINS.iter().chain(KEYWORDS).map(|name| name.to_string()).collect();
        commands.extend(shell.state.functions.keys().cloned());
        for folder in shell.text_or_empty("PATH").split(':') {
            commands.extend(shell.files.list(&absolute(&shell.state.folder, folder)).unwrap_or_default());
        }
        Knowledge {
            files: shell.files.clone(),
            folder: shell.state.folder.clone(),
            home: shell.text_or_empty("HOME"),
            commands,
            variables: shell.visible().into_keys().collect(),
            colors,
            suggestions: HistoryHinter::new(),
            has_text: Cell::new(false),
        }
    }

    fn is_known(&self, command: &str) -> bool {
        if command.contains('/') {
            return self.files.find(&absolute(&self.folder, command)).is_some();
        }
        // What it comes to is only known when it runs.
        self.commands.contains(command) || command.contains(['$', '`', '"', '\'', '\\', '*', '?', '['])
    }

    fn files_for(&self, typed: &str, only_folders: bool) -> Vec<Pair> {
        let (folder, start) = typed.split_at(typed.rfind('/').map_or(0, |at| at + 1));
        let place = match folder.strip_prefix("~/") {
            Some(rest) => absolute(&self.home, rest),
            None => absolute(&self.folder, folder),
        };
        let names = self.files.list(&place).unwrap_or_default().into_iter();
        // Hidden files only show if they are asked for.
        let fits =
            |name: &String| name.starts_with(start) && (start.starts_with('.') || !name.starts_with('.'));
        names
            .filter(fits)
            .filter_map(|name| {
                let is_folder = self.files.list(&absolute(&place, &name)).is_some();
                if only_folders && !is_folder {
                    return None;
                }
                let end = if is_folder { "/" } else { " " };
                Some(Pair {
                    display: format!("{name}{}", end.trim()),
                    replacement: format!("{}{}{end}", escape(folder), escape(&name)),
                })
            })
            .collect()
    }
}

fn escape(name: &str) -> String {
    let mut escaped = String::new();
    for (at, c) in name.char_indices() {
        if SPECIAL.contains(c) && !(at == 0 && name.starts_with("~/")) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// Where the last word starts, and the word without its backslashes.
fn last_word(line: &str) -> (usize, String) {
    let (mut start, mut word) = (0, String::new());
    let mut quote = None;
    let mut chars = line.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' if quote != Some('\'') => word.extend(chars.next().map(|(_, c)| c)),
            '"' | '\'' if quote == Some(c) => quote = None,
            '"' | '\'' if quote.is_none() => quote = Some(c),
            _ if quote.is_none() && " \t\n;|&()<>=".contains(c) => {
                start = at + 1;
                word.clear();
            }
            _ => word.push(c),
        }
    }
    (start, word)
}

impl Helper for Knowledge {}

impl Validator for Knowledge {
    fn validate(&self, context: &mut ValidationContext) -> rustyline::Result<ValidationResult> {
        // The next line belongs to the command too.
        let more = is_incomplete(&format!("{}\n", context.input()));
        Ok(if more { ValidationResult::Incomplete } else { ValidationResult::Valid(None) })
    }
}

impl Hinter for Knowledge {
    type Hint = String;

    fn hint(&self, line: &str, at: usize, context: &Context<'_>) -> Option<String> {
        self.has_text.set(!line.is_empty());
        if line.is_empty() || at < line.len() { None } else { self.suggestions.hint(line, at, context) }
    }
}

impl Completer for Knowledge {
    type Candidate = Pair;

    fn complete(&self, line: &str, at: usize, _: &Context<'_>) -> rustyline::Result<(usize, Vec<Pair>)> {
        let (start, word) = last_word(&line[..at]);
        if let Some(dollar) = line[start..at].rfind('$').map(|found| start + found) {
            let (sign, typed) = match line[dollar + 1..at].strip_prefix('{') {
                Some(typed) => ("${", typed),
                None => ("$", &line[dollar + 1..at]),
            };
            if typed.chars().all(|c| c.is_alphanumeric() || c == '_') {
                let end = if sign == "${" { "}" } else { "" };
                let names = self.variables.iter().filter(|name| name.starts_with(typed));
                let pair =
                    |name: &String| Pair { display: name.clone(), replacement: format!("{sign}{name}{end}") };
                return Ok((dollar, names.map(pair).collect()));
            }
        }
        let before = line[..start].trim_end_matches([' ', '\t']);
        let first = before.is_empty() || before.ends_with(['\n', ';', '|', '&', '(']);
        if first && !word.contains('/') {
            let names = self.commands.range(word.clone()..).take_while(|name| name.starts_with(&word));
            let pair =
                |name: &String| Pair { display: name.clone(), replacement: format!("{} ", escape(name)) };
            return Ok((start, names.map(pair).collect()));
        }
        let command = before.rsplit([';', '|', '&', '(', '\n']).next().unwrap_or_default();
        let only_folders = command.split_whitespace().next() == Some("cd");
        Ok((start, self.files_for(&word, only_folders)))
    }
}

impl Highlighter for Knowledge {
    fn highlight<'l>(&self, line: &'l str, _: usize) -> Cow<'l, str> {
        if !self.colors {
            return Borrowed(line);
        }
        let mut open = Open::Nothing;
        let mut colored = String::new();
        for (number, line) in line.split('\n').enumerate() {
            if number > 0 {
                colored.push('\n');
            }
            let mut last = 0;
            for (range, kind) in Language::Shell.line(line, &mut open) {
                let text = &line[range.clone()];
                let color =
                    if kind == Kind::Command && !self.is_known(text) { UNKNOWN } else { kind.color() };
                colored.push_str(&line[last..range.start]);
                colored.push_str(&paint(text, color));
                last = range.end;
            }
            colored.push_str(&line[last..]);
        }
        Owned(colored)
    }

    fn highlight_hint<'h>(&self, hint: &'h str) -> Cow<'h, str> {
        if self.colors { Owned(paint(hint, FAINT)) } else { Borrowed(hint) }
    }

    fn highlight_candidate<'c>(&self, name: &'c str, _: CompletionType) -> Cow<'c, str> {
        if self.colors && name.ends_with('/') { Owned(paint(name, "1;34")) } else { Borrowed(name) }
    }

    fn highlight_char(&self, _: &str, _: usize, kind: CmdKind) -> bool {
        self.colors && kind != CmdKind::MoveCursor
    }
}

fn paint(text: &str, color: &str) -> String {
    format!("\x1b[{color}m{text}\x1b[0m")
}

/// Parts of the prompt with their colours.
struct Line {
    plain: String,
    colored: String,
}

impl Line {
    fn add(&mut self, text: &str, color: &str) {
        self.plain.push_str(text);
        self.colored.push_str(&paint(text, color));
    }
}

/// `~/notes ❯ `, with what there is to know about the last command.
fn line(shell: &Shell, name: &str, took: Duration) -> Line {
    let mut line = Line { plain: String::new(), colored: String::new() };
    let folder = &shell.state.folder;
    let shown = match folder.strip_prefix("/home") {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => folder.clone(),
    };
    line.add(&format!("{name} "), "1;35");
    // A name could try to control the terminal.
    line.add(&shown.replace(char::is_control, "?"), "1;34");
    if !shell.files.is_writable(folder) {
        line.add(" read-only", FAINT);
    }
    if took >= SLOW {
        let seconds = took.as_secs();
        let text = if seconds < 60 {
            format!(" {seconds}s")
        } else {
            format!(" {}m{}s", seconds / 60, seconds % 60)
        };
        line.add(&text, "33");
    }
    let status = shell.state.status;
    if status != 0 {
        line.add(&format!(" ✗{status}"), "91");
    }
    line.add(" ❯", if status == 0 { "1;32" } else { "1;91" });
    line.add(" ", "0");
    line
}

/// Runs what a person types until they leave. `before_each` is called before
/// each line is typed. `waits_plainly` is set while a terminal that knows no
/// single keys waits for a line. `name` is that of a cell that lasts.
pub fn talk(
    shell: &mut Shell,
    name: Option<&str>,
    mounts: &[(String, String)],
    can_detach: bool,
    before_each: impl Fn(),
    waits_plainly: &AtomicBool,
) -> Result<i32, String> {
    shell.interactive = true;
    let config = Config::builder().completion_type(CompletionType::List).history_ignore_space(true).build();
    let history = MemHistory::with_config(&config);
    let mut editor: Editor<Knowledge, MemHistory> =
        Editor::with_history(config, history).map_err(|error| error.to_string())?;
    let is_plain = std::env::var("TERM").is_ok_and(|term| term == "dumb");
    let colors = !is_plain && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
    if !colors {
        // The programs in the cell follow it too. This cannot fail.
        let _ = shell.evaluate("export NO_COLOR=1");
    }
    welcome(name, mounts, can_detach, shell.find_program("vim").is_some(), colors);

    let mut took = Duration::ZERO;
    let mut leaving = false;
    loop {
        let start = line(shell, name.unwrap_or("cell"), took);
        took = Duration::ZERO;
        editor.set_helper(Some(Knowledge::look(shell, colors)));
        // Not after the line is typed: Ctrl-C may come before the command starts.
        before_each();
        waits_plainly.store(is_plain, Ordering::Relaxed);
        let typed = if colors {
            editor.readline(&(start.plain, start.colored))
        } else {
            editor.readline(&start.plain)
        };
        waits_plainly.store(false, Ordering::Relaxed);
        match typed {
            Ok(text) => {
                leaving = false;
                if text.trim().is_empty() {
                    continue;
                }
                // Without it there would only be nothing to find later.
                let _ = editor.add_history_entry(text.as_str());
                let begun = Instant::now();
                if let Some(status) = shell.run_line(&format!("{text}\n")) {
                    return Ok(status);
                }
                took = begun.elapsed();
            }
            Err(ReadlineError::Interrupted) => {
                let has_text = editor.helper().is_some_and(|cell| cell.has_text.get());
                if leaving && !has_text {
                    break;
                }
                leaving = !has_text;
                if leaving {
                    let text = match name {
                        Some(_) => "Press Ctrl-C again to leave. Everything is saved, except /tmp.",
                        None => "Press Ctrl-C again to leave. Files outside of mounted folders are not kept.",
                    };
                    println!("{}", if colors { paint(text, FAINT) } else { text.to_string() });
                }
            }
            // The second is a terminal that is gone.
            Err(ReadlineError::Eof | ReadlineError::Io(_)) => break,
            Err(error) => return Err(error.to_string()),
        }
    }
    let status = shell.state.status;
    Ok(shell.finish(Ok(status)))
}

fn welcome(
    cell: Option<&str>,
    mounts: &[(String, String)],
    can_detach: bool,
    has_editor: bool,
    colors: bool,
) {
    let faint = |text: &str| if colors { paint(text, FAINT) } else { text.to_string() };
    let name = if colors { paint("cellsh", "1;35") } else { "cellsh".to_string() };
    println!("{name} {}", faint(env!("CARGO_PKG_VERSION")));
    match cell {
        Some(_) => println!("{}", faint("Everything is kept except /tmp, and every command is logged")),
        None if mounts.is_empty() => {
            println!("{}", faint("Nothing is kept here. `cellsh new NAME` makes a cell that lasts"));
        }
        None => {}
    }
    for (from, to) in mounts {
        println!("{}", faint(&format!("{to} is {from}")));
    }
    let editor = if has_editor { "vim edits, " } else { "" };
    let leaving = match can_detach {
        true => "detach leaves it running, exit or Ctrl-D ends it",
        false => "exit or Ctrl-D leaves",
    };
    println!("{}", faint(&format!("Tab completes, {editor}{leaving}")));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_word_is_found() {
        assert_eq!(last_word("cat my\\ fi"), (4, "my fi".to_string()));
        assert_eq!(last_word("cat 'a b"), (4, "a b".to_string()));
        assert_eq!(last_word("a;ls x/"), (5, "x/".to_string()));
        assert_eq!(last_word("ls "), (3, String::new()));
    }
}
