//! Draws on the screen.

use std::io::{self, Write};

use ratatui_core::buffer::{Buffer, Cell};
use ratatui_core::layout::{Position, Rect};
use ratatui_core::style::{Color, Modifier};
use ratatui_core::text::{Line, Span, Text};
use ratatui_core::widgets::Widget;

use crate::text::{plain, width, wrap};

/// Draws at the bottom, below what was printed before, or the whole screen.
///
/// At the bottom, lines that are printed go into what the terminal remembers.
/// So one can scroll back to them, and copy and search them, as usual.
pub struct Screen<W: Write> {
    output: W,
    whole: bool,
    /// What was drawn the last time, as the columns that each line takes, and
    /// the line where the cursor is.
    drawn: Vec<usize>,
    cursor: usize,
    columns: u16,
    last: Vec<u8>,
    /// Lines to print above when it is drawn the next time.
    printed: Vec<Line<'static>>,
}

impl<W: Write> Screen<W> {
    /// Draws below what is on the screen.
    pub fn below(output: W) -> Self {
        Screen {
            output,
            whole: false,
            drawn: Vec::new(),
            cursor: 0,
            columns: 0,
            last: Vec::new(),
            printed: Vec::new(),
        }
    }

    /// Takes the whole screen, and gives it back at the end. What is printed
    /// is shown then.
    pub fn whole(mut output: W) -> io::Result<Self> {
        output.write_all(b"\x1b[?1049h")?;
        let mut screen = Screen::below(output);
        screen.whole = true;
        Ok(screen)
    }

    /// Prints text above what is drawn. It is shown the next time that
    /// something is drawn.
    pub fn print(&mut self, text: impl Into<Text<'static>>) {
        let text = text.into();
        for line in text.lines {
            let style = text.style.patch(line.style);
            let mut now = Vec::new();
            for span in line.spans {
                for (number, part) in span.content.split('\n').enumerate() {
                    if number > 0 {
                        self.printed.push(Line::from(std::mem::take(&mut now)).style(style));
                    }
                    now.push(Span::styled(part.to_string(), span.style));
                }
            }
            self.printed.push(Line::from(now).style(style));
        }
    }

    /// Draws so many lines on a screen of this size, or all of them for the
    /// whole screen. The function draws, and says where the cursor is to be.
    /// Without a place it is hidden.
    pub fn draw(
        &mut self,
        (columns, rows): (u16, u16),
        height: u16,
        draw: impl FnOnce(Rect, &mut Buffer) -> Option<Position>,
    ) -> io::Result<()> {
        // The last row stays free, so that nothing scrolls away.
        let height = if self.whole { rows } else { height.min(rows.saturating_sub(1)).max(1) };
        let area = Rect::new(0, 0, columns.max(1), height);
        let mut buffer = Buffer::empty(area);
        let cursor = draw(area, &mut buffer).filter(|at| area.contains(*at));

        let mut lines = Vec::new();
        let drawn: Vec<usize> =
            (0..height).map(|row| write_row(&buffer, row, &mut lines, row + 1 < height)).collect();
        let row = cursor.map_or(height - 1, |at| at.y);
        up(&mut lines, usize::from(height - 1 - row));
        lines.push(b'\r');
        if let Some(at) = cursor {
            if at.x > 0 {
                write!(lines, "\x1b[{}C", at.x)?;
            }
            lines.extend(b"\x1b[?25h");
        }
        if lines == self.last && columns == self.columns && (self.printed.is_empty() || self.whole) {
            return Ok(());
        }
        // The terminal shows all of it at once, if it knows how to.
        let mut out = b"\x1b[?2026h\x1b[?25l".to_vec();
        self.leave(&mut out, columns);
        if !self.whole {
            for line in std::mem::take(&mut self.printed) {
                for line in wrap(&line, usize::from(columns), indent(&line)) {
                    write_line(&line, &mut out);
                }
            }
        }
        out.extend(&lines);
        out.extend(b"\x1b[?2026l");
        (self.drawn, self.cursor, self.columns, self.last) = (drawn, usize::from(row), columns, lines);
        self.output.write_all(&out)?;
        self.output.flush()
    }

    /// Goes to where the drawing began, and clears all below.
    fn leave(&self, out: &mut Vec<u8>, columns: u16) {
        if self.whole {
            out.extend(b"\x1b[H\x1b[J");
            return;
        }
        // In a window that became narrower, long lines take several rows.
        let columns = usize::from(columns.max(1));
        let above = &self.drawn[..self.cursor.min(self.drawn.len())];
        up(out, above.iter().map(|wide| wide.div_ceil(columns).max(1)).sum());
        out.extend(b"\r\x1b[J");
    }

    /// Takes away what is drawn, and shows what was printed.
    pub fn close(&mut self) -> io::Result<()> {
        if self.drawn.is_empty() && self.printed.is_empty() && !self.whole {
            return Ok(());
        }
        let columns = self.columns.max(20);
        let mut out = Vec::new();
        self.leave(&mut out, columns);
        if std::mem::take(&mut self.whole) {
            out.extend(b"\x1b[?1049l");
        }
        for line in std::mem::take(&mut self.printed) {
            for line in wrap(&line, usize::from(columns), indent(&line)) {
                write_line(&line, &mut out);
            }
        }
        out.extend(b"\x1b[?25h");
        (self.drawn, self.cursor, self.last) = (Vec::new(), 0, Vec::new());
        self.output.write_all(&out)?;
        self.output.flush()
    }
}

impl<W: Write> Drop for Screen<W> {
    fn drop(&mut self) {
        // If this fails, nobody is there to see it.
        let _ = self.close();
    }
}

/// Where the text of a line begins, so that the rest of it is below that.
fn indent(line: &Line<'_>) -> usize {
    let text = line.to_string();
    let rest = text.trim_start();
    let mark = ["• ", "│ ", "● ", "› "].iter().find(|mark| rest.starts_with(**mark));
    text.len() - rest.len() + mark.map_or(0, |mark| width(mark))
}

fn up(out: &mut Vec<u8>, rows: usize) {
    if rows > 0 {
        out.extend(format!("\x1b[{rows}A").bytes());
    }
}

/// Writes one row, without the empty end, and gives the columns it takes.
fn write_row(buffer: &Buffer, row: u16, out: &mut Vec<u8>, goes_on: bool) -> usize {
    let cells: Vec<&Cell> = (0..buffer.area.width).map(|column| &buffer[(column, row)]).collect();
    let is_empty = |cell: &&Cell| cell.symbol() == " " && cell.bg == Color::Reset && cell.modifier.is_empty();
    let used = cells.iter().rposition(|cell| !is_empty(cell)).map_or(0, |last| last + 1);
    let mut look = None;
    let mut at = 0;
    while at < used {
        let cell = cells[at];
        let next = (cell.fg, cell.bg, cell.modifier);
        if look != Some(next) {
            colors(next, out);
            look = Some(next);
        }
        let symbol = plain(cell.symbol());
        out.extend(symbol.bytes());
        // A wide character covers the cell after it.
        at += width(&symbol).max(1);
    }
    if look.is_some() {
        out.extend(b"\x1b[0m");
    }
    if goes_on {
        out.extend(b"\r\n");
    }
    used
}

fn write_line(line: &Line<'_>, out: &mut Vec<u8>) {
    // One line of a buffer has all that ratatui knows about styles.
    let columns = u16::try_from(line.width()).unwrap_or(u16::MAX).max(1);
    let mut buffer = Buffer::empty(Rect::new(0, 0, columns, 1));
    line.render(buffer.area, &mut buffer);
    write_row(&buffer, 0, out, true);
}

fn colors((front, back, modifier): (Color, Color, Modifier), out: &mut Vec<u8>) {
    let mut codes = vec!["0".to_string()];
    for (bit, code) in [
        (Modifier::BOLD, "1"),
        (Modifier::DIM, "2"),
        (Modifier::ITALIC, "3"),
        (Modifier::UNDERLINED, "4"),
        (Modifier::REVERSED, "7"),
        (Modifier::CROSSED_OUT, "9"),
    ] {
        if modifier.contains(bit) {
            codes.push(code.to_string());
        }
    }
    codes.extend(color(front, 30));
    codes.extend(color(back, 40));
    out.extend(format!("\x1b[{}m", codes.join(";")).bytes());
}

fn color(color: Color, base: u8) -> Option<String> {
    let number = match color {
        Color::Reset => return None,
        Color::Rgb(r, g, b) => return Some(format!("{};2;{r};{g};{b}", base + 8)),
        Color::Indexed(number) => return Some(format!("{};5;{number}", base + 8)),
        Color::Black => 0,
        Color::Red => 1,
        Color::Green => 2,
        Color::Yellow => 3,
        Color::Blue => 4,
        Color::Magenta => 5,
        Color::Cyan => 6,
        Color::Gray => 7,
        Color::DarkGray => 60,
        Color::LightRed => 61,
        Color::LightGreen => 62,
        Color::LightYellow => 63,
        Color::LightBlue => 64,
        Color::LightMagenta => 65,
        Color::LightCyan => 66,
        Color::White => 67,
    };
    Some((base + number).to_string())
}

#[cfg(test)]
mod tests {
    use std::num::NonZero;

    use ratatui_core::style::Stylize;

    use super::*;

    const SIZE: (u16, u16) = (20, 6);

    fn show(screen: &mut Screen<vt100::Parser>, text: &str) {
        let lines: Vec<&str> = text.split('\n').collect();
        let height = lines.len() as u16;
        let draw = |area: Rect, buffer: &mut Buffer| {
            for (row, line) in (0..area.height).zip(&lines) {
                Line::raw(line.to_string()).render(Rect::new(0, row, area.width, 1), buffer);
            }
            Some(Position::new(2, 0))
        };
        screen.draw(SIZE, height, draw).unwrap();
    }

    fn seen(screen: &Screen<vt100::Parser>) -> Vec<String> {
        screen
            .output
            .screen()
            .contents()
            .trim_end()
            .split('\n')
            .map(|line| line.trim_end().to_string())
            .collect()
    }

    fn terminal() -> vt100::Parser {
        let [rows, columns] = [SIZE.1, SIZE.0].map(|size| NonZero::new(size).unwrap());
        vt100::Parser::new(rows, columns, 100)
    }

    fn below() -> Screen<vt100::Parser> {
        Screen::below(terminal())
    }

    #[test]
    fn what_is_printed_stays_above() {
        let mut screen = below();
        show(&mut screen, "› \nready");
        screen.print("hello\nyou");
        screen.print(Line::from("b\nc".to_string().bold()));
        screen.print(Line::raw("• a text that is too long"));
        show(&mut screen, "› x\nworks");
        assert_eq!(seen(&screen), ["b", "c", "• a text that is too", "  long", "› x", "works"]);
        assert_eq!(screen.output.screen().cursor_position(), (4, 2));
        show(&mut screen, "›");
        assert_eq!(seen(&screen).last().unwrap(), "›");
        for number in 0..20 {
            screen.print(Line::raw(format!("line {number}")));
            show(&mut screen, "› \nready");
        }
        assert_eq!(seen(&screen), ["line 16", "line 17", "line 18", "line 19", "›", "ready"]);
        screen.output.screen_mut().set_scrollback(10);
        assert_eq!(seen(&screen)[0], "line 6");
        screen.output.screen_mut().set_scrollback(0);
        screen.close().unwrap();
        assert_eq!(seen(&screen).last().unwrap(), "line 19");
    }

    #[test]
    fn more_lines_than_fit_do_not_scroll() {
        let mut screen = below();
        screen.print(Line::raw("kept"));
        for _ in 0..3 {
            show(&mut screen, "1\n2\n3\n4\n5\n6\n7\n8");
        }
        show(&mut screen, "›");
        assert_eq!(seen(&screen), ["kept", "›"]);
    }

    #[test]
    fn the_whole_screen_is_given_back() {
        let mut terminal = terminal();
        terminal.process(b"before\r\n");
        let mut screen = Screen::whole(terminal).unwrap();
        show(&mut screen, "all");
        screen.print(Line::raw("after"));
        show(&mut screen, "all of it");
        assert_eq!(seen(&screen), ["all of it"]);
        screen.close().unwrap();
        assert_eq!(seen(&screen), ["before", "after"]);
    }

    #[test]
    fn nothing_that_is_shown_controls_the_terminal() {
        let mut screen = Screen::below(Vec::new());
        let text = "a\x1b[2J\x07\u{9b}31m";
        screen.print(Line::from(vec![text.to_string().red(), "日本".to_string().bold()]));
        let draw = |area: Rect, buffer: &mut Buffer| {
            Line::raw(text).render(area, buffer);
            buffer[(0, 0)].set_symbol("\x1b]0;x\x07");
            None
        };
        screen.draw(SIZE, 1, draw).unwrap();
        let written = String::from_utf8(std::mem::take(&mut screen.output)).unwrap();
        for bad in ["\x1b[2J", "\x07", "\u{9b}", "\x1b]"] {
            assert!(!written.contains(bad), "{written:?}");
        }
        assert!(written.contains("\x1b[0;31m") && written.contains("日本"), "{written:?}");
        // The same again writes nothing.
        screen.draw(SIZE, 1, draw).unwrap();
        assert!(screen.output.is_empty());
    }
}
