//! What is typed after `:`, `/` and `?`.

use std::rc::Rc;

use regex::{Captures, Regex};

use super::keys::Key;
use super::normal::compile;
use super::objects::Region;
use super::text::{first_filled, place};
use super::{Editor, Mode, split};

type Result<T> = std::result::Result<T, String>;

const HELP: &str =
    "i: type  Esc: stop typing  :w save  :q leave  :q! leave without saving  u: undo  /word: search";
const UNSAVED: &str = "Not saved since the last change (add ! to go on anyway)";

impl Editor {
    pub(super) fn start_command(&mut self, start: char, text: &str) {
        self.back = self.mode;
        self.mode = Mode::Command(start);
        self.command = text.to_string();
        self.history_at = self.history.len();
        self.message.clear();
    }

    pub(super) fn press_command(&mut self, start: char, key: Key) {
        match key {
            Key::Char(c) => self.command.push(c),
            Key::Tab => self.command.push('\t'),
            Key::Ctrl('u') => self.command.clear(),
            Key::Ctrl('w') => {
                let kept = self.command.trim_end().trim_end_matches(|c: char| !c.is_whitespace()).len();
                self.command.truncate(kept);
            }
            Key::Up | Key::Down => {
                // Each entry is stored with the sign it was typed after.
                let is_same = |at: &usize| self.history[*at].starts_with(start);
                let found = if key == Key::Up {
                    (0..self.history_at).rev().find(is_same)
                } else {
                    (self.history_at + 1..self.history.len()).find(is_same)
                };
                match found {
                    Some(at) => {
                        self.history_at = at;
                        self.command = self.history[at][1..].to_string();
                    }
                    None if key == Key::Down => {
                        self.history_at = self.history.len();
                        self.command.clear();
                    }
                    None => {}
                }
            }
            Key::Backspace if self.command.pop().is_some() => {}
            Key::Backspace | Key::Esc | Key::Ctrl('c' | '[') => {
                self.mode = self.back;
                self.waiting.clear();
            }
            Key::Enter => {
                self.mode = self.back;
                let command = std::mem::take(&mut self.command);
                self.history.push(format!("{start}{command}"));
                if start == ':' {
                    self.execute(&command);
                    // `.` does not repeat these.
                    self.changes_text = false;
                    return;
                }
                let (pattern, _) = until(&command, start);
                let is_set = match &mut self.search {
                    Some(search) if pattern.is_empty() => {
                        search.forward = start == '/';
                        true
                    }
                    _ => self.set_search(&pattern, start == '/'),
                };
                if is_set {
                    self.go_on();
                } else {
                    self.waiting.clear();
                }
            }
            _ => {}
        }
    }

    pub(super) fn execute(&mut self, command: &str) {
        if let Err(message) = self.run(command) {
            self.fail(message);
        }
        self.cursor.row = self.cursor.row.min(self.lines.len() - 1);
        self.set_wanted();
    }

    fn run(&mut self, command: &str) -> Result<()> {
        let command = command.trim_start_matches([':', ' ']);
        let (range, rest) = self.range(command)?;
        let rest = rest.trim_start();
        let letters = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
        let (name, mut rest) = rest.split_at(letters);
        let here = range.unwrap_or((self.cursor.row, self.cursor.row));
        let all = range.unwrap_or((0, self.lines.len() - 1));
        // `s/a/b/` and `g/a/d` need no space, so others may start with them.
        if name.is_empty()
            && let Some(sign @ ('<' | '>')) = rest.chars().next()
        {
            self.begin();
            let steps = rest.chars().take_while(|c| *c == sign).count();
            self.shift(here.0..here.1 + 1, steps, sign == '>');
            self.cursor = place(here.1, first_filled(&self.lines[here.1]));
            return Ok(());
        }
        if name.is_empty() && !rest.is_empty() {
            return Err(match rest.starts_with('!') {
                true => "An editor in a cell cannot start programs".to_string(),
                false => format!("There is no command {rest}"),
            });
        }
        let bang = rest.starts_with('!');
        if bang {
            rest = &rest[1..];
        }
        let argument = Some(rest.trim()).filter(|text| !text.is_empty());
        let whole = |(first, last): (usize, usize)| Region {
            start: place(first, 0),
            end: place(last, 0),
            whole: true,
        };
        match name {
            "" => {
                if range.is_some() {
                    self.cursor = place(here.1, first_filled(&self.lines[here.1]));
                }
            }
            "w" | "write" => {
                if let Some(path) = argument.filter(|path| Some(*path) != self.path.as_deref())
                    && !bang
                    && std::fs::metadata(path).is_ok()
                {
                    return Err(format!("{path} exists (add ! to replace it)"));
                }
                self.save(argument, all.0..all.1 + 1);
            }
            "wq" | "wqa" | "wqall" | "x" | "xa" | "xall" | "xit" | "exit" => {
                let must = name.starts_with('w') || self.is_changed() || argument.is_some();
                self.quit = !must || self.save(argument, 0..self.lines.len());
            }
            "wa" | "wall" => {
                self.save(None, 0..self.lines.len());
            }
            "q" | "quit" | "qa" | "qall" => {
                if self.is_changed() && !bang {
                    return Err(UNSAVED.to_string());
                }
                self.quit = true;
            }
            "e" | "edit" => {
                if self.is_changed() && !bang {
                    return Err(UNSAVED.to_string());
                }
                let path = argument.map(str::to_string).or(self.path.clone()).ok_or("No file name")?;
                self.load(&path);
            }
            "r" | "read" => {
                let path = argument.ok_or("No file name")?;
                let data =
                    std::fs::read(path).map_err(|error| format!("{path}: {}", crate::reason(&error)))?;
                let text = String::from_utf8(data).map_err(|_| format!("{path} is not UTF-8 text"))?;
                self.begin();
                self.splice(here.1 + 1..here.1 + 1, split(&text));
                self.cursor = place((here.1 + 1).min(self.lines.len() - 1), 0);
            }
            "d" | "delete" => {
                self.begin();
                self.delete(whole(here), argument.and_then(|name| name.chars().next()));
            }
            "y" | "yank" => {
                let taken = self.take(whole(here));
                self.store(argument.and_then(|name| name.chars().next()), taken, true);
            }
            "j" | "join" => {
                let count = if here.0 == here.1 { 2 } else { here.1 - here.0 + 1 };
                self.begin();
                self.join_lines(here.0, count, !bang);
                self.cursor.col = first_filled(self.line());
            }
            "s" | "substitute" => self.substitute(here, rest)?,
            "g" | "global" | "v" | "vglobal" => self.global(all, rest, bang || name.starts_with('v'))?,
            "noh" | "nohl" | "nohlsearch" => self.show_matches = false,
            "u" | "undo" => {
                self.step_back();
            }
            "red" | "redo" => {
                self.step_forward();
            }
            "se" | "set" => self.set(argument.unwrap_or_default())?,
            "h" | "help" => self.say(HELP),
            _ => return Err(format!("There is no command {name}")),
        }
        Ok(())
    }

    /// Reads the lines a command is for: the first and the last.
    fn range<'a>(&self, text: &'a str) -> Result<(Option<(usize, usize)>, &'a str)> {
        if let Some(rest) = text.strip_prefix('%') {
            return Ok((Some((0, self.lines.len() - 1)), rest));
        }
        let (first, mut rest) = self.address(text)?;
        let Some(first) = first.or(rest.starts_with(',').then_some(self.cursor.row as i64)) else {
            return Ok((None, rest));
        };
        let mut last = first;
        if let Some(after) = rest.strip_prefix([',', ';']) {
            let (found, after) = self.address(after)?;
            last = found.unwrap_or(self.cursor.row as i64);
            rest = after;
        }
        let (first, last) = (first.min(last), first.max(last));
        if first < -1 || last >= self.lines.len() as i64 {
            return Err("There is no such line".to_string());
        }
        // Line 0 means before the first one.
        Ok((Some((first.max(0) as usize, last.max(0) as usize)), rest))
    }

    fn address<'a>(&self, text: &'a str) -> Result<(Option<i64>, &'a str)> {
        let text = text.trim_start();
        let digits = |text: &str| text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
        let number = |text: &str| text.parse::<i64>().map_err(|_| "There is no such line".to_string());
        let (mut row, mut rest) = (None, text);
        let length = digits(text);
        if length > 0 {
            (row, rest) = (Some(number(&text[..length])? - 1), &text[length..]);
        } else if let Some(after) = text.strip_prefix('.') {
            (row, rest) = (Some(self.cursor.row as i64), after);
        } else if let Some(after) = text.strip_prefix('$') {
            (row, rest) = (Some(self.lines.len() as i64 - 1), after);
        } else if let Some(after) = text.strip_prefix('\'') {
            let (_, anchor, cursor) = self.selected.ok_or("Nothing was selected")?;
            row = Some(match after.chars().next() {
                Some('<') => anchor.min(cursor).row as i64,
                Some('>') => anchor.max(cursor).row as i64,
                _ => return Err("There are no marks but '< and '>".to_string()),
            });
            rest = &after[1..];
        }
        while let Some(sign) = rest.chars().next().filter(|c| "+-".contains(*c)) {
            let length = digits(&rest[1..]);
            let far = if length == 0 { 1 } else { number(&rest[1..1 + length])? };
            let from = row.unwrap_or(self.cursor.row as i64);
            row = Some(if sign == '+' { from + far } else { from - far });
            rest = &rest[1 + length..];
        }
        Ok((row, rest))
    }

    /// The pattern, or the last one if it is empty.
    fn pattern(&mut self, pattern: &str, ignore_case: bool) -> Result<Regex> {
        if pattern.is_empty() {
            return self
                .search
                .as_ref()
                .map(|search| search.regex.clone())
                .ok_or("No pattern to search for".into());
        }
        let regex = compile(pattern, ignore_case)?;
        self.set_search(pattern, true);
        Ok(regex)
    }

    fn substitute(&mut self, (first, last): (usize, usize), rest: &str) -> Result<()> {
        let Some(mark) = rest.chars().next().filter(|c| !c.is_whitespace()) else {
            return Err("Write it as :s/old/new/".to_string());
        };
        let (pattern, rest) = until(&rest[mark.len_utf8()..], mark);
        let (replacement, flags) = until(rest, mark);
        let flags = flags.trim();
        if let Some(flag) = flags.chars().find(|c| !"giIne&".contains(*c)) {
            return Err(format!("There is no flag {flag} here"));
        }
        let regex = self.pattern(&pattern, flags.contains('i'))?;
        self.begin();
        let (mut count, mut rows, mut row) = (0, 0, first);
        let mut end = last + 1;
        while row < end {
            let text: String = self.lines[row].iter().collect();
            let (new, found) = replace(&regex, &text, &replacement, flags.contains('g'));
            count += found;
            rows += usize::from(found > 0);
            if found > 0 && !flags.contains('n') {
                let lines: Vec<Rc<[char]>> = new.split('\n').map(|line| line.chars().collect()).collect();
                let added = lines.len() - 1;
                self.splice(row..row + 1, lines);
                row += added;
                end += added;
                self.cursor = place(row, first_filled(&self.lines[row]));
            }
            row += 1;
        }
        if count == 0 && !flags.contains('e') {
            return Err(format!("Pattern not found: {pattern}"));
        }
        self.show_matches = flags.contains('n');
        self.say(format!("{count} substitutions on {rows} lines"));
        Ok(())
    }

    fn global(&mut self, (first, last): (usize, usize), rest: &str, not: bool) -> Result<()> {
        let Some(mark) = rest.chars().next().filter(|c| !c.is_whitespace()) else {
            return Err("Write it as :g/word/d".to_string());
        };
        let (pattern, command) = until(&rest[mark.len_utf8()..], mark);
        let command = command.trim();
        let does = command.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or_default();
        if !["d", "delete", "s", "substitute", "j", "join"].contains(&does) {
            return Err("After :g only d, s and j are supported".to_string());
        }
        let regex = self.pattern(&pattern, false)?;
        let is_found = |row: &usize| regex.is_match(&self.lines[*row].iter().collect::<String>()) != not;
        let rows: Vec<usize> = (first..=last).filter(is_found).collect();
        if rows.is_empty() {
            return Err(format!("Pattern not found: {pattern}"));
        }
        self.begin();
        // Each command may move the lines after it.
        let mut moved = 0;
        for row in rows {
            let Ok(row) = usize::try_from(row as i64 + moved) else { continue };
            let before = self.lines.len() as i64;
            self.cursor = place(row.min(self.lines.len() - 1), 0);
            // A line where nothing is to be replaced is no error.
            let result = self.run(command);
            if !does.starts_with('s') {
                result?;
            }
            moved += self.lines.len() as i64 - before;
        }
        self.message.clear();
        Ok(())
    }

    fn set(&mut self, options: &str) -> Result<()> {
        for option in options.split_whitespace() {
            let (name, value) = option.split_once('=').unwrap_or((option, ""));
            let (name, on) = name.strip_prefix("no").map_or((name, true), |name| (name, false));
            match name {
                "number" | "nu" => self.numbers = on,
                "expandtab" | "et" => self.expand = on,
                "hlsearch" | "hls" => self.show_matches = on,
                "shiftwidth" | "sw" => {
                    let width = value.parse().ok().filter(|width| (1..=16).contains(width));
                    self.width = width.ok_or("Write a number from 1 to 16, as in :set sw=4")?;
                }
                _ => {
                    return Err(format!(
                        "There is no option {option}. There are: number, expandtab, hlsearch, sw=4"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Splits at the next `mark`, which a backslash makes plain.
fn until(text: &str, mark: char) -> (String, &str) {
    let mut part = String::new();
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        if c == mark {
            return (part, &text[at + c.len_utf8()..]);
        }
        if c == '\\'
            && let Some((_, next)) = chars.next()
        {
            if next != mark {
                part.push('\\');
            }
            part.push(next);
            continue;
        }
        part.push(c);
    }
    (part, "")
}

/// The text with replacements, and how many there were.
fn replace(regex: &Regex, text: &str, with: &str, all: bool) -> (String, usize) {
    let mut result = String::new();
    let (mut last, mut count) = (0, 0);
    for found in regex.captures_iter(text) {
        let Some(whole) = found.get(0) else { continue };
        if count > 0 && whole.is_empty() && whole.start() == text.len() {
            break;
        }
        result.push_str(&text[last..whole.start()]);
        expand(&found, with, &mut result);
        last = whole.end();
        count += 1;
        if !all {
            break;
        }
    }
    result.push_str(&text[last..]);
    (result, count)
}

fn expand(found: &Captures, with: &str, result: &mut String) {
    let group = |number: usize| found.get(number).map_or("", |part| part.as_str());
    let mut chars = with.chars();
    while let Some(c) = chars.next() {
        match c {
            '&' => result.push_str(group(0)),
            '\\' => match chars.next() {
                Some(digit @ '0'..='9') => result.push_str(group(digit as usize - '0' as usize)),
                Some('r' | 'n') => result.push('\n'),
                Some('t') => result.push('\t'),
                Some(c) => result.push(c),
                None => result.push('\\'),
            },
            _ => result.push(c),
        }
    }
}
