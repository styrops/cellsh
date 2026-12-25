//! What is on the screen of a session, and how to draw it on a terminal.
//! Only text, colours and the ways to send keys get through. Everything else
//! that a program writes, such as titles or the clipboard, stops here.

use std::collections::VecDeque;
use std::fmt::Write;
use std::num::NonZeroU16;

/// Lines that went off the top, kept for terminals that are behind.
const MAX_GONE: usize = 5000;

/// Not more lines than this can go off the top in one step.
const STEP: usize = 1024;

/// No mouse, and the usual cursor. How to send the mouse is only written if it
/// is sent at all.
const NO_MOUSE: &str = "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[0 q";

/// Brings the other settings of a terminal back too.
const RESET: &str = "\x1b[?1l\x1b>\x1b[?2004l\x1b[?25h\x1b[0m";

pub struct Screen {
    parser: vt100::Parser,
    gone: VecDeque<String>,
    /// How many went off the top so far, with those that are not kept.
    count: usize,
    /// The same lines as plain text, if somebody wants it at the end.
    text: Option<VecDeque<(String, bool)>>,
}

/// What a terminal should show.
#[derive(Default, PartialEq)]
pub struct Picture {
    size: (u16, u16),
    rows: Vec<String>,
    cursor: (u16, u16),
    hidden: bool,
    /// How keys and pasted text should be sent, and the shape of the cursor.
    modes: String,
    count: usize,
}

fn at_least_one(number: u16) -> NonZeroU16 {
    NonZeroU16::new(number).unwrap_or(NonZeroU16::MIN)
}

/// One more than there are columns: with the exact number, a line would count
/// on the one before it to end at the edge of the terminal.
fn lines(screen: &vt100::Screen) -> impl Iterator<Item = String> + '_ {
    screen.rows_formatted(0, screen.size().1.get().saturating_add(1))
}

/// Each line, with whether it goes on in the next one.
fn plain(screen: &vt100::Screen) -> impl Iterator<Item = (String, bool)> + '_ {
    let rows = screen.rows(0, screen.size().1.get());
    rows.enumerate().map(|(row, line)| (line, screen.row_wrapped(row as u16)))
}

impl Screen {
    pub fn new((columns, rows): (u16, u16), keeps_text: bool) -> Self {
        let parser = vt100::Parser::new(at_least_one(rows), at_least_one(columns), STEP);
        Screen { parser, gone: VecDeque::new(), count: 0, text: keeps_text.then(VecDeque::new) }
    }

    pub fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(STEP) {
            self.parser.process(part);
            self.collect();
        }
    }

    pub fn set_size(&mut self, (columns, rows): (u16, u16)) {
        self.parser.set_size(at_least_one(rows), at_least_one(columns));
        self.collect();
    }

    /// Takes the lines that went off the top.
    fn collect(&mut self) {
        let screen = self.parser.screen_mut();
        let mut left = screen.scrollback_len();
        let rows = usize::from(screen.size().0.get());
        while left > 0 {
            screen.set_scrollback(left);
            let part = left.min(rows);
            self.gone.extend(lines(screen).take(part));
            if let Some(text) = &mut self.text {
                text.extend(plain(screen).take(part));
            }
            self.count += part;
            left -= part;
        }
        screen.clear_scrollback();
        self.gone.drain(..self.gone.len().saturating_sub(MAX_GONE));
        if let Some(text) = &mut self.text {
            text.drain(..text.len().saturating_sub(MAX_GONE));
        }
    }

    /// All of it as plain text, but not more than the last lines.
    pub fn text(&self) -> String {
        let mut all = String::new();
        if self.count > MAX_GONE {
            all.push_str("(earlier lines are left out)\n");
        }
        for (line, goes_on) in self.text.iter().flatten().cloned().chain(plain(self.parser.screen())) {
            all.push_str(&line);
            if !goes_on {
                all.push('\n');
            }
        }
        let end = all.trim_end().len();
        all.truncate(end);
        if !all.is_empty() {
            all.push('\n');
        }
        all
    }

    /// The picture, with the lines that went off the top since `count`.
    pub fn picture(&self, count: usize) -> (Picture, Vec<String>) {
        let screen = self.parser.screen();
        let (rows, columns) = screen.size();
        let picture = Picture {
            size: (columns.get(), rows.get()),
            rows: lines(screen).collect(),
            cursor: screen.cursor_position(),
            hidden: screen.hide_cursor(),
            modes: screen.input_mode_formatted(),
            count: self.count,
        };
        let new = self.count.saturating_sub(count).min(self.gone.len());
        (picture, self.gone.range(self.gone.len() - new..).cloned().collect())
    }
}

impl Picture {
    pub fn count(&self) -> usize {
        self.count
    }

    /// What to send to a terminal that shows the picture `before`, or nothing
    /// yet, after `gone` went off the top.
    pub fn draw(&self, before: Option<&Picture>, gone: &[String]) -> String {
        // The terminal waits with showing it until all is there. A line that
        // is too long is cut off.
        let mut text = "\x1b[?2026h\x1b[?25l\x1b[?7l".to_string();
        let same = before.filter(|before| before.size == self.size);
        if same.is_none() {
            // Only these rows move, if the terminal has more of them.
            let _ = write!(text, "\x1b[0m\x1b[r\x1b[H\x1b[J\x1b[1;{}r", self.rows.len());
        }
        if !gone.is_empty() {
            // All of it is written again, so that the lines before it move
            // to where the terminal keeps what was there earlier.
            text.push_str("\x1b[H");
            for line in gone {
                let _ = write!(text, "\x1b[0m\x1b[K{line}\r\n");
            }
            let last = self.rows.len().saturating_sub(1);
            let below = gone.len().min(last);
            // The rows that are not written yet are still below.
            let _ = write!(text, "\x1b[0m\x1b[J\x1b[{};1H{}", self.rows.len(), "\n".repeat(below));
        }
        for (number, row) in self.rows.iter().enumerate() {
            let is_there = gone.is_empty() && same.is_some_and(|before| before.rows.get(number) == Some(row));
            if !is_there {
                let _ = write!(text, "\x1b[{};1H\x1b[0m\x1b[K{row}", number + 1);
            }
        }
        if before.is_none_or(|before| before.modes != self.modes) {
            text.push_str(NO_MOUSE);
            text.push_str(&self.modes);
        }
        let (row, column) = self.cursor;
        let _ = write!(text, "\x1b[0m\x1b[{};{}H", row + 1, column + 1);
        if !self.hidden {
            text.push_str("\x1b[?25h");
        }
        text.push_str("\x1b[?7h\x1b[?2026l");
        text
    }

    /// What to send to a terminal that leaves. Goes on below the picture.
    pub fn end(&self) -> String {
        let last = self.rows.iter().rposition(|row| !row.is_empty()).unwrap_or(0);
        let row = last.max(self.cursor.0.into()) + 1;
        format!("{NO_MOUSE}{RESET}\x1b[r\x1b[{row};1H\r\n")
    }
}
