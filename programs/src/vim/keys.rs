//! Keys, and how a terminal sends them.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Esc,
    Enter,
    Tab,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    /// What comes until the end is pasted, not typed.
    PasteStart,
    PasteEnd,
    /// Never typed: `.` selects as much text as the last change did.
    Reselect,
}

/// Turns bytes into keys. What is not complete stays in `bytes`, unless
/// `ended`: then nothing more follows for a while.
pub fn read(bytes: &mut Vec<u8>, ended: bool) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let rest = &bytes[at..];
        let (key, length) = match byte {
            0x1b => match escape(rest) {
                Some(found) => found,
                None if ended => (Some(Key::Esc), 1),
                None => break,
            },
            b'\r' | b'\n' => (Some(Key::Enter), 1),
            b'\t' => (Some(Key::Tab), 1),
            0x7f | 0x08 => (Some(Key::Backspace), 1),
            0..0x20 => (Some(Key::Ctrl((byte | 0x60) as char)), 1),
            _ => {
                let length = match byte {
                    0xf0.. => 4,
                    0xe0.. => 3,
                    0xc0.. => 2,
                    _ => 1,
                };
                match rest.get(..length) {
                    Some(part) => (
                        std::str::from_utf8(part).ok().and_then(|text| text.chars().next()).map(Key::Char),
                        length,
                    ),
                    None if ended => (None, rest.len()),
                    None => break,
                }
            }
        };
        keys.extend(key);
        at += length;
    }
    bytes.drain(..at);
    keys
}

/// The key of an escape sequence and its length. `None` if it goes on.
fn escape(bytes: &[u8]) -> Option<(Option<Key>, usize)> {
    match bytes.get(1)? {
        b'O' => Some((letter(*bytes.get(2)?), 3)),
        b'[' => {
            let end = 2 + bytes[2..].iter().position(|byte| (0x40..0x7f).contains(byte))?;
            let key = match (&bytes[2..end], bytes[end]) {
                (number, b'~') => match number.split(|byte| *byte == b';').next().unwrap_or_default() {
                    b"1" | b"7" => Some(Key::Home),
                    b"3" => Some(Key::Delete),
                    b"4" | b"8" => Some(Key::End),
                    b"5" => Some(Key::PageUp),
                    b"6" => Some(Key::PageDown),
                    b"200" => Some(Key::PasteStart),
                    b"201" => Some(Key::PasteEnd),
                    _ => None,
                },
                (_, byte) => letter(byte),
            };
            Some((key, end + 1))
        }
        // Escape, and then another key.
        _ => Some((Some(Key::Esc), 1)),
    }
}

fn letter(byte: u8) -> Option<Key> {
    Some(match byte {
        b'A' => Key::Up,
        b'B' => Key::Down,
        b'C' => Key::Right,
        b'D' => Key::Left,
        b'H' => Key::Home,
        b'F' => Key::End,
        _ => return None,
    })
}
