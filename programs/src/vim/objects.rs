//! Parts of a text that belong together: `iw`, `a"`, `i(`, `ip` and so on.

use super::Editor;
use super::text::{Place, Walker, class, is_blank, place};

/// A part of the text. The end comes after its last character.
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub start: Place,
    pub end: Place,
    /// Whether it is made of whole lines.
    pub whole: bool,
}

impl Editor {
    pub(super) fn object(&self, around: bool, name: char, count: usize) -> Option<Region> {
        match name {
            'w' | 'W' => self.word(around, name == 'W', count),
            '"' | '\'' | '`' => self.quoted(around, name),
            '(' | ')' | 'b' => self.brackets(around, '(', ')', count),
            '{' | '}' | 'B' => self.brackets(around, '{', '}', count),
            '[' | ']' => self.brackets(around, '[', ']', count),
            '<' | '>' => self.brackets(around, '<', '>', count),
            'p' => self.paragraph(around, count),
            _ => None,
        }
    }

    fn word(&self, around: bool, big: bool, count: usize) -> Option<Region> {
        let row = self.cursor.row;
        let kind = |at: Place| self.lines[at.row].get(at.col).map_or(0, |c| class(*c, big));
        let start_of_run = |at: Place| {
            let line = &self.lines[at.row][..at.col];
            place(
                at.row,
                line.iter().rposition(|c| class(*c, big) != kind(at)).map_or(0, |before| before + 1),
            )
        };
        let mut start = start_of_run(self.cursor);
        if !around {
            let line = self.line();
            let mut end = start.col;
            for _ in 0..count {
                let first = line.get(end).map(|c| class(*c, big));
                end += line[end..].iter().take_while(|c| Some(class(**c, big)) == first).count();
            }
            return Some(Region { start, end: place(row, end), whole: false });
        }

        // A word takes the blanks after it, and blanks take the word after them.
        let on_blank = kind(self.cursor) == 0;
        let mut walker = Walker { lines: &self.lines, at: self.cursor, big };
        let mut end = self.cursor;
        for left in (0..count).rev() {
            if kind(walker.at) == 0 {
                if !walker.word_end(1, true, true) {
                    return None;
                }
                end = place(walker.at.row, (walker.at.col + 1).min(self.lines[walker.at.row].len()));
            } else {
                walker.next_word(1, true);
                end = walker.at;
                if end.col == 0 && end.row > row {
                    end = place(end.row - 1, self.lines[end.row - 1].len());
                }
            }
            walker.at = end;
            if left > 0 && end.col == self.lines[end.row].len() {
                if end.row + 1 == self.lines.len() {
                    return None;
                }
                walker.at = place(end.row + 1, 0);
            }
        }
        let mut last = Walker { lines: &self.lines, at: end, big };
        last.step_back();
        if !on_blank && (kind(last.at) != 0 || end.col == 0) {
            // Without blanks after it, the ones before belong to it, but an
            // indent stays.
            if start.col > 0 {
                let before = start_of_run(place(row, start.col - 1));
                if before.col > 0 && kind(before) == 0 {
                    start = before;
                }
            }
        }
        Some(Region { start, end, whole: false })
    }

    fn quoted(&self, around: bool, mark: char) -> Option<Region> {
        let row = self.cursor.row;
        let line = self.line();
        let mut marks = Vec::new();
        let mut at = 0;
        while at < line.len() {
            match line[at] {
                '\\' => at += 1,
                c if c == mark => marks.push(at),
                _ => {}
            }
            at += 1;
        }
        let col = self.cursor.col;
        let pair = if marks.contains(&col) {
            marks
                .as_chunks::<2>()
                .0
                .iter()
                .find(|pair| pair.contains(&col))
                .map(|[first, last]| (*first, *last))
        } else {
            let before = marks.iter().rposition(|at| *at < col).unwrap_or(0);
            marks.get(before).copied().zip(marks.get(before + 1).copied())
        };
        let (mut start, mut end) = pair?;
        if around {
            end += 1;
            let blanks = line[end..].iter().take_while(|c| **c == ' ' || **c == '\t').count();
            end += blanks;
            if blanks == 0 {
                start -= line[..start].iter().rev().take_while(|c| **c == ' ' || **c == '\t').count();
            }
        } else {
            start += 1;
        }
        Some(Region { start: place(row, start), end: place(row, end), whole: false })
    }

    fn brackets(&self, around: bool, open: char, close: char, count: usize) -> Option<Region> {
        let mut walker = Walker { lines: &self.lines, at: self.cursor, big: false };
        if !walker.enclosing(open, close, count) {
            // The next one will do.
            walker.at = self.cursor;
            while self.lines[walker.at.row].get(walker.at.col) != Some(&open) {
                let before = walker.at;
                walker.step_on();
                if walker.at == before {
                    return None;
                }
            }
        }
        let first = walker.at;
        let mut depth = 0;
        let (mut row, mut col) = (first.row, first.col);
        let last = loop {
            match self.lines.get(row)?.get(col) {
                Some(c) if *c == open => depth += 1,
                Some(c) if *c == close => {
                    depth -= 1;
                    if depth == 0 {
                        break place(row, col);
                    }
                }
                Some(_) => {}
                None => {
                    (row, col) = (row + 1, 0);
                    continue;
                }
            }
            col += 1;
        };
        if around {
            return Some(Region { start: first, end: place(last.row, last.col + 1), whole: false });
        }
        let mut start = place(first.row, first.col + 1);
        let mut end = last;
        if start.row < end.row && start.col == self.lines[start.row].len() {
            start = place(start.row + 1, 0);
        }
        if start.row < end.row && is_blank(&self.lines[end.row][..end.col]) {
            end.col = 0;
        }
        Some(Region { start, end: end.max(start), whole: false })
    }

    fn paragraph(&self, around: bool, count: usize) -> Option<Region> {
        let lines = &self.lines;
        let blank = |row: usize| lines.get(row).map(|line| is_blank(line));
        let run = |mut row: usize| {
            let first = blank(row);
            while row < lines.len() && blank(row) == first {
                row += 1;
            }
            row
        };
        let mut start = self.cursor.row;
        while start > 0 && blank(start - 1) == blank(self.cursor.row) {
            start -= 1;
        }
        let mut end = start;
        for _ in 0..count {
            if end == lines.len() {
                return None;
            }
            end = run(end);
            if around && end < lines.len() {
                end = run(end);
            } else if around {
                // Nothing follows, so the blank lines before belong to it.
                if blank(self.cursor.row) == Some(true) {
                    return None;
                }
                while start > 0 && blank(start - 1) == Some(true) {
                    start -= 1;
                }
            }
        }
        Some(Region { start: place(start, 0), end: place(end - 1, 0), whole: true })
    }
}
