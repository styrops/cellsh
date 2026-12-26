//! A small program that works in a cell and outside. Enter keeps a line, and
//! Esc ends it.
//!
//!     cargo run --example notes
//!     cargo build --release --example notes --target wasm32-wasip1

use std::io;
use std::time::Duration;

use cellsh_tui::{Event, Input, Key, Line, Position, Screen, Stylize, Terminal};

fn main() -> io::Result<()> {
    let mut terminal = Terminal::open()?;
    let mut screen = Screen::below(io::stdout());
    let (mut input, mut count) = (Input::default(), 0);
    loop {
        let size = terminal.size();
        let (lines, cursor) = input.lines(usize::from(size.0).saturating_sub(2));
        let height = lines.len() as u16 + 1;
        screen.draw(size, height, |area, buffer| {
            for (row, line) in (0..area.height).zip(&lines) {
                buffer.set_line(0, row, &Line::from(vec!["› ".blue(), line.as_str().into()]), area.width);
            }
            let status = format!("{count} notes · Enter keeps it, Esc ends").dim();
            buffer.set_line(0, area.height - 1, &status.into(), area.width);
            Some(Position::new(cursor.0 as u16 + 2, cursor.1 as u16))
        })?;
        match terminal.event(Duration::from_secs(1))? {
            Some(Event::Key(Key::Escape | Key::Ctrl('c' | 'd')) | Event::End) => return Ok(()),
            Some(Event::Key(Key::Enter)) if !input.is_empty() => {
                count += 1;
                screen.print(Line::from(vec![format!("{count}. ").dim(), input.take().bold()]));
            }
            Some(Event::Key(key)) => drop(input.press(key)),
            Some(Event::Paste(text)) => input.insert(&text),
            Some(Event::Size(..)) | None => {}
        }
    }
}
