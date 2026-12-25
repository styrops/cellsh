//! An editor that works like Vim. This part knows nothing of the terminal:
//! it takes keys and draws text.

mod ex;
pub mod keys;
mod normal;
mod objects;
mod screen;
mod text;

use std::collections::BTreeMap;
use std::io;
use std::rc::Rc;

use cellsh_shell::highlight::{Language, Open};
use regex::Regex;

use keys::Key;
use text::{Line, Place, first_filled, indent, is_blank, place};

/// How deep macros may call each other.
const MAX_DEPTH: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Replace,
    Visual,
    VisualLine,
    /// Typing after `:`, `/` or `?`.
    Command(char),
}

#[derive(Clone, Default)]
struct Register {
    lines: Vec<Line>,
    /// Whether it holds whole lines.
    whole: bool,
}

/// What was in some lines before a change, and after it.
struct Change {
    row: usize,
    before: Vec<Line>,
    after: Vec<Line>,
    cursor: Place,
    /// The numbers of the text before and after.
    versions: (u64, u64),
}

/// Typing in insert mode, to do it again for `3i` and `.`.
#[derive(Default)]
struct Typing {
    count: usize,
    keys: Vec<Key>,
    /// Whether it began with a new line, as `o` does.
    opened: bool,
    /// The characters that replace mode has covered.
    covered: Vec<Option<char>>,
}

struct Search {
    regex: Regex,
    forward: bool,
}

pub struct Editor {
    lines: Vec<Line>,
    cursor: Place,
    /// The column to go to on a longer line, `MAX` for its end.
    wanted: usize,
    mode: Mode,
    /// The mode before a command was typed.
    back: Mode,
    /// The other end of what is selected.
    anchor: Place,
    /// What was selected last: the mode, the anchor and the cursor.
    selected: Option<(Mode, Place, Place)>,

    /// How much the last change of a selection had: rows below and columns.
    size: (Mode, usize, usize),

    /// How many keys the command has that is being done.
    command_keys: usize,
    /// Keys of a command that is not complete.
    pending: Vec<Key>,
    /// All keys since the last command ended.
    typed: Vec<Key>,
    typing: Typing,
    /// The last change, for `.`.
    last_change: Vec<Key>,
    changes_text: bool,
    /// Whether `.` is at work.
    repeating: bool,
    depth: usize,
    /// The row where a new line was indented and nothing is typed yet.
    indented: Option<usize>,
    pasting: bool,

    registers: BTreeMap<char, Register>,
    macros: BTreeMap<char, Vec<Key>>,
    recording: Option<(char, Vec<Key>)>,
    last_macro: Option<char>,

    /// The text before the change that is being made.
    before: Option<(Vec<Line>, Place)>,
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// Counts the changes, to know if the text was saved.
    version: u64,
    versions: u64,
    saved: u64,

    command: String,
    history: Vec<String>,
    history_at: usize,
    search: Option<Search>,
    show_matches: bool,
    /// The last `f`, `t`, `F` or `T` with its character.
    find: Option<(char, char)>,
    /// The operator that waits for a search, as in `d/word`.
    waiting: Vec<Key>,

    path: Option<String>,
    language: Language,
    is_text: bool,
    /// Whether the file has nothing in it, not even an empty line.
    is_empty: bool,
    numbers: bool,
    width: usize,
    expand: bool,
    message: String,
    is_error: bool,
    quit: bool,

    top: usize,
    rows: usize,
    /// For each line, what is open where it starts. Good up to its length.
    opens: Vec<Open>,
}

impl Editor {
    pub fn new(path: Option<&str>) -> Self {
        let mut editor = Editor {
            lines: vec![Rc::from([])],
            cursor: Place::default(),
            wanted: 0,
            mode: Mode::Normal,
            back: Mode::Normal,
            anchor: Place::default(),
            selected: None,
            size: (Mode::Visual, 0, 0),
            command_keys: 0,
            pending: Vec::new(),
            typed: Vec::new(),
            typing: Typing::default(),
            last_change: Vec::new(),
            changes_text: false,
            repeating: false,
            depth: 0,
            indented: None,
            pasting: false,
            registers: BTreeMap::new(),
            macros: BTreeMap::new(),
            recording: None,
            last_macro: None,
            before: None,
            undo: Vec::new(),
            redo: Vec::new(),
            version: 0,
            versions: 0,
            saved: 0,
            command: String::new(),
            history: Vec::new(),
            history_at: 0,
            search: None,
            show_matches: true,
            find: None,
            waiting: Vec::new(),
            path: None,
            language: Language::Plain,
            is_text: true,
            is_empty: true,
            numbers: true,
            width: 4,
            expand: true,
            message: String::new(),
            is_error: false,
            quit: false,
            top: 0,
            rows: 24,
            opens: vec![Open::Nothing],
        };
        if let Some(path) = path {
            editor.load(path);
        }
        editor
    }

    pub fn has_quit(&self) -> bool {
        self.quit
    }

    /// Whether something is typed after `:`.
    pub fn is_typing_a_command(&self) -> bool {
        self.mode == Mode::Command(':')
    }

    /// The text and the place of the cursor, counted from 0.
    pub fn state(&self) -> (Vec<String>, usize, usize) {
        let lines = self.lines.iter().map(|line| line.iter().collect()).collect();
        (lines, self.cursor.row, self.cursor.col)
    }

    // Files.

    fn load(&mut self, path: &str) {
        self.path = Some(path.to_string());
        let mut found = Vec::new();
        self.is_text = true;
        match std::fs::read(path) {
            Ok(data) => {
                found = match String::from_utf8(data) {
                    Ok(text) => split(&text),
                    Err(error) => {
                        self.is_text = false;
                        split(&String::from_utf8_lossy(error.as_bytes()))
                    }
                };
                self.say(format!("\"{path}\" {} lines", found.len()));
                if !self.is_text {
                    self.fail(format!("\"{path}\" is not UTF-8 text, so it cannot be saved"));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => self.say(format!("\"{path}\" new file")),
            Err(error) => self.fail(format!("{path}: {}", crate::reason(&error))),
        }
        self.is_empty = found.is_empty();
        if self.is_empty {
            found.push(Rc::from([]));
        }
        let first: String = found[0].iter().take(100).collect();
        self.language = Language::of(path, &first);
        self.width = match self.language {
            Language::Yaml | Language::Json | Language::Markdown | Language::JavaScript => 2,
            _ => 4,
        };
        self.expand = !found.iter().any(|line| line.first() == Some(&'\t'));
        self.lines = found;
        self.opens = vec![self.first_open()];
        self.cursor = Place::default();
        self.top = 0;
        self.undo.clear();
        self.redo.clear();
        self.saved = self.version;
    }

    fn first_open(&self) -> Open {
        let starts = self.language == Language::Markdown
            && self.lines[0].iter().collect::<String>().trim_end() == "---";
        if starts { Open::Front } else { Open::Nothing }
    }

    /// Writes some lines, or all of them.
    fn save(&mut self, path: Option<&str>, rows: std::ops::Range<usize>) -> bool {
        let Some(path) = path.or(self.path.as_deref()).map(str::to_string) else {
            self.fail("No file name");
            return false;
        };
        let is_own = self.path.as_deref() == Some(&*path) || self.path.is_none();
        if !self.is_text {
            self.fail("This is not UTF-8 text. Saving would change it");
            return false;
        }
        let all = rows == (0..self.lines.len());
        let text = join(&self.lines[rows.clone()]);
        let text = if text == "\n" && self.is_empty { String::new() } else { text };
        if let Err(error) = std::fs::write(&path, &text) {
            self.fail(format!("{path}: {}", crate::reason(&error)));
            return false;
        }
        self.say(format!("\"{path}\" {} lines written", rows.len()));
        if is_own && all {
            self.saved = self.version;
            if self.path.is_none() {
                self.language = Language::of(&path, "");
                self.opens.truncate(1);
                self.path = Some(path);
            }
        }
        true
    }

    fn is_changed(&self) -> bool {
        self.version != self.saved
    }

    fn say(&mut self, message: impl Into<String>) {
        self.message = message.into();
        self.is_error = false;
    }

    fn fail(&mut self, message: impl Into<String>) {
        self.message = message.into();
        self.is_error = true;
    }

    // Changing the text. Everything goes through `splice`.

    fn splice(&mut self, rows: std::ops::Range<usize>, new: Vec<Line>) {
        self.opens.truncate(rows.start.max(1));
        self.lines.splice(rows, new);
        if self.lines.is_empty() {
            self.lines.push(Rc::from([]));
        }
        if self.opens.len() == 1 {
            self.opens[0] = self.first_open();
        }
    }

    fn set_line(&mut self, row: usize, line: Vec<char>) {
        self.splice(row..row + 1, vec![Rc::from(line)]);
    }

    fn line(&self) -> &Line {
        &self.lines[self.cursor.row]
    }

    /// Remembers the text, to undo what follows.
    fn begin(&mut self) {
        self.changes_text = true;
        if self.before.is_none() {
            self.before = Some((self.lines.clone(), self.cursor));
        }
    }

    /// Finds out what was changed and stores it as one step.
    fn finish(&mut self) {
        let Some((before, cursor)) = self.before.take() else { return };
        let same = |(a, b): &(&Line, &Line)| Rc::ptr_eq(a, b) || a == b;
        let start = before.iter().zip(&self.lines).take_while(same).count();
        if start == before.len() && start == self.lines.len() {
            return;
        }
        let most = before.len().min(self.lines.len()) - start;
        let end = before.iter().rev().zip(self.lines.iter().rev()).take(most).take_while(same).count();
        self.undo.push(Change {
            row: start,
            after: self.lines[start..self.lines.len() - end].to_vec(),
            before: before[start..before.len() - end].to_vec(),
            cursor,
            versions: (self.version, self.versions + 1),
        });
        self.redo.clear();
        self.versions += 1;
        self.version = self.versions;
    }

    fn step_back(&mut self) -> bool {
        let Some(change) = self.undo.pop() else {
            self.say("Already at oldest change");
            return false;
        };
        self.splice(change.row..change.row + change.after.len(), change.before.clone());
        let row = change.row.min(self.lines.len() - 1);
        self.cursor =
            if change.cursor.row == row { change.cursor } else { place(row, first_filled(&self.lines[row])) };
        self.come_back(&change, change.before.len());
        self.version = change.versions.0;
        self.redo.push(change);
        true
    }

    /// Goes to a change that was undone or done again.
    fn come_back(&mut self, change: &Change, size: usize) {
        let row = change.row.min(self.lines.len() - 1);
        let near = change.row.saturating_sub(1)..=change.row + size;
        self.cursor = if near.contains(&change.cursor.row) && change.cursor.row < self.lines.len() {
            change.cursor
        } else {
            place(row, first_filled(&self.lines[row]))
        };
    }

    fn step_forward(&mut self) -> bool {
        let Some(change) = self.redo.pop() else {
            self.say("Already at newest change");
            return false;
        };
        self.splice(change.row..change.row + change.before.len(), change.after.clone());
        self.come_back(&change, change.after.len());
        self.version = change.versions.1;
        self.undo.push(change);
        true
    }

    // Keys.

    pub fn press(&mut self, key: Key) {
        if self.depth == 0 {
            if let Some((_, keys)) = &mut self.recording {
                keys.push(key);
            }
            if !matches!(self.mode, Mode::Command(_)) && self.pending.is_empty() {
                self.message.clear();
            }
        }
        match key {
            Key::PasteStart => {
                self.pasting = true;
                return;
            }
            Key::PasteEnd => {
                self.pasting = false;
                return;
            }
            _ => {}
        }
        if !self.repeating {
            self.typed.push(key);
        }
        match self.mode {
            Mode::Normal | Mode::Visual | Mode::VisualLine => self.press_normal(key),
            Mode::Insert | Mode::Replace => self.press_insert(key),
            Mode::Command(start) => self.press_command(start, key),
        }
        if self.mode == Mode::Normal && self.pending.is_empty() {
            self.finish();
            let last = self.line().len().saturating_sub(1);
            self.cursor.col = self.cursor.col.min(last);
            if !self.repeating {
                let typed = std::mem::take(&mut self.typed);
                if std::mem::take(&mut self.changes_text) {
                    self.last_change = typed;
                }
            }
        }
    }

    /// Does again what the keys did.
    fn replay(&mut self, keys: &[Key]) {
        if self.depth >= MAX_DEPTH {
            return self.fail("Too many nested macros");
        }
        self.depth += 1;
        for key in keys {
            self.press(*key);
        }
        self.depth -= 1;
    }

    // Insert and replace mode.

    fn insert(&mut self, mode: Mode, count: usize, opened: bool) {
        self.begin();
        self.mode = mode;
        self.typing = Typing { count, opened, ..Typing::default() };
    }

    fn press_insert(&mut self, key: Key) {
        if key == Key::Esc || key == Key::Ctrl('[') || key == Key::Ctrl('c') {
            return self.end_insert();
        }
        if matches!(
            key,
            Key::Up | Key::Down | Key::Left | Key::Right | Key::Home | Key::End | Key::PageUp | Key::PageDown
        ) {
            self.drop_indent();
            let length = self.line().len();
            match key {
                Key::Left => self.cursor.col = self.cursor.col.saturating_sub(1),
                Key::Right => self.cursor.col = (self.cursor.col + 1).min(length),
                Key::Home => self.cursor.col = 0,
                Key::End => self.cursor.col = length,
                _ => {
                    let far =
                        if matches!(key, Key::PageUp | Key::PageDown) { self.rows.max(3) - 2 } else { 1 };
                    let up = matches!(key, Key::Up | Key::PageUp);
                    let row = if up { self.cursor.row.saturating_sub(far) } else { self.cursor.row + far };
                    self.cursor.row = row.min(self.lines.len() - 1);
                    self.cursor.col = self.cursor.col.min(self.line().len());
                }
            }
            // Only what is typed after this is done again.
            self.typing = Typing { count: 1, ..Typing::default() };
            self.set_wanted();
            return;
        }
        self.typing.keys.push(key);
        self.type_key(key);
    }

    fn type_key(&mut self, key: Key) {
        if !matches!(key, Key::Char(_) | Key::Tab | Key::Backspace) {
            // It moves the text, so what was covered is no longer there.
            self.typing.covered.clear();
        }
        let Place { row, col } = self.cursor;
        match key {
            Key::Char(c) => self.type_char(c),
            Key::Tab if self.pasting || !self.expand => self.type_char('\t'),
            Key::Tab => {
                let at = self.column(self.cursor);
                (0..self.width - at % self.width).for_each(|_| self.type_char(' '));
            }
            Key::Enter => {
                let line = Rc::clone(self.line());
                let mut left = line[..col].to_vec();
                let is_indented = self.indented.take() == Some(row);
                let lead = if self.pasting { Vec::new() } else { self.next_indent(&line[..col]) };
                if is_indented {
                    left.clear();
                }
                let mut rest = &line[col..];
                if !self.pasting {
                    // Blanks at the break go away, since the indent is new.
                    rest = &rest[indent(rest).len()..];
                }
                let mut right = lead.clone();
                right.extend(rest);
                self.splice(row..row + 1, vec![Rc::from(left), Rc::from(right)]);
                self.cursor = place(row + 1, lead.len());
                if !lead.is_empty() {
                    self.indented = Some(row + 1);
                }
            }
            Key::Backspace if self.mode == Mode::Replace => {
                let Some(covered) = self.typing.covered.pop() else {
                    self.cursor.col = col.saturating_sub(1);
                    return;
                };
                let mut line = self.line().to_vec();
                match covered {
                    Some(c) => line[col - 1] = c,
                    None => drop(line.remove(col - 1)),
                }
                self.set_line(row, line);
                self.cursor.col -= 1;
            }
            Key::Backspace => {
                self.indented = None;
                if col > 0 {
                    let mut line = self.line().to_vec();
                    if self.expand && is_blank(&line[..col]) {
                        // In an indent it goes back a whole step.
                        let left = (blank_width(&line[..col]) - 1) / self.width * self.width;
                        line.splice(..col, vec![' '; left]);
                        self.set_line(row, line);
                        self.cursor.col = left;
                    } else {
                        self.remove_before(1);
                    }
                } else if row > 0 {
                    let mut line = self.lines[row - 1].to_vec();
                    let end = line.len();
                    line.extend(self.line().iter());
                    self.splice(row - 1..row + 1, vec![Rc::from(line)]);
                    self.cursor = place(row - 1, end);
                }
            }
            Key::Delete => {
                let mut line = self.line().to_vec();
                if col < line.len() {
                    line.remove(col);
                    self.set_line(row, line);
                } else if row + 1 < self.lines.len() {
                    line.extend(self.lines[row + 1].iter());
                    self.splice(row..row + 2, vec![Rc::from(line)]);
                }
            }
            Key::Ctrl('w' | 'u') if col == 0 => self.type_key(Key::Backspace),
            Key::Ctrl('w' | 'u') => {
                self.indented = None;
                let line = &self.line()[..col];
                let lead = indent(line).len();
                let mut start = if lead < col { lead } else { 0 };
                if key == Key::Ctrl('w') {
                    let filled = line.iter().rposition(|c| text::class(*c, false) != 0);
                    start = filled.map_or(0, |last| {
                        let class = text::class(line[last], false);
                        line[..last]
                            .iter()
                            .rposition(|c| text::class(*c, false) != class)
                            .map_or(0, |at| at + 1)
                    });
                }
                self.remove_before(col - start);
            }
            Key::Ctrl('t') | Key::Ctrl('d') => {
                let before = self.line().len();
                self.shift(row..row + 1, 1, key == Key::Ctrl('t'));
                self.cursor.col = (col + self.line().len()).saturating_sub(before);
            }
            _ => {}
        }
    }

    fn remove_before(&mut self, count: usize) {
        let mut line = self.line().to_vec();
        line.drain(self.cursor.col - count..self.cursor.col);
        self.cursor.col -= count;
        self.set_line(self.cursor.row, line);
    }

    fn type_char(&mut self, c: char) {
        self.indented = None;
        let mut line = self.line().to_vec();
        let col = self.cursor.col;
        if self.mode == Mode::Replace {
            self.typing.covered.push(line.get(col).copied());
        }
        if self.mode == Mode::Replace && col < line.len() {
            line[col] = c;
        } else {
            line.insert(col, c);
        }
        self.set_line(self.cursor.row, line);
        self.cursor.col += 1;
    }

    /// An indent with nothing after it goes away.
    fn drop_indent(&mut self) {
        if let Some(row) = self.indented.take()
            && is_blank(&self.lines[row])
        {
            self.set_line(row, Vec::new());
            self.cursor.col = 0;
        }
    }

    fn end_insert(&mut self) {
        let typing = std::mem::take(&mut self.typing);
        for _ in 1..typing.count.max(1) {
            if typing.opened {
                self.drop_indent();
                self.open_line(self.cursor.row + 1);
            }
            typing.keys.iter().for_each(|key| self.type_key(*key));
        }
        self.drop_indent();
        self.mode = Mode::Normal;
        self.cursor.col = self.cursor.col.saturating_sub(1);
        self.set_wanted();
    }

    /// Adds an empty line at `row`, indented as the one it was opened from.
    fn open_line(&mut self, row: usize) {
        let lead = self.next_indent(self.line());
        let col = lead.len();
        self.indented = (col > 0).then_some(row);
        self.splice(row..row, vec![Rc::from(lead)]);
        self.cursor = place(row, col);
    }

    /// The blanks for a line after this one.
    fn next_indent(&self, line: &[char]) -> Vec<char> {
        let lead = indent(line);
        if self.expand { vec![' '; blank_width(lead)] } else { lead.to_vec() }
    }

    /// Moves lines to the right or left by steps.
    fn shift(&mut self, rows: std::ops::Range<usize>, steps: usize, right: bool) {
        for row in rows {
            let line = Rc::clone(&self.lines[row]);
            if line.is_empty() {
                continue;
            }
            let lead = indent(&line);
            let now = blank_width(lead);
            let far = steps * self.width;
            let new = if right { now + far } else { now.saturating_sub(far) };
            let mut shifted = match self.expand {
                true => vec![' '; new],
                false => [vec!['\t'; new / TAB], vec![' '; new % TAB]].concat(),
            };
            shifted.extend(&line[lead.len()..]);
            self.set_line(row, shifted);
        }
    }
}

/// How wide a tab is shown.
const TAB: usize = 8;

fn blank_width(blanks: &[char]) -> usize {
    blanks.iter().fold(0, |at, c| if *c == '\t' { at / TAB * TAB + TAB } else { at + 1 })
}

fn split(text: &str) -> Vec<Line> {
    if text.is_empty() {
        return Vec::new();
    }
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.split('\n').map(|line| line.chars().collect()).collect()
}

fn join(lines: &[Line]) -> String {
    let mut text = String::new();
    for line in lines {
        text.extend(line.iter());
        text.push('\n');
    }
    text
}
