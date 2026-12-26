//! What a terminal sends when a key is pressed.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Key(Key),
    /// Text that came at once, with new lines as `\n`.
    Paste(String),
    /// The new columns and rows.
    Size(u16, u16),
    /// The terminal is gone.
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// A letter with Ctrl, in small.
    Ctrl(char),
    Alt(char),
    Enter,
    /// Enter with Alt, for a new line in a text.
    AltEnter,
    Tab,
    BackTab,
    Backspace,
    /// Backspace with Alt or Ctrl.
    DeleteWord,
    Delete,
    Escape,
    Up,
    Down,
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
    PageUp,
    PageDown,
}

const PASTE: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// Makes events of the bytes from a terminal, also if a key comes in parts.
#[derive(Default)]
pub struct Keys {
    bytes: Vec<u8>,
    /// No more is to come of the key that has begun.
    over: bool,
}

/// What the bytes begin with.
enum Found {
    Event(Option<Event>, usize),
    /// More has to come first.
    Part,
}

impl Keys {
    pub fn add(&mut self, bytes: &[u8]) {
        self.bytes.extend(bytes);
        self.over = false;
    }

    /// Whether a key has begun of which the rest may still come.
    pub fn is_waiting(&self) -> bool {
        !self.bytes.is_empty() && !self.bytes.starts_with(PASTE)
    }

    /// Says that no more came.
    pub fn is_over(&mut self) {
        self.over = true;
    }

    pub fn event(&mut self) -> Option<Event> {
        while !self.bytes.is_empty() {
            match find(&self.bytes) {
                Found::Event(event, length) => {
                    self.bytes.drain(..length);
                    if event.is_some() {
                        return event;
                    }
                }
                Found::Part if self.over && !self.bytes.starts_with(PASTE) => {
                    let is_escape = self.bytes.remove(0) == 0x1b;
                    if is_escape {
                        return Some(Event::Key(Key::Escape));
                    }
                }
                Found::Part => return None,
            }
        }
        None
    }
}

fn find(bytes: &[u8]) -> Found {
    let key = |key, length| Found::Event(Some(Event::Key(key)), length);
    match bytes {
        [0x1b] => Found::Part,
        [0x1b, b'[' | b'O'] => Found::Part,
        [0x1b, b'O', letter, ..] => Found::Event(moves(*letter, 1).map(Event::Key), 3),
        [0x1b, b'[', rest @ ..] => {
            if let Some(text) = bytes.strip_prefix(PASTE) {
                let Some(length) = text.windows(PASTE_END.len()).position(|part| part == PASTE_END) else {
                    return Found::Part;
                };
                let pasted =
                    String::from_utf8_lossy(&text[..length]).replace("\r\n", "\n").replace('\r', "\n");
                return Found::Event(Some(Event::Paste(pasted)), PASTE.len() + length + PASTE_END.len());
            }
            let Some(end) = rest.iter().position(|byte| (0x40..=0x7e).contains(byte)) else {
                return Found::Part;
            };
            Found::Event(sequence(&rest[..end], rest[end]).map(Event::Key), end + 3)
        }
        [0x1b, b'\r' | b'\n', ..] => key(Key::AltEnter, 2),
        [0x1b, 0x7f | 8, ..] => key(Key::DeleteWord, 2),
        [0x1b, 0x1b, ..] => key(Key::Escape, 1),
        [0x1b, rest @ ..] => match character(rest) {
            Some((c, length)) => key(Key::Alt(c), length + 1),
            None => Found::Part,
        },
        [b'\r', ..] => key(Key::Enter, 1),
        [b'\t', ..] => key(Key::Tab, 1),
        [0x7f, ..] => key(Key::Backspace, 1),
        [8, ..] => key(Key::DeleteWord, 1),
        [byte @ 1..=26, ..] => key(Key::Ctrl((byte + b'a' - 1) as char), 1),
        [0..=31, ..] => Found::Event(None, 1),
        _ => match character(bytes) {
            Some((c, length)) => key(Key::Char(c), length),
            None => Found::Part,
        },
    }
}

/// The first character and its length. What is no text becomes a mark.
fn character(bytes: &[u8]) -> Option<(char, usize)> {
    let start = &bytes[..bytes.len().min(4)];
    let valid = match std::str::from_utf8(start) {
        Ok(text) => text,
        Err(error) if error.valid_up_to() > 0 => std::str::from_utf8(&start[..error.valid_up_to()]).ok()?,
        Err(error) => return error.error_len().map(|length| (char::REPLACEMENT_CHARACTER, length)),
    };
    valid.chars().next().map(|c| (c, c.len_utf8()))
}

/// Keys that move, with the number for Shift, Alt and Ctrl.
fn moves(letter: u8, modifier: u8) -> Option<Key> {
    Some(match (letter, modifier) {
        (b'A', _) => Key::Up,
        (b'B', _) => Key::Down,
        (b'C', 3 | 5) => Key::WordRight,
        (b'D', 3 | 5) => Key::WordLeft,
        (b'C', _) => Key::Right,
        (b'D', _) => Key::Left,
        (b'H', _) => Key::Home,
        (b'F', _) => Key::End,
        (b'Z', _) => Key::BackTab,
        (b'M', _) => Key::Enter,
        _ => return None,
    })
}

fn sequence(numbers: &[u8], letter: u8) -> Option<Key> {
    let mut numbers = numbers
        .split(|byte| *byte == b';')
        .map(|part| std::str::from_utf8(part).ok().and_then(|text| text.parse::<u32>().ok()).unwrap_or(1));
    let (first, modifier) = (numbers.next().unwrap_or(1), numbers.next().unwrap_or(1));
    if letter != b'~' {
        return moves(letter, u8::try_from(modifier).unwrap_or(1));
    }
    Some(match first {
        1 | 7 => Key::Home,
        3 => Key::Delete,
        4 | 8 => Key::End,
        5 => Key::PageUp,
        6 => Key::PageDown,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(keys: &mut Keys) -> Vec<Event> {
        std::iter::from_fn(|| keys.event()).collect()
    }

    #[test]
    fn keys_are_known_wherever_the_parts_end() {
        let bytes =
            "aå😀\x1b[A\x1b[1;5C\x1bOH\x1b[3~\x1b\r\x1bb\r\x03\x1b[200~x\r\ny\x1b[A\x1b[201~\x1b[99~z";
        let expected = [
            Event::Key(Key::Char('a')),
            Event::Key(Key::Char('å')),
            Event::Key(Key::Char('😀')),
            Event::Key(Key::Up),
            Event::Key(Key::WordRight),
            Event::Key(Key::Home),
            Event::Key(Key::Delete),
            Event::Key(Key::AltEnter),
            Event::Key(Key::Alt('b')),
            Event::Key(Key::Enter),
            Event::Key(Key::Ctrl('c')),
            Event::Paste("x\ny\x1b[A".to_string()),
            Event::Key(Key::Char('z')),
        ];
        for size in 1..=bytes.len() {
            let (mut keys, mut events) = (Keys::default(), Vec::new());
            for part in bytes.as_bytes().chunks(size) {
                keys.add(part);
                events.extend(all(&mut keys));
            }
            assert_eq!(events, expected, "{size}");
        }
    }

    #[test]
    fn escape_is_a_key_when_nothing_follows() {
        let mut keys = Keys::default();
        keys.add(b"\x1b");
        assert_eq!(keys.event(), None);
        assert!(keys.is_waiting());
        keys.is_over();
        assert_eq!(keys.event(), Some(Event::Key(Key::Escape)));
        keys.add(b"\xff\xffa");
        assert_eq!(all(&mut keys).last(), Some(&Event::Key(Key::Char('a'))));
    }
}
