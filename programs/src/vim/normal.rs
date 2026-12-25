//! The commands of normal and visual mode.

use std::rc::Rc;

use regex::RegexBuilder;

use super::keys::Key;
use super::objects::Region;
use super::text::{Line, Place, Walker, class, first_filled, indent, is_blank, place};
use super::{Editor, Mode, Register, Search, TAB};
use crate::pattern::translate;

/// What came of the keys so far.
pub enum Outcome {
    Done,
    /// It takes more keys.
    More,
    /// They mean nothing here.
    Failed,
}

use Outcome::{Done, Failed, More};

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    /// The character at the end does not belong to it.
    Exclusive,
    Inclusive,
    Lines,
}

struct Move {
    to: Place,
    shape: Shape,
    /// The column to remember for `j` and `k`, unless it is where it went.
    wanted: Option<usize>,
}

/// The rest of the keys, and what was said before the command.
struct Input<'a> {
    keys: &'a [Key],
    count: Option<usize>,
    register: Option<char>,
}

impl Input<'_> {
    fn next(&mut self) -> Option<Key> {
        let (key, rest) = self.keys.split_first()?;
        self.keys = rest;
        Some(*key)
    }

    /// Reads a count and multiplies it with the one before.
    fn read_count(&mut self) {
        let mut count: Option<usize> = None;
        while let Some(Key::Char(c @ '0'..='9')) = self.keys.first()
            && (*c != '0' || count.is_some())
        {
            let digit = *c as usize - '0' as usize;
            count = Some(count.unwrap_or(0).saturating_mul(10).saturating_add(digit).min(99_999));
            self.keys = &self.keys[1..];
        }
        if let Some(count) = count {
            self.count = Some(self.count.unwrap_or(1).saturating_mul(count).min(99_999));
        }
    }

    fn count(&self) -> usize {
        self.count.unwrap_or(1)
    }
}

/// `None` for more keys, or a motion that may have failed.
type Found = Option<Option<Move>>;

impl Editor {
    pub(super) fn press_normal(&mut self, key: Key) {
        // The command may press keys itself, so nothing may be left here.
        let mut keys = std::mem::take(&mut self.pending);
        keys.push(key);
        self.command_keys = keys.len();
        match self.interpret(&keys) {
            Done | Failed => {}
            More => self.pending = keys,
        }
    }

    fn interpret(&mut self, keys: &[Key]) -> Outcome {
        let mut input = Input { keys, count: None, register: None };
        input.read_count();
        if input.keys.first() == Some(&Key::Char('"')) {
            input.next();
            match input.next() {
                Some(Key::Char(name)) => input.register = Some(name),
                Some(_) => return Failed,
                None => return More,
            }
            input.read_count();
        }
        let Some(key) = input.next() else { return More };
        if self.mode == Mode::Normal { self.normal(key, &mut input) } else { self.visual(key, &mut input) }
    }

    fn normal(&mut self, key: Key, input: &mut Input) -> Outcome {
        let count = input.count();
        let row = self.cursor.row;
        let alias = |keys: &'static [Key]| Some(keys);
        let same_as = match key {
            Key::Char('x') | Key::Delete => alias(&[Key::Char('d'), Key::Char('l')]),
            Key::Char('X') => alias(&[Key::Char('d'), Key::Char('h')]),
            Key::Char('D') => alias(&[Key::Char('d'), Key::Char('$')]),
            Key::Char('C') => alias(&[Key::Char('c'), Key::Char('$')]),
            Key::Char('s') => alias(&[Key::Char('c'), Key::Char('l')]),
            Key::Char('S') => alias(&[Key::Char('c'), Key::Char('c')]),
            Key::Char('Y') => alias(&[Key::Char('y'), Key::Char('y')]),
            _ => None,
        };
        if let Some(keys) = same_as {
            let mut input = Input { keys: &keys[1..], count: input.count, register: input.register };
            // On an empty line there is nothing to remove, but typing starts.
            if keys == [Key::Char('c'), Key::Char('l')] && self.line().is_empty() {
                self.insert(Mode::Insert, 1, false);
                return Done;
            }
            let Key::Char(operator) = keys[0] else { return Failed };
            return self.operator(operator, &mut input);
        }
        match key {
            Key::Char(operator @ ('d' | 'c' | 'y' | '<' | '>')) => return self.operator(operator, input),
            Key::Char(c @ ('i' | 'a' | 'I' | 'A')) => {
                self.cursor.col = match c {
                    'i' => self.cursor.col,
                    'a' => (self.cursor.col + 1).min(self.line().len()),
                    'I' => indent(self.line()).len(),
                    _ => self.line().len(),
                };
                self.insert(Mode::Insert, count, false);
            }
            Key::Char(c @ ('o' | 'O')) => {
                self.insert(Mode::Insert, count, true);
                self.open_line(if c == 'o' { row + 1 } else { row });
            }
            Key::Char('R') => self.insert(Mode::Replace, count, false),
            Key::Char('r') => {
                let c = match input.next() {
                    Some(Key::Char(c)) => c,
                    Some(Key::Tab) => '\t',
                    Some(Key::Enter) => '\n',
                    Some(_) => return Failed,
                    None => return More,
                };
                let col = self.cursor.col;
                if col + count > self.line().len() {
                    return Failed;
                }
                self.begin();
                let mut line = self.line().to_vec();
                if c == '\n' {
                    line.drain(col..col + count);
                    self.set_line(row, line);
                    self.type_key(Key::Enter);
                    self.drop_indent();
                    self.cursor.col = self.cursor.col.saturating_sub(1);
                } else {
                    line[col..col + count].fill(c);
                    self.set_line(row, line);
                    self.cursor.col += count - 1;
                }
                self.set_wanted();
            }
            Key::Char('~') => {
                if self.line().is_empty() {
                    return Failed;
                }
                self.begin();
                let start = self.cursor;
                let end = place(row, (start.col + count).min(self.line().len()));
                self.change_case(Region { start, end, whole: false }, '~');
                self.cursor.col = end.col;
                self.set_wanted();
            }
            Key::Char('J') => {
                if row + 1 >= self.lines.len() && count <= 2 {
                    return Failed;
                }
                self.begin();
                self.join_lines(row, count.max(2), true);
            }
            Key::Char(c @ ('p' | 'P')) => return self.put(input.register, count, c == 'p'),
            Key::Char('u') => {
                for _ in 0..count {
                    if !self.step_back() {
                        break;
                    }
                }
                self.set_wanted();
            }
            Key::Ctrl('r') => {
                for _ in 0..count {
                    if !self.step_forward() {
                        break;
                    }
                }
                self.set_wanted();
            }
            Key::Char('.') => self.repeat(input.count),
            Key::Char(c @ ('v' | 'V')) => {
                self.mode = if c == 'v' { Mode::Visual } else { Mode::VisualLine };
                self.anchor = self.cursor;
            }
            Key::Reselect => self.reselect(),
            Key::Char('q') => {
                if let Some((name, mut keys)) = self.recording.take() {
                    // Without the `q` that ended it.
                    keys.pop();
                    self.macros.insert(name, keys);
                    return Done;
                }
                match input.next() {
                    Some(Key::Char(name)) if name.is_ascii_alphanumeric() && self.depth == 0 => {
                        self.recording = Some((name, Vec::new()));
                    }
                    Some(_) => return Failed,
                    None => return More,
                }
            }
            Key::Char('@') => {
                let name = match input.next() {
                    Some(Key::Char('@')) => self.last_macro,
                    Some(Key::Char(name)) => Some(name),
                    Some(_) => None,
                    None => return More,
                };
                let Some(keys) = name.and_then(|name| self.macros.get(&name).cloned()) else { return Failed };
                self.last_macro = name;
                self.typed.clear();
                for _ in 0..count {
                    self.replay(&keys);
                }
            }
            Key::Char('Z') => match input.next() {
                Some(Key::Char('Z')) => self.execute("x"),
                Some(Key::Char('Q')) => self.quit = true,
                Some(_) => return Failed,
                None => return More,
            },
            Key::Char(':') => {
                let range = match input.count {
                    Some(1) => ".".to_string(),
                    Some(count) => format!(".,.+{}", count - 1),
                    None => String::new(),
                };
                self.start_command(':', &range);
            }
            Key::Char('g') => {
                let mut rest = Input { keys: input.keys, count: input.count, register: input.register };
                match rest.next() {
                    Some(Key::Char(c @ ('~' | 'u' | 'U'))) => return self.operator(c, &mut rest),
                    Some(Key::Char('J')) => {
                        if row + 1 >= self.lines.len() {
                            return Failed;
                        }
                        self.begin();
                        self.join_lines(row, count.max(2), false);
                    }
                    Some(Key::Char('v')) => {
                        let Some((mode, anchor, cursor)) = self.selected else { return Failed };
                        self.mode = mode;
                        (self.anchor, self.cursor) = (self.clip(anchor), self.clip(cursor));
                    }
                    Some(_) => return self.go(key, input),
                    None => return More,
                }
            }
            Key::Ctrl('g') => {
                let name = self.path.as_deref().unwrap_or("[No Name]");
                let changed = if self.is_changed() { " (changed)" } else { "" };
                self.say(format!("\"{name}\"{changed} line {} of {}", row + 1, self.lines.len()));
            }
            Key::Ctrl('c') => self.say("Type :q to leave, or :q! to leave without saving"),
            Key::Esc => {}
            _ => return self.scroll(key, input),
        }
        Done
    }

    fn clip(&self, at: Place) -> Place {
        let row = at.row.min(self.lines.len() - 1);
        place(row, at.col.min(self.lines[row].len().saturating_sub(1)))
    }

    /// Commands that move the window, and then all motions.
    fn scroll(&mut self, key: Key, input: &mut Input) -> Outcome {
        let last = self.lines.len() - 1;
        let half = (self.rows / 2).max(1);
        let page = self.rows.saturating_sub(2).max(1);
        let count = input.count();
        match key {
            Key::Ctrl('d')
            | Key::Ctrl('u')
            | Key::Ctrl('f')
            | Key::Ctrl('b')
            | Key::PageUp
            | Key::PageDown => {
                let far = if matches!(key, Key::Ctrl('d' | 'u')) {
                    input.count.unwrap_or(half)
                } else {
                    page * count
                };
                let up = matches!(key, Key::Ctrl('u' | 'b') | Key::PageUp);
                let row = self.cursor.row;
                if up && row == 0 || !up && row == last {
                    return Failed;
                }
                let moved = |at: usize| if up { at.saturating_sub(far) } else { (at + far).min(last) };
                self.top = moved(self.top);
                self.cursor.row = moved(row);
                self.cursor.col = first_filled(self.line());
                self.set_wanted();
            }
            Key::Ctrl('e') => {
                self.top = (self.top + count).min(last);
                if self.cursor.row < self.top {
                    self.move_row(self.top);
                }
            }
            Key::Ctrl('y') => {
                self.top = self.top.saturating_sub(count);
                if self.cursor.row >= self.top + self.rows {
                    self.move_row(self.top + self.rows - 1);
                }
            }
            Key::Char('z') => {
                let above = match input.next() {
                    Some(Key::Char('z' | '.')) => self.rows / 2,
                    Some(Key::Char('t') | Key::Enter) => 0,
                    Some(Key::Char('b' | '-')) => self.rows.saturating_sub(1),
                    Some(_) => return Failed,
                    None => return More,
                };
                self.top = self.cursor.row.saturating_sub(above);
            }
            _ => return self.go(key, input),
        }
        Done
    }

    /// Goes to a row and stays in the column that is wanted.
    fn move_row(&mut self, row: usize) {
        self.cursor = place(row, self.col_at(row, self.wanted));
    }

    fn go(&mut self, key: Key, input: &mut Input) -> Outcome {
        if let Key::Char(start @ ('/' | '?')) = key {
            self.waiting = input.count.map(digits).unwrap_or_default();
            self.start_command(start, "");
            return Done;
        }
        let found = match self.motion(key, input, None) {
            None => return More,
            Some(None) => return Failed,
            Some(Some(found)) => found,
        };
        self.cursor = found.to;
        match found.wanted {
            Some(wanted) => self.wanted = wanted,
            None => self.set_wanted(),
        }
        if self.mode != Mode::Normal && key == Key::Char('$') {
            // The end of the line is selected too.
            self.cursor.col = self.line().len();
        }
        Done
    }

    /// Does the last change again.
    fn repeat(&mut self, count: Option<usize>) {
        let mut keys = self.last_change.clone();
        if let Some(count) = count
            && keys.first() != Some(&Key::Reselect)
        {
            // A new count takes the place of the old one.
            let old = keys.iter().take_while(|key| matches!(key, Key::Char('0'..='9'))).count();
            keys.splice(..old, digits(count));
            self.last_change = keys.clone();
        }
        let was = std::mem::replace(&mut self.repeating, true);
        self.replay(&keys);
        self.repeating = was;
        self.changes_text = false;
        self.typed.clear();
    }

    // Visual mode.

    /// Selects as much text as the last change of a selection did.
    fn reselect(&mut self) {
        let (mode, rows, cols) = self.size;
        let row = (self.cursor.row + rows).min(self.lines.len() - 1);
        self.mode = mode;
        self.anchor = self.cursor;
        let col = if rows == 0 { self.cursor.col.saturating_add(cols) } else { cols };
        self.cursor = place(row, col.min(self.lines[row].len()));
    }

    /// Remembers how much is selected, for `.`.
    fn keep_size(&mut self, first: Place, last: Place) {
        if self.repeating {
            return;
        }
        let cols = if self.wanted == usize::MAX || last.col >= self.lines[last.row].len().max(1) {
            usize::MAX
        } else if first.row == last.row {
            last.col - first.col
        } else {
            last.col
        };
        self.size = (self.mode, last.row - first.row, cols);
        let from = self.typed.len().saturating_sub(self.command_keys);
        self.typed.splice(..from, [Key::Reselect]);
    }

    fn visual(&mut self, key: Key, input: &mut Input) -> Outcome {
        let (first, last) = (self.anchor.min(self.cursor), self.anchor.max(self.cursor));
        let mut whole = self.mode == Mode::VisualLine;
        let mut operator = None;
        let changes = matches!(key, Key::Char(c) if "rJpPdxcs<>~uUXDSRC".contains(c)) || key == Key::Delete;
        if changes && (key != Key::Char('r') || !input.keys.is_empty()) {
            self.keep_size(first, last);
        }
        match key {
            Key::Esc | Key::Ctrl('c') => {
                self.end_visual();
                self.cursor = self.clip(self.cursor);
                return Done;
            }
            Key::Char(c @ ('v' | 'V')) => {
                let mode = if c == 'v' { Mode::Visual } else { Mode::VisualLine };
                if self.mode == mode {
                    self.end_visual();
                } else {
                    self.mode = mode;
                }
                return Done;
            }
            Key::Char('o' | 'O') => {
                std::mem::swap(&mut self.anchor, &mut self.cursor);
                self.set_wanted();
                return Done;
            }
            Key::Char(around @ ('i' | 'a')) => {
                let Some(key) = input.next() else { return More };
                let Key::Char(name) = key else { return Failed };
                let Some(region) = self.object(around == 'a', name, input.count()) else { return Failed };
                if !region.whole && region.start == region.end && !matches!(name, 'w' | 'W') {
                    return Failed;
                }
                self.anchor = region.start;
                if region.whole {
                    self.mode = Mode::VisualLine;
                    self.cursor = region.end;
                } else {
                    let mut walker = Walker { lines: &self.lines, at: region.end, big: false };
                    if region.end > region.start {
                        walker.step_back();
                    }
                    self.cursor = walker.at;
                }
                self.set_wanted();
                return Done;
            }
            Key::Char(':') => {
                self.end_visual();
                self.start_command(':', "'<,'>");
                return Done;
            }
            Key::Char('r') => {
                let c = match input.next() {
                    Some(Key::Char(c)) => c,
                    Some(_) => return Failed,
                    None => return More,
                };
                self.begin();
                let region = self.selection(first, last, whole);
                self.replace_in(region, |_| c);
                self.end_visual();
                self.cursor = first;
                self.set_wanted();
                return Done;
            }
            Key::Char('J') => {
                self.end_visual();
                if first.row + 1 == self.lines.len() {
                    self.cursor = if whole { place(first.row, 0) } else { first };
                    return Failed;
                }
                self.begin();
                self.join_lines(first.row, (last.row - first.row + 1).max(2), true);
                return Done;
            }
            Key::Char('p' | 'P') => {
                let Some(register) = self.registers.get(&input.register.unwrap_or('"')).cloned() else {
                    self.end_visual();
                    return Failed;
                };
                self.begin();
                let region = self.selection(first, last, whole);
                let was_all = first.row == 0 && last.row + 1 == self.lines.len();
                self.end_visual();
                self.delete(region, None);
                let removed = self.registers.get(&'"').cloned();
                let row = first.row;
                if whole || register.whole {
                    let all = std::iter::repeat_n(&register.lines, input.count()).flatten().cloned();
                    let mut new: Vec<Line> = all.collect();
                    let at = if whole {
                        // The text gets lines of its own.
                        self.splice(row..row + usize::from(was_all), new);
                        row
                    } else {
                        let line = Rc::clone(&self.lines[row]);
                        new.insert(0, Line::from(&line[..first.col]));
                        new.push(Line::from(&line[first.col..]));
                        self.splice(row..row + 1, new);
                        row + 1
                    };
                    self.cursor = place(at, first_filled(&self.lines[at]));
                    self.set_wanted();
                } else {
                    self.cursor = first;
                    self.registers.insert('"', register);
                    self.put(None, input.count(), false);
                }
                if let Some(removed) = removed {
                    self.registers.insert('"', removed);
                }
                return Done;
            }
            Key::Char('d' | 'x') | Key::Delete => operator = Some('d'),
            Key::Char('c' | 's') => operator = Some('c'),
            Key::Char(c @ ('y' | '<' | '>' | '~' | 'u' | 'U')) => operator = Some(c),
            Key::Char('X' | 'D') => (operator, whole) = (Some('d'), true),
            Key::Char('S' | 'R' | 'C') => (operator, whole) = (Some('c'), true),
            Key::Char('Y') => (operator, whole) = (Some('y'), true),
            _ => {}
        }
        let Some(operator) = operator else { return self.scroll(key, input) };
        let region = self.selection(first, last, whole);
        self.end_visual();
        self.cursor = first;
        let from = if whole { region.start } else { first };
        self.apply(operator, region, from, input.register, input.count());
        Done
    }

    fn end_visual(&mut self) {
        self.selected = Some((self.mode, self.anchor, self.cursor));
        self.mode = Mode::Normal;
    }

    fn selection(&self, first: Place, last: Place, whole: bool) -> Region {
        if whole {
            return Region { start: place(first.row, 0), end: place(last.row, 0), whole };
        }
        let length = self.lines[last.row].len();
        let end = if last.col < length {
            place(last.row, last.col + 1)
        } else if last.row + 1 < self.lines.len() {
            place(last.row + 1, 0)
        } else {
            place(last.row, length)
        };
        Region { start: first, end, whole }
    }

    // Operators.

    fn operator(&mut self, operator: char, input: &mut Input) -> Outcome {
        input.read_count();
        let row = self.cursor.row;
        let last = self.lines.len() - 1;
        let Some(key) = input.next() else { return More };
        let is_double = key == Key::Char(operator)
            || matches!(operator, 'u' | 'U' | '~') && key == Key::Char('g') && {
                match input.keys.first() {
                    None => return More,
                    Some(key) => *key == Key::Char(operator),
                }
            };
        let from = self.cursor;
        if is_double {
            let count = input.count();
            if count > 1 && row == last {
                return Failed;
            }
            let end = (row + count - 1).min(last);
            let region = Region { start: place(row, 0), end: place(end, 0), whole: true };
            self.apply(operator, region, from, input.register, 1);
            return Done;
        }
        if let Key::Char(around @ ('i' | 'a')) = key {
            let Some(key) = input.next() else { return More };
            let Key::Char(name) = key else { return Failed };
            let Some(region) = self.object(around == 'a', name, input.count()) else { return Failed };
            let region = self.adjust(operator, region, matches!(name, 'w' | 'W'));
            self.apply(operator, region, region.start, input.register, 1);
            return Done;
        }
        if let Key::Char(start @ ('/' | '?')) = key {
            // It goes on as `dn` when the pattern is known.
            self.waiting = input.register.map_or(Vec::new(), |name| vec![Key::Char('"'), Key::Char(name)]);
            self.waiting.extend(input.count.map(digits).unwrap_or_default());
            if matches!(operator, 'u' | 'U' | '~') {
                self.waiting.push(Key::Char('g'));
            }
            self.waiting.push(Key::Char(operator));
            self.start_command(start, "");
            return Done;
        }
        let found = match self.motion(key, input, Some(operator)) {
            None => return More,
            Some(None) => return Failed,
            Some(Some(found)) => found,
        };
        let (start, mut end) = (from.min(found.to), from.max(found.to));
        let whole = found.shape == Shape::Lines;
        let inclusive = found.shape == Shape::Inclusive;
        if inclusive {
            end.col = (end.col + 1).min(self.lines[end.row].len());
        }
        let region = self.adjust(operator, Region { start, end, whole }, inclusive);
        self.apply(operator, region, start, input.register, 1);
        Done
    }

    /// The cases where a part of the text becomes whole lines.
    fn adjust(&self, operator: char, mut region: Region, inclusive: bool) -> Region {
        if region.whole || region.start.row == region.end.row {
            return region;
        }
        let starts_line = region.start.col <= indent(&self.lines[region.start.row]).len();
        if !inclusive && region.end.col == 0 {
            region.end = place(region.end.row - 1, self.lines[region.end.row - 1].len());
            region.whole = starts_line;
        }
        let rest = &self.lines[region.end.row][region.end.col..];
        if operator == 'd' && region.start.row < region.end.row && starts_line && is_blank(rest) {
            region.whole = true;
        }
        region
    }

    /// `from` is where the cursor goes if the text stays in place.
    fn apply(&mut self, operator: char, region: Region, from: Place, register: Option<char>, count: usize) {
        let rows = region.start.row..region.end.row + 1;
        if operator != 'y' {
            // Undo comes back to where the change began.
            self.cursor = from;
        }
        match operator {
            'y' => {
                let taken = self.take(region);
                self.store(register, taken, true);
                self.cursor = from;
            }
            'd' if !region.whole && region.start == region.end => self.changes_text = true,
            'd' => {
                self.begin();
                self.delete(region, register);
            }
            'c' if region.whole => {
                self.insert(Mode::Insert, 1, false);
                let taken = self.take(region);
                self.store(register, taken, false);
                let lead = indent(&self.lines[region.start.row]).to_vec();
                let col = lead.len();
                self.splice(rows, vec![Rc::from(lead)]);
                self.cursor = place(region.start.row, col);
                self.indented = (col > 0).then_some(region.start.row);
            }
            'c' => {
                self.insert(Mode::Insert, 1, false);
                if region.start < region.end {
                    self.delete(region, register);
                }
                self.cursor = region.start;
            }
            '<' | '>' => {
                self.begin();
                self.shift(rows, count, operator == '>');
                self.cursor = place(region.start.row, first_filled(&self.lines[region.start.row]));
            }
            '~' | 'u' | 'U' => {
                self.begin();
                self.change_case(region, operator);
                self.cursor = region.start;
                if region.whole {
                    self.cursor.col = from.col.min(first_filled(self.line()));
                }
            }
            _ => {}
        }
        self.set_wanted();
    }

    /// A copy of a part of the text.
    pub(super) fn take(&self, region: Region) -> Register {
        let Region { start, end, whole } = region;
        if whole {
            return Register { lines: self.lines[start.row..=end.row].to_vec(), whole };
        }
        let mut lines = Vec::new();
        for (row, line) in self.lines.iter().enumerate().take(end.row + 1).skip(start.row) {
            let from = if row == start.row { start.col.min(line.len()) } else { 0 };
            let to = if row == end.row { end.col.min(line.len()) } else { line.len() };
            lines.push(Line::from(&line[from..to.max(from)]));
        }
        Register { lines, whole }
    }

    pub(super) fn store(&mut self, name: Option<char>, mut text: Register, copied: bool) {
        match name {
            Some('_') => return,
            Some(name) if name.is_ascii_uppercase() => {
                let name = name.to_ascii_lowercase();
                if let Some(old) = self.registers.get(&name) {
                    let mut lines = old.lines.clone();
                    if !old.whole && !text.whole {
                        let last = lines.pop().unwrap_or_else(|| Rc::from([]));
                        text.lines[0] = [&last[..], &text.lines[0][..]].concat().into();
                    }
                    lines.append(&mut text.lines);
                    text = Register { lines, whole: old.whole || text.whole };
                }
                self.registers.insert(name, text.clone());
            }
            Some(name) if name != '"' => {
                self.registers.insert(name, text.clone());
            }
            _ if copied => {
                self.registers.insert('0', text.clone());
            }
            _ => {}
        }
        self.registers.insert('"', text);
    }

    pub(super) fn delete(&mut self, region: Region, register: Option<char>) {
        let taken = self.take(region);
        self.store(register, taken, false);
        let Region { start, end, whole } = region;
        if whole {
            self.splice(start.row..end.row + 1, Vec::new());
            let row = start.row.min(self.lines.len() - 1);
            self.cursor = place(row, first_filled(&self.lines[row]));
            return;
        }
        let mut line = self.lines[start.row][..start.col].to_vec();
        line.extend(&self.lines[end.row][end.col..]);
        self.splice(start.row..end.row + 1, vec![Rc::from(line)]);
        self.cursor = start;
    }

    fn replace_in(&mut self, region: Region, change: impl Fn(char) -> char) {
        for row in region.start.row..=region.end.row {
            let mut line = self.lines[row].to_vec();
            let from = if row == region.start.row && !region.whole { region.start.col } else { 0 };
            let to = if row == region.end.row && !region.whole { region.end.col } else { line.len() };
            for c in &mut line[from.min(to)..to] {
                *c = change(*c);
            }
            self.set_line(row, line);
        }
    }

    fn change_case(&mut self, region: Region, how: char) {
        // Letters that become more than one stay as they are.
        fn one(mut chars: impl ExactSizeIterator<Item = char>, c: char) -> char {
            if chars.len() == 1 { chars.next().unwrap_or(c) } else { c }
        }
        self.replace_in(region, |c| match how {
            'u' => one(c.to_lowercase(), c),
            'U' => one(c.to_uppercase(), c),
            _ if c.is_lowercase() => one(c.to_uppercase(), c),
            _ => one(c.to_lowercase(), c),
        });
    }

    pub(super) fn join_lines(&mut self, row: usize, count: usize, spaces: bool) {
        let end = (row + count).min(self.lines.len());
        let mut line = self.lines[row].to_vec();
        let mut col = 0;
        for next in &self.lines[row + 1..end] {
            col = line.len();
            let next = if spaces { &next[indent(next).len()..] } else { &next[..] };
            let ends_blank = line.last().is_none_or(|c| *c == ' ' || *c == '\t');
            if spaces && !next.is_empty() && !ends_blank && next[0] != ')' {
                line.push(' ');
            }
            line.extend(next);
        }
        self.splice(row..end, vec![Rc::from(line)]);
        self.cursor = place(row, col);
        self.set_wanted();
    }

    fn put(&mut self, name: Option<char>, count: usize, after: bool) -> Outcome {
        let name = name.unwrap_or('"').to_ascii_lowercase();
        let Some(Register { lines, whole }) = self.registers.get(&name).cloned() else {
            self.fail(format!("Nothing in register {name}"));
            return Failed;
        };
        self.begin();
        let Place { row, col } = self.cursor;
        if whole {
            let at = if after { row + 1 } else { row };
            let all: Vec<Line> = (0..count).flat_map(|_| lines.iter().cloned()).collect();
            self.splice(at..at, all);
            self.cursor = place(at, first_filled(&self.lines[at]));
        } else {
            let line = Rc::clone(self.line());
            let at = if after { (col + 1).min(line.len()) } else { col.min(line.len()) };
            let mut new: Vec<Vec<char>> = vec![line[..at].to_vec()];
            for _ in 0..count {
                if let (Some(last), Some(first)) = (new.last_mut(), lines.first()) {
                    last.extend(first.iter());
                }
                new.extend(lines.iter().skip(1).map(|line| line.to_vec()));
            }
            let end = new.last().map_or(0, Vec::len);
            if let Some(last) = new.last_mut() {
                last.extend(&line[at..]);
            }
            self.cursor = match new.len() {
                1 if end == at => self.cursor,
                1 => place(row, end - 1),
                _ => place(row, at),
            };
            self.splice(row..row + 1, new.into_iter().map(Rc::from).collect());
        }
        self.set_wanted();
        Done
    }

    // Motions.

    fn motion(&mut self, key: Key, input: &mut Input, operator: Option<char>) -> Found {
        use Shape::{Exclusive, Inclusive, Lines};
        let at = self.cursor;
        let count = input.count();
        let last_row = self.lines.len() - 1;
        let length = self.line().len();
        let to = |to: Place, shape: Shape| Some(Some(Move { to, shape, wanted: None }));
        let failed = Some(None);
        let filled = |row: usize| place(row, first_filled(&self.lines[row]));
        match key {
            Key::Char(' ') | Key::Backspace | Key::Ctrl('h') => {
                // These two go on over the ends of lines.
                let mut walker = Walker { lines: &self.lines, at, big: false };
                for _ in 0..count {
                    if key == Key::Char(' ') { walker.step_on() } else { walker.step_back() }
                }
                if walker.at == at { failed } else { to(walker.at, Exclusive) }
            }
            Key::Char('h') | Key::Left => {
                if at.col == 0 && operator.is_none() {
                    failed
                } else {
                    to(place(at.row, at.col.saturating_sub(count)), Exclusive)
                }
            }
            Key::Char('l') | Key::Right => {
                let past = operator.is_some() || self.mode == Mode::Visual;
                let end = if past { length } else { length.saturating_sub(1) };
                if at.col >= end && operator.is_none() {
                    failed
                } else {
                    to(place(at.row, (at.col + count).min(end)), Exclusive)
                }
            }
            Key::Char('j') | Key::Down | Key::Ctrl('n' | 'j') => {
                self.to_row(at.row + count, at.row == last_row)
            }
            Key::Char('k') | Key::Up | Key::Ctrl('p') => {
                self.to_row(at.row.saturating_sub(count), at.row == 0)
            }
            Key::Enter | Key::Char('+') if at.row < last_row => {
                to(filled((at.row + count).min(last_row)), Lines)
            }
            Key::Char('-') if at.row > 0 => to(filled(at.row.saturating_sub(count)), Lines),
            Key::Char('_') if count == 1 || at.row < last_row => {
                to(filled((at.row + count - 1).min(last_row)), Lines)
            }
            Key::Char('0') | Key::Home => to(place(at.row, 0), Exclusive),
            Key::Char('^') => to(filled(at.row), Exclusive),
            Key::Char('|') => to(place(at.row, self.col_at(at.row, count - 1)), Exclusive),
            Key::Char('$') | Key::End if count > 1 && at.row == last_row => {
                self.wanted = usize::MAX;
                failed
            }
            Key::Char('$') | Key::End => {
                let row = (at.row + count - 1).min(last_row);
                let end = self.lines[row].len().saturating_sub(1);
                Some(Some(Move { to: place(row, end), shape: Inclusive, wanted: Some(usize::MAX) }))
            }
            Key::Char(c @ ('w' | 'W')) => {
                let mut walker = Walker { lines: &self.lines, at, big: c == 'W' };
                let on_word = self.line().get(at.col).is_some_and(|c| class(*c, false) != 0);
                if operator == Some('c') && on_word {
                    // `cw` leaves the blanks after the word.
                    walker.word_end(count, true, false);
                    let end = walker.clip();
                    return to(end, Inclusive);
                }
                let moved = walker.next_word(count, operator.is_some());
                if !moved && (operator.is_none() && walker.clip() == at) {
                    return failed;
                }
                let mut end = walker.at;
                let clipped = walker.clip();
                while end.row > at.row
                    && is_blank(&self.lines[end.row][..end.col])
                    && !self.lines[end.row - 1].is_empty()
                {
                    // It ends with the word, not before the next one.
                    end = place(end.row - 1, 0);
                }
                if operator.is_none() { to(clipped, Exclusive) } else { to(end, Exclusive) }
            }
            Key::Char(c @ ('e' | 'E')) => {
                let mut walker = Walker { lines: &self.lines, at, big: c == 'E' };
                let moved = walker.word_end(count, false, false);
                let end = walker.clip();
                if !moved && end == at && operator.is_none() { failed } else { to(end, Inclusive) }
            }
            Key::Char(c @ ('b' | 'B')) => {
                let mut walker = Walker { lines: &self.lines, at, big: c == 'B' };
                if walker.word_start(count) || walker.at != at { to(walker.at, Exclusive) } else { failed }
            }
            Key::Char('G') => {
                to(filled(input.count.map_or(last_row, |count| (count - 1).min(last_row))), Lines)
            }
            Key::Char('g') => match input.next() {
                None => None,
                Some(Key::Char('g')) => {
                    to(filled(input.count.map_or(0, |count| (count - 1).min(last_row))), Lines)
                }
                Some(Key::Char('j')) => self.to_row(at.row + count, at.row == last_row),
                Some(Key::Char('k')) => self.to_row(at.row.saturating_sub(count), at.row == 0),
                Some(Key::Char('_')) => {
                    let row = (at.row + count - 1).min(last_row);
                    let end = self.lines[row].iter().rposition(|c| *c != ' ' && *c != '\t').unwrap_or(0);
                    to(place(row, end), Inclusive)
                }
                Some(Key::Char(c @ ('e' | 'E'))) => {
                    let mut walker = Walker { lines: &self.lines, at, big: c == 'E' };
                    if walker.last_word_end(count) || walker.at != at {
                        to(walker.clip(), Inclusive)
                    } else {
                        failed
                    }
                }
                Some(_) => failed,
            },
            Key::Char(how @ ('f' | 'F' | 't' | 'T')) => match input.next() {
                None => None,
                Some(Key::Char(c)) => {
                    self.find = Some((how, c));
                    self.find_char(how, c, count, false)
                }
                Some(Key::Tab) => self.find_char(how, '\t', count, false),
                Some(_) => failed,
            },
            Key::Char(c @ (';' | ',')) => {
                let Some((mut how, wanted)) = self.find else { return failed };
                if c == ',' {
                    how =
                        if how.is_lowercase() { how.to_ascii_uppercase() } else { how.to_ascii_lowercase() };
                }
                self.find_char(how, wanted, count, true)
            }
            Key::Char('%') if input.count.is_some() => {
                if count > 100 {
                    failed
                } else {
                    to(filled((count * self.lines.len()).div_ceil(100) - 1), Lines)
                }
            }
            Key::Char('%') => {
                let mut walker = Walker { lines: &self.lines, at, big: false };
                if walker.matching() { to(walker.at, Inclusive) } else { failed }
            }
            Key::Char('}') => {
                let mut row = at.row;
                for left in (0..count).rev() {
                    let mut seen = false;
                    loop {
                        seen |= !self.lines[row].is_empty();
                        if row == last_row {
                            if left > 0 {
                                return failed;
                            }
                            let end = self.lines[row].len();
                            return if end > 0 {
                                to(place(row, end - 1), Inclusive)
                            } else {
                                to(place(row, 0), Exclusive)
                            };
                        }
                        row += 1;
                        if seen && self.lines[row].is_empty() {
                            break;
                        }
                    }
                }
                to(place(row, 0), Exclusive)
            }
            Key::Char('{') => {
                let mut row = at.row;
                for left in (0..count).rev() {
                    let mut seen = false;
                    loop {
                        seen |= !self.lines[row].is_empty();
                        if row == 0 {
                            if left > 0 {
                                return failed;
                            }
                            break;
                        }
                        row -= 1;
                        if seen && self.lines[row].is_empty() {
                            break;
                        }
                    }
                }
                to(place(row, 0), Exclusive)
            }
            Key::Char('H') => to(filled((self.top + count - 1).min(last_row)), Lines),
            Key::Char('M') => to(filled((self.top + (self.rows - 1) / 2).min(last_row)), Lines),
            Key::Char('L') => {
                let bottom = (self.top + self.rows - 1).min(last_row);
                to(filled(bottom.saturating_sub(count - 1).max(self.top)), Lines)
            }
            Key::Char(c @ ('n' | 'N')) => {
                let Some(search) = &self.search else {
                    self.fail("No pattern to search for");
                    return failed;
                };
                let forward = search.forward == (c == 'n');
                self.show_matches = true;
                match self.next_match(at, forward, count) {
                    Some(found) => to(found, Exclusive),
                    None => {
                        self.fail("Pattern not found");
                        failed
                    }
                }
            }
            Key::Char(c @ ('*' | '#')) => {
                let line = Rc::clone(self.line());
                let from = line.get(at.col..).unwrap_or_default();
                // A word, or else other signs that stand together.
                let find = |wanted: u8| from.iter().position(|c| class(*c, false) == wanted);
                let Some((offset, wanted)) =
                    find(2).map(|offset| (offset, 2)).or_else(|| find(1).map(|offset| (offset, 1)))
                else {
                    return failed;
                };
                let same = |c: &char| class(*c, false) == wanted;
                let found = at.col + offset;
                let start = line[..found].iter().rposition(|c| !same(c)).map_or(0, |before| before + 1);
                let end = line[found..].iter().position(|c| !same(c)).map_or(line.len(), |end| found + end);
                let mut pattern = String::new();
                for sign in &line[start..end] {
                    if r"\.*[]^$~/".contains(*sign) {
                        pattern.push('\\');
                    }
                    pattern.push(*sign);
                }
                if wanted == 2 {
                    pattern = format!(r"\<{pattern}\>");
                }
                if !self.set_search(&pattern, c == '*') {
                    return failed;
                }
                match self.next_match(place(at.row, start), c == '*', count) {
                    Some(found) => to(found, Exclusive),
                    None => failed,
                }
            }
            _ => failed,
        }
    }

    fn to_row(&self, row: usize, is_stuck: bool) -> Found {
        if is_stuck {
            return Some(None);
        }
        let row = row.min(self.lines.len() - 1);
        let mut to = place(row, self.col_at(row, self.wanted));
        let end = self.lines[row].len();
        if self.mode != Mode::Normal && self.wanted >= self.column(place(row, end)) {
            // On a shorter line its end is selected too.
            to.col = end;
        }
        Some(Some(Move { to, shape: Shape::Lines, wanted: Some(self.wanted) }))
    }

    fn find_char(&self, how: char, wanted: char, count: usize, again: bool) -> Found {
        let line = self.line();
        let col = self.cursor.col;
        let (forward, before) = (how.is_lowercase(), how.eq_ignore_ascii_case(&'t'));
        let next = if forward { col + 1 } else { col.wrapping_sub(1) };
        // Again, `t` would stay where it is.
        let skip = usize::from(again && before && count == 1 && line.get(next) == Some(&wanted));
        let found = if forward {
            let mut places = (col + 1 + skip..line.len()).filter(|at| line[*at] == wanted);
            places.nth(count - 1).map(|at| if before { at - 1 } else { at })
        } else {
            let mut places = (0..col.saturating_sub(skip)).rev().filter(|at| line[*at] == wanted);
            places.nth(count - 1).map(|at| if before { at + 1 } else { at })
        };
        let shape = if forward { Shape::Inclusive } else { Shape::Exclusive };
        Some(found.map(|col| Move { to: place(self.cursor.row, col), shape, wanted: None }))
    }

    // Searching.

    /// Takes a pattern as Vim writes it. False if it is not valid.
    pub(super) fn set_search(&mut self, pattern: &str, forward: bool) -> bool {
        match compile(pattern, false) {
            Ok(regex) => {
                self.search = Some(Search { regex, forward });
                self.show_matches = true;
                true
            }
            Err(message) => {
                self.fail(message);
                false
            }
        }
    }

    /// The columns where the pattern is found in a line.
    pub(super) fn matches(&self, row: usize) -> Vec<(usize, usize)> {
        let Some(search) = &self.search else { return Vec::new() };
        let text: String = self.lines[row].iter().collect();
        let mut found = Vec::new();
        let (mut bytes, mut chars) = (0, 0);
        for part in search.regex.find_iter(&text) {
            let start = chars + text[bytes..part.start()].chars().count();
            chars = start + part.as_str().chars().count();
            bytes = part.end();
            found.push((start, chars));
        }
        found
    }

    fn next_match(&self, from: Place, forward: bool, count: usize) -> Option<Place> {
        let rows = self.lines.len();
        let mut at = from;
        for _ in 0..count {
            // The last step comes back to the line where it began.
            at = (0..=rows).find_map(|step| {
                let row = if forward { (at.row + step) % rows } else { (at.row + rows - step % rows) % rows };
                let mut cols = self.matches(row).into_iter().map(|(start, _)| start);
                let col = match (forward, step) {
                    (true, 0) => cols.find(|col| *col > at.col),
                    (true, _) => cols.next(),
                    (false, 0) => cols.rfind(|col| *col < at.col),
                    (false, _) => cols.next_back(),
                };
                col.map(|col| place(row, col))
            })?;
        }
        Some(at)
    }

    /// After `/word` it goes on with the command that waited for it.
    pub(super) fn go_on(&mut self) {
        let mut keys = std::mem::take(&mut self.waiting);
        keys.push(Key::Char('n'));
        self.pending.clear();
        let last = keys.len() - 1;
        for (at, key) in keys.iter().enumerate() {
            self.press_normal(*key);
            debug_assert!(at == last || !self.pending.is_empty());
        }
    }

    // Columns.

    /// Where a place is on the screen, with wide tabs.
    pub(super) fn column(&self, at: Place) -> usize {
        let line = &self.lines[at.row];
        line[..at.col.min(line.len())].iter().fold(0, |column, c| column + width(*c, column))
    }

    /// The place in a line that is at a column of the screen, or before it.
    fn col_at(&self, row: usize, wanted: usize) -> usize {
        let line = &self.lines[row];
        let mut column = 0;
        for (col, c) in line.iter().enumerate() {
            column += width(*c, column);
            if column > wanted {
                return col;
            }
        }
        line.len().saturating_sub(1)
    }

    pub(super) fn set_wanted(&mut self) {
        self.wanted = self.column(self.cursor);
    }
}

/// How many columns a character takes, at a column.
pub fn width(c: char, column: usize) -> usize {
    match c {
        '\t' => TAB - column % TAB,
        // Shown as `^X`.
        _ if c.is_control() => 2,
        _ => unicode_width::UnicodeWidthChar::width(c).unwrap_or(0),
    }
}

fn digits(count: usize) -> Vec<Key> {
    count.to_string().chars().map(Key::Char).collect()
}

/// Reads a pattern in the syntax of Vim.
pub fn compile(pattern: &str, ignore_case: bool) -> Result<regex::Regex, String> {
    let (mut pattern, mut ignore_case, mut extended) = (pattern.to_string(), ignore_case, false);
    if pattern.contains(r"\c") {
        pattern = pattern.replace(r"\c", "");
        ignore_case = true;
    }
    if let Some(rest) = pattern.strip_prefix(r"\v") {
        pattern = rest.to_string();
        extended = true;
    }
    // What Vim has more than POSIX, or writes in another way.
    let mut posix = String::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            posix.push(c);
            continue;
        }
        match chars.next() {
            Some('d') => posix.push_str("[0-9]"),
            Some('a') => posix.push_str("[A-Za-z]"),
            Some('w') => posix.push_str("[0-9A-Za-z_]"),
            Some('W') => posix.push_str("[^0-9A-Za-z_]"),
            Some('s') => posix.push_str("[ \t]"),
            Some('S') => posix.push_str("[^ \t]"),
            Some('t') => posix.push('\t'),
            Some('=') => posix.push_str(if extended { "?" } else { r"\?" }),
            Some(sign @ ('~' | '/')) => posix.push(sign),
            Some(c) => posix.extend(['\\', c]),
            None => posix.push('\\'),
        }
    }
    let translated = translate(&posix, extended)?;
    RegexBuilder::new(&translated)
        .case_insensitive(ignore_case)
        .build()
        .map_err(|_| format!("{pattern}: this pattern is not valid or not supported"))
}
