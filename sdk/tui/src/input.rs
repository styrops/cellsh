//! A field where a person types, with several lines and what was typed before.

use unicode_segmentation::UnicodeSegmentation;

use crate::keys::Key;
use crate::text::{plain, width};

#[derive(Default)]
pub struct Input {
    text: String,
    /// Where the cursor is, in bytes.
    at: usize,
    history: Vec<String>,
    /// Which of the history is shown, and what was typed before that.
    shown: Option<(usize, String)>,
}

impl Input {
    /// With what was typed before, the newest last.
    pub fn new(history: Vec<String>) -> Self {
        Input { history, ..Input::default() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.at = text.len();
        self.shown = None;
    }

    pub fn insert(&mut self, text: &str) {
        self.text.insert_str(self.at, text);
        self.at += text.len();
        self.shown = None;
    }

    /// Empties the field, and gives what was in it.
    pub fn take(&mut self) -> String {
        let text = std::mem::take(&mut self.text);
        (self.at, self.shown) = (0, None);
        if !text.trim().is_empty() && self.history.last() != Some(&text) {
            self.history.push(text.clone());
        }
        text
    }

    fn line(&self) -> (usize, usize) {
        let start = self.text[..self.at].rfind('\n').map_or(0, |at| at + 1);
        let end = self.text[self.at..].find('\n').map_or(self.text.len(), |at| self.at + at);
        (start, end)
    }

    fn before(&self) -> usize {
        self.text[..self.at].grapheme_indices(true).next_back().map_or(0, |(at, _)| at)
    }

    fn after(&self) -> usize {
        self.at + self.text[self.at..].graphemes(true).next().map_or(0, str::len)
    }

    fn word_before(&self) -> usize {
        let start = self.text[..self.at].trim_end();
        start.char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(0, |(at, c)| at + c.len_utf8())
    }

    fn word_after(&self) -> usize {
        let rest = &self.text[self.at..];
        let word = rest.len() - rest.trim_start().len();
        self.at + word + rest[word..].find(char::is_whitespace).unwrap_or(rest.len() - word)
    }

    fn remove(&mut self, from: usize, to: usize) {
        self.text.replace_range(from..to, "");
        self.at = from;
        self.shown = None;
    }

    /// Goes to the same place in the line above or below. False if there is
    /// none.
    fn go(&mut self, up: bool) -> bool {
        let (start, end) = self.line();
        let column = self.text[start..self.at].graphemes(true).count();
        let line = if up {
            let Some(end) = start.checked_sub(1) else { return false };
            self.text[..end].rfind('\n').map_or(0, |at| at + 1)..end
        } else {
            if end == self.text.len() {
                return false;
            }
            end + 1..self.text[end + 1..].find('\n').map_or(self.text.len(), |at| end + 1 + at)
        };
        let length: usize = self.text[line.clone()].graphemes(true).take(column).map(str::len).sum();
        self.at = line.start + length;
        true
    }

    fn recall(&mut self, older: bool) {
        let (now, typed) = self.shown.take().unwrap_or((self.history.len(), self.text.clone()));
        let next = if older { now.saturating_sub(1) } else { now + 1 };
        let text = self.history.get(next).cloned().unwrap_or_else(|| typed.clone());
        if self.history.is_empty() || !older && now >= self.history.len() {
            return;
        }
        self.at = text.len();
        self.text = text;
        self.shown = (next < self.history.len()).then_some((next, typed));
    }

    /// Does what a key means here. False if it means nothing, as for Enter,
    /// which is for the program.
    pub fn press(&mut self, key: Key) -> bool {
        let (start, end) = self.line();
        match key {
            Key::Char(c) => self.insert(c.encode_utf8(&mut [0; 4])),
            Key::AltEnter | Key::Ctrl('j') => self.insert("\n"),
            Key::Backspace => self.remove(self.before(), self.at),
            Key::Delete => {
                let (at, after) = (self.at, self.after());
                self.remove(at, after);
            }
            Key::DeleteWord | Key::Ctrl('w') => self.remove(self.word_before(), self.at),
            Key::Ctrl('u') => self.remove(start, self.at),
            Key::Ctrl('k') => {
                let at = self.at;
                self.remove(at, end);
            }
            Key::Left | Key::Ctrl('b') => self.at = self.before(),
            Key::Right | Key::Ctrl('f') => self.at = self.after(),
            Key::WordLeft | Key::Alt('b') => self.at = self.word_before(),
            Key::WordRight | Key::Alt('f') => self.at = self.word_after(),
            Key::Home | Key::Ctrl('a') => self.at = start,
            Key::End | Key::Ctrl('e') => self.at = end,
            Key::Up | Key::Ctrl('p') => {
                if !self.go(true) {
                    self.recall(true);
                }
            }
            Key::Down | Key::Ctrl('n') => {
                if !self.go(false) {
                    self.recall(false);
                }
            }
            _ => return false,
        }
        true
    }

    /// The lines as they fit in so many columns, and the column and line of
    /// the cursor.
    pub fn lines(&self, columns: usize) -> (Vec<String>, (usize, usize)) {
        let columns = columns.max(2);
        let (mut lines, mut used) = (vec![String::new()], 0);
        let mut cursor = (0, 0);
        for (at, part) in self.text.grapheme_indices(true) {
            if at == self.at {
                cursor = (used, lines.len() - 1);
            }
            if part == "\n" {
                lines.push(String::new());
                used = 0;
                continue;
            }
            let part = plain(part);
            let wide = width(&part);
            if used + wide > columns {
                lines.push(String::new());
                used = 0;
                if at == self.at {
                    cursor = (0, lines.len() - 1);
                }
            }
            used += wide;
            if let Some(line) = lines.last_mut() {
                line.push_str(&part);
            }
        }
        if self.at == self.text.len() {
            if used >= columns {
                lines.push(String::new());
                used = 0;
            }
            cursor = (used, lines.len() - 1);
        }
        (lines, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(input: &mut Input, keys: &[Key]) {
        for key in keys {
            assert!(input.press(*key), "{key:?}");
        }
    }

    #[test]
    fn typing_and_changing() {
        let mut input = Input::default();
        input.insert("check the pumps");
        press(&mut input, &[Key::WordLeft, Key::DeleteWord]);
        assert_eq!(input.text(), "check pumps");
        press(&mut input, &[Key::Home, Key::Delete, Key::Char('C'), Key::End, Key::Backspace]);
        assert_eq!(input.text(), "Check pump");
        press(
            &mut input,
            &[Key::AltEnter, Key::Char('å'), Key::Up, Key::Char('x'), Key::Down, Key::Ctrl('u')],
        );
        assert_eq!(input.text(), "Cxheck pump\n");
        assert!(!input.press(Key::Enter));
        // A family is one character for a person.
        input.set("a👨‍👩‍👧");
        press(&mut input, &[Key::Backspace]);
        assert_eq!(input.text(), "a");
    }

    #[test]
    fn what_was_typed_before_comes_back() {
        let mut input = Input::new(vec!["one".to_string()]);
        input.insert("two");
        assert_eq!(input.take(), "two");
        input.insert("new");
        for (key, text) in [
            (Key::Up, "two"),
            (Key::Up, "one"),
            (Key::Up, "one"),
            (Key::Down, "two"),
            (Key::Down, "new"),
            (Key::Down, "new"),
        ] {
            press(&mut input, &[key]);
            assert_eq!(input.text(), text);
        }
    }

    #[test]
    fn the_cursor_is_where_the_text_is() {
        let mut input = Input::default();
        assert_eq!(input.lines(4), (vec![String::new()], (0, 0)));
        input.insert("abcd");
        assert_eq!(input.lines(4), (vec!["abcd".to_string(), String::new()], (0, 1)));
        input.insert("e\nf");
        assert_eq!(input.lines(4).1, (1, 2));
        input.set("日本語");
        assert_eq!(input.lines(4), (vec!["日本".to_string(), "語".to_string()], (2, 1)));
        press(&mut input, &[Key::Left]);
        assert_eq!(input.lines(4).1, (0, 1));
    }
}
