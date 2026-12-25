//! Places in a text, and how to move between them.

use std::rc::Rc;

pub type Line = Rc<[char]>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub row: usize,
    pub col: usize,
}

pub fn place(row: usize, col: usize) -> Place {
    Place { row, col }
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Inside,
    /// Onto the end of a line, after its last character.
    LineEnd,
    OtherLine,
    /// There was nowhere to go.
    Stuck,
}

/// Walks through a text. It can stand after the last character of a line.
pub struct Walker<'a> {
    pub lines: &'a [Line],
    pub at: Place,
    /// Whether only blanks separate words.
    pub big: bool,
}

impl Walker<'_> {
    fn char(&self) -> Option<char> {
        self.lines[self.at.row].get(self.at.col).copied()
    }

    /// 0 for blanks and the end of a line, others for the kinds of words.
    fn class(&self) -> u8 {
        self.char().map_or(0, |c| class(c, self.big))
    }

    fn on_empty_line(&self) -> bool {
        self.lines[self.at.row].is_empty()
    }

    fn forward(&mut self) -> Step {
        let length = self.lines[self.at.row].len();
        if self.at.col < length {
            self.at.col += 1;
            return if self.at.col < length { Step::Inside } else { Step::LineEnd };
        }
        if self.at.row + 1 < self.lines.len() {
            self.at = place(self.at.row + 1, 0);
            return Step::OtherLine;
        }
        Step::Stuck
    }

    fn back(&mut self) -> Step {
        if self.at.col > 0 {
            self.at.col -= 1;
            return Step::Inside;
        }
        if self.at.row > 0 {
            self.at = place(self.at.row - 1, self.lines[self.at.row - 1].len());
            return Step::OtherLine;
        }
        Step::Stuck
    }

    /// Skips characters of a class. False at the end of the text.
    fn skip(&mut self, class: u8, step: fn(&mut Self) -> Step) -> bool {
        while self.class() == class {
            if step(self) == Step::Stuck {
                return false;
            }
        }
        true
    }

    /// `w`. With `stay`, the last one does not go past the end of its line.
    pub fn next_word(&mut self, count: usize, stay: bool) -> bool {
        for left in (0..count).rev() {
            let class = self.class();
            let last_line = self.at.row + 1 == self.lines.len();
            let step = self.forward();
            let ended = matches!(step, Step::LineEnd | Step::OtherLine);
            if step == Step::Stuck || ended && last_line {
                return false;
            }
            let stops = |step| step == Step::Stuck || stay && left == 0 && step != Step::Inside;
            if ended && stay && left == 0 {
                return true;
            }
            if class != 0 {
                while self.class() == class {
                    if stops(self.forward()) {
                        return true;
                    }
                }
            }
            while self.class() == 0 {
                if self.at.col == 0 && self.on_empty_line() {
                    break;
                }
                let last_line = self.at.row + 1 == self.lines.len();
                let step = self.forward();
                if step == Step::Stuck || step != Step::Inside && last_line {
                    return true;
                }
            }
        }
        true
    }

    /// `e`. With `stop`, the end of the word it stands on counts. With
    /// `empty`, an empty line is a word.
    pub fn word_end(&mut self, count: usize, mut stop: bool, empty: bool) -> bool {
        for _ in 0..count {
            let class = self.class();
            if self.forward() == Step::Stuck {
                return false;
            }
            if self.class() == class && class != 0 {
                if !self.skip(class, Self::forward) {
                    return false;
                }
            } else if !stop || class == 0 {
                while self.class() == 0 {
                    if empty && self.on_empty_line() {
                        return true;
                    }
                    if self.forward() == Step::Stuck {
                        return false;
                    }
                }
                let class = self.class();
                if !self.skip(class, Self::forward) {
                    return false;
                }
            }
            self.back();
            stop = false;
        }
        true
    }

    /// `b`
    pub fn word_start(&mut self, count: usize) -> bool {
        'count: for _ in 0..count {
            if self.back() == Step::Stuck {
                return false;
            }
            while self.class() == 0 {
                if self.at.col == 0 && self.on_empty_line() {
                    continue 'count;
                }
                if self.back() == Step::Stuck {
                    return true;
                }
            }
            let class = self.class();
            if !self.skip(class, Self::back) {
                return true;
            }
            self.forward();
        }
        true
    }

    /// `ge`
    pub fn last_word_end(&mut self, count: usize) -> bool {
        for _ in 0..count {
            let class = self.class();
            if self.back() == Step::Stuck {
                return false;
            }
            if class != 0 && !self.skip(class, Self::back) {
                return true;
            }
            while self.class() == 0 {
                if self.at.col == 0 && self.on_empty_line() {
                    break;
                }
                if self.back() == Step::Stuck {
                    return true;
                }
            }
        }
        true
    }

    /// The bracket that belongs to the one it stands on.
    pub fn matching(&mut self) -> bool {
        const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
        let line = &self.lines[self.at.row];
        let is_bracket = |c: &char| PAIRS.iter().any(|(open, close)| c == open || c == close);
        let Some(offset) = line[self.at.col.min(line.len())..].iter().position(is_bracket) else {
            return false;
        };
        self.at.col += offset;
        let here = line[self.at.col];
        let Some((open, close)) = PAIRS.into_iter().find(|(open, close)| here == *open || here == *close)
        else {
            return false;
        };
        let (other, step): (_, fn(&mut Self) -> Step) =
            if here == open { (close, Self::forward) } else { (open, Self::back) };
        let mut depth = 1;
        while depth > 0 {
            if step(self) == Step::Stuck {
                return false;
            }
            match self.char() {
                Some(c) if c == here => depth += 1,
                Some(c) if c == other => depth -= 1,
                _ => {}
            }
        }
        true
    }

    /// The opening bracket around the place, which may be on it.
    pub fn enclosing(&mut self, open: char, close: char, count: usize) -> bool {
        let mut depth = count - usize::from(self.char() == Some(open));
        if depth == 0 {
            return true;
        }
        loop {
            if self.back() == Step::Stuck {
                return false;
            }
            match self.char() {
                Some(c) if c == close => depth += 1,
                Some(c) if c == open => {
                    depth -= 1;
                    if depth == 0 {
                        return true;
                    }
                }
                _ => {}
            }
        }
    }
}

pub fn class(c: char, big: bool) -> u8 {
    match c {
        ' ' | '\t' | '\u{a0}' => 0,
        _ if big => 1,
        _ if c.is_alphanumeric() || c == '_' => 2,
        _ => 1,
    }
}

/// Where the first character that is not blank is, or the last one.
pub fn first_filled(line: &[char]) -> usize {
    line.iter().position(|c| *c != ' ' && *c != '\t').unwrap_or(line.len().saturating_sub(1))
}

/// The blanks a line starts with.
pub fn indent(line: &[char]) -> &[char] {
    &line[..line.iter().position(|c| *c != ' ' && *c != '\t').unwrap_or(line.len())]
}

pub fn is_blank(line: &[char]) -> bool {
    line.iter().all(|c| *c == ' ' || *c == '\t')
}

impl Walker<'_> {
    /// One character back, over the end of a line as well.
    pub fn step_back(&mut self) {
        self.back();
    }

    /// One character on, over the end of a line as well.
    pub fn step_on(&mut self) {
        self.forward();
    }

    /// The place, but on a character if the line has any.
    pub fn clip(&self) -> Place {
        place(self.at.row, self.at.col.min(self.lines[self.at.row].len().saturating_sub(1)))
    }
}
