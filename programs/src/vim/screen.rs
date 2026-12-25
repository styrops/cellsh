//! Draws the text, the line below it and what is typed there.

use std::fmt::Write;

use cellsh_shell::highlight::Open;

use super::normal::width;
use super::text::{Place, place};
use super::{Editor, Mode};

const SELECTED: &str = "48;5;239";
const MATCH: &str = "30;43";
const NUMBER: &str = "90";
const THIS_NUMBER: &str = "93";
const BAR: &str = "48;5;236;37";

impl Editor {
    /// Everything that shows the text on a screen of this size.
    pub fn draw(&mut self, columns: usize, rows: usize) -> String {
        self.rows = rows.saturating_sub(2).max(1);
        let gutter = if self.numbers { self.lines.len().to_string().len().max(3) + 2 } else { 0 };
        let space = columns.saturating_sub(gutter).max(1);
        let hidden = self.follow_cursor(space);

        // The screen is changed at once, and without a cursor that jumps.
        let mut out = String::from("\x1b[?2026h\x1b[?25l\x1b[H");
        let mut cursor = (0, 0);
        let mut row = self.top;
        let mut used = 0;
        while used < self.rows && row < self.lines.len() {
            let skip = if row == self.top { hidden } else { 0 };
            let (parts, at) = self.draw_line(row, space);
            for (number, part) in parts.iter().enumerate().skip(skip).take(self.rows - used) {
                if gutter > 0 {
                    let color = if row == self.cursor.row { THIS_NUMBER } else { NUMBER };
                    let label = if number == 0 { (row + 1).to_string() } else { String::new() };
                    let _ = write!(out, "\x1b[{color}m{label:>0$} \x1b[0m ", gutter - 2);
                }
                let _ = write!(out, "{part}\x1b[0m\x1b[K\r\n");
                if at.is_some_and(|(line, _)| line == number) {
                    cursor = (used, gutter + at.map_or(0, |(_, column)| column));
                }
                used += 1;
            }
            row += 1;
        }
        for _ in used..self.rows {
            let _ = write!(out, "\x1b[{NUMBER}m~\x1b[0m\x1b[K\r\n");
        }
        self.draw_bar(&mut out, columns);
        let typed = self.draw_message(&mut out, columns);
        if let Some(column) = typed {
            cursor = (self.rows + 1, column);
        }
        let shape = match self.mode {
            Mode::Insert | Mode::Command(_) => 6,
            Mode::Replace => 4,
            _ => 2,
        };
        let column = cursor.1.min(columns.saturating_sub(1));
        let _ = write!(out, "\x1b[{};{}H\x1b[{shape} q\x1b[?25h\x1b[?2026l", cursor.0 + 1, column + 1);
        out
    }

    /// How many rows of the screen a line takes.
    fn height(&self, row: usize, space: usize) -> usize {
        let mut rows = 1;
        let (mut used, mut column) = (0, 0);
        for c in self.lines[row].iter() {
            let wide = width(*c, column).min(space);
            column += wide;
            used += wide;
            if used > space {
                rows += 1;
                used = wide;
            }
        }
        // The cursor may stand after the last character.
        rows + usize::from(
            used == space && row == self.cursor.row && self.cursor.col >= self.lines[row].len(),
        )
    }

    /// Moves the window to the cursor. Returns how many rows of the first
    /// line are above it, if that line is larger than the screen.
    fn follow_cursor(&mut self, space: usize) -> usize {
        let row = self.cursor.row;
        self.top = self.top.min(row);
        let mut used = self.height(row, space);
        let mut first = row;
        while first > self.top && used + self.height(first - 1, space) <= self.rows {
            first -= 1;
            used += self.height(first, space);
        }
        self.top = first;
        if first < row || used <= self.rows {
            return 0;
        }
        let at = self.draw_line(row, space).1.map_or(0, |(line, _)| line);
        at.saturating_sub(self.rows - 1)
    }

    /// The state of the highlighting where a line starts.
    fn open_at(&mut self, row: usize) -> Open {
        while self.opens.len() <= row {
            let at = self.opens.len() - 1;
            let mut open = self.opens[at].clone();
            let text: String = self.lines[at].iter().collect();
            // The first line of a file may only open what comes after it.
            if at > 0 || open != Open::Front {
                self.language.line(&text, &mut open);
            }
            self.opens.push(open);
        }
        self.opens[row].clone()
    }

    /// A line as rows of the screen, and where the cursor is in them.
    fn draw_line(&mut self, row: usize, space: usize) -> (Vec<String>, Option<(usize, usize)>) {
        let mut open = self.open_at(row);
        let line = self.lines[row].clone();
        let text: String = line.iter().collect();
        let mut styles = vec![""; line.len()];
        let mut paint = |text: &str, bytes: std::ops::Range<usize>, style: &'static str| {
            let start = text[..bytes.start].chars().count();
            let length = text[bytes].chars().count();
            styles[start..start + length].fill(style);
        };
        if row == 0 && open == Open::Front {
            paint(&text, 0..text.len(), "90");
        } else if line.len() < 10_000 {
            for (bytes, kind) in self.language.line(&text, &mut open) {
                paint(&text, bytes, kind.color());
            }
        }
        if self.show_matches {
            for (start, end) in self.matches(row) {
                styles[start..end].fill(MATCH);
            }
        }
        let selected = self.selected_in(row);
        let mut parts = vec![String::new()];
        let mut cursor = None;
        let (mut used, mut column) = (0, 0);
        let mut style = String::new();
        for (col, c) in line.iter().enumerate() {
            let wide = width(*c, column).min(space);
            if used + wide > space && used > 0 {
                parts.push(String::new());
                used = 0;
                style.clear();
            }
            let mut wanted = styles[col].to_string();
            if selected.as_ref().is_some_and(|cols| cols.contains(&col)) {
                wanted = format!("{wanted}{}{SELECTED}", if wanted.is_empty() { "" } else { ";" });
            }
            if row == self.cursor.row && col == self.cursor.col {
                cursor = Some((parts.len() - 1, used));
            }
            if let Some(part) = parts.last_mut() {
                if wanted != style {
                    let _ = write!(part, "\x1b[0;{wanted}m");
                    style = wanted;
                }
                match c {
                    '\t' => part.extend(std::iter::repeat_n(' ', wide)),
                    _ if c.is_control() => {
                        // What could control the terminal is only named.
                        let shown = char::from_u32(*c as u32 ^ 0x40).filter(|c| c.is_ascii_graphic());
                        let _ = write!(part, "^{}", shown.unwrap_or('?'));
                    }
                    _ => part.push(*c),
                }
            }
            column += wide;
            used += wide;
        }
        if selected.is_some_and(|cols| cols.end > line.len())
            && used < space
            && let Some(part) = parts.last_mut()
        {
            let _ = write!(part, "\x1b[0;{SELECTED}m \x1b[0m");
        }
        if row == self.cursor.row && cursor.is_none() {
            if used >= space {
                parts.push(String::new());
                used = 0;
            }
            cursor = Some((parts.len() - 1, used));
        }
        (parts, cursor)
    }

    /// The columns of a line that are selected.
    fn selected_in(&self, row: usize) -> Option<std::ops::Range<usize>> {
        let whole = match self.mode {
            Mode::Visual => false,
            Mode::VisualLine => true,
            _ => return None,
        };
        let (first, last): (Place, Place) = (self.anchor.min(self.cursor), self.anchor.max(self.cursor));
        if !(first.row..=last.row).contains(&row) {
            return None;
        }
        let start = if whole || first < place(row, 0) { 0 } else { first.col };
        let end = if whole || last.row > row { usize::MAX } else { last.col + 1 };
        Some(start..end)
    }

    fn draw_bar(&self, out: &mut String, columns: usize) {
        let (name, color) = match self.mode {
            Mode::Normal => ("NORMAL", "44"),
            Mode::Insert => ("INSERT", "42"),
            Mode::Replace => ("REPLACE", "41"),
            Mode::Visual => ("VISUAL", "45"),
            Mode::VisualLine => ("V-LINE", "45"),
            Mode::Command(_) => ("COMMAND", "43"),
        };
        let path = self.path.as_deref().unwrap_or("[No Name]").replace(char::is_control, "?");
        let changed = if self.is_changed() || self.before.is_some() { " ●" } else { "" };
        let recording =
            self.recording.as_ref().map_or(String::new(), |(name, _)| format!("  recording @{name}"));
        let left = format!(" {path}{changed}{recording}");
        let share = (self.cursor.row + 1) * 100 / self.lines.len();
        let place = format!("{}:{}", self.cursor.row + 1, self.column(self.cursor) + 1);
        let right = format!("{}  {share}%  {place} ", self.language.name());
        let room = columns.saturating_sub(name.len() + 2);
        let left: String = left.chars().take(room).collect();
        let gap = room.saturating_sub(left.chars().count());
        let right = if right.len() < gap { format!("{right:>gap$}") } else { " ".repeat(gap) };
        let _ = write!(out, "\x1b[1;30;{color}m {name} \x1b[0;{BAR}m{left}{right}\x1b[0m\r\n");
    }

    /// Returns the column of the cursor if something is typed there.
    fn draw_message(&self, out: &mut String, columns: usize) -> Option<usize> {
        let room = columns.saturating_sub(1);
        if let Mode::Command(start) = self.mode {
            let text = format!("{start}{}", self.command.replace(char::is_control, " "));
            // The end is what matters.
            let shown: String = text.chars().skip(text.chars().count().saturating_sub(room)).collect();
            let _ = write!(out, "{shown}\x1b[K");
            return Some(shown.chars().map(|c| width(c, 0)).sum());
        }
        let shown: String = self.message.replace(char::is_control, " ").chars().take(room).collect();
        let _ = write!(out, "\x1b[{}m{shown}\x1b[0m\x1b[K", if self.is_error { "91" } else { "0" });
        None
    }
}
