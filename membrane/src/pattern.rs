//! Regular expressions of the simple kind. Each becomes an automaton, which
//! both decides if a text matches and answers whether there is any text that
//! matches several of them.

use std::collections::{HashSet, VecDeque};
use std::fmt;

use regex_automata::dfa::{Automaton, StartKind, dense};
use regex_automata::nfa::thompson;
use regex_automata::util::primitives::StateID;
use regex_automata::util::start;
use regex_automata::{Anchored, MatchKind};
use regex_syntax::ast::{self, Ast, ClassSetItem, GroupKind};

/// Where a search for a common text gives up.
const MAX_STATES: usize = 300_000;

pub struct Pattern {
    pub text: String,
    automaton: dense::DFA<Vec<u32>>,
    start: StateID,
}

impl fmt::Debug for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pattern({})", self.text)
    }
}

/// Finds what is not simple, or does not mean what most people think.
struct Simple;

impl ast::Visitor for Simple {
    type Output = ();
    type Err = &'static str;

    fn finish(self) -> Result<(), Self::Err> {
        Ok(())
    }

    fn visit_pre(&mut self, part: &Ast) -> Result<(), Self::Err> {
        match part {
            Ast::Assertion(_) => Err(
                "a pattern always covers the whole text, so it has no ^, $ or \\b. For the character, write [$] or \\^",
            ),
            Ast::Flags(_) => Err("a pattern has no flags such as (?i)"),
            Ast::Group(group) => match &group.kind {
                GroupKind::NonCapturing(flags) if !flags.items.is_empty() => {
                    Err("a pattern has no flags such as (?i)")
                }
                _ => Ok(()),
            },
            Ast::ClassPerl(_) | Ast::ClassUnicode(_) => Err(CLASS),
            _ => Ok(()),
        }
    }

    fn visit_class_set_item_pre(&mut self, item: &ClassSetItem) -> Result<(), Self::Err> {
        match item {
            ClassSetItem::Perl(_) | ClassSetItem::Unicode(_) => Err(CLASS),
            _ => Ok(()),
        }
    }
}

const CLASS: &str = "write out which characters, such as [0-9], since \\d also means digits in other scripts";

impl Pattern {
    pub fn new(text: &str) -> Result<Self, String> {
        let wrong = |error: String| {
            // The last line says what, the others show where.
            let last = error.lines().last().unwrap_or_default().trim_start_matches("error: ").to_string();
            format!("the pattern {text} is not valid: {last}")
        };
        let tree = ast::parse::Parser::new().parse(text).map_err(|error| wrong(error.to_string()))?;
        ast::visit(&tree, Simple)?;
        let automaton = dense::Builder::new()
            .configure(
                dense::Config::new()
                    // Not only the match that is preferred: any that covers the text.
                    .match_kind(MatchKind::All)
                    .start_kind(StartKind::Anchored)
                    .dfa_size_limit(Some(8 << 20))
                    .determinize_size_limit(Some(8 << 20)),
            )
            .thompson(thompson::Config::new().nfa_size_limit(Some(1 << 20)))
            .build(text)
            .map_err(|_| format!("the pattern {text} is too complicated"))?;
        let start = automaton
            .start_state(&start::Config::new().anchored(Anchored::Yes))
            .map_err(|error| wrong(error.to_string()))?;
        Ok(Pattern { text: text.to_string(), automaton, start })
    }

    fn accepts(&self, state: StateID) -> bool {
        self.automaton.is_match_state(self.automaton.next_eoi_state(state))
    }

    /// Whether it covers all of a text.
    pub fn matches(&self, text: &str) -> bool {
        let state = text.bytes().fold(self.start, |state, byte| self.automaton.next_state(state, byte));
        self.accepts(state)
    }
}

pub enum Common {
    Text(String),
    Nothing,
    /// The search took too long.
    Unknown,
}

/// One of the shortest texts that all patterns match and that has no control
/// characters but tabs and new lines.
pub fn common(patterns: &[&Pattern], longest: usize) -> Common {
    // Texts that are easy to read come first.
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric();
    let mut bytes: Vec<u8> = (b' '..=255).filter(|byte| *byte != 0x7f).chain(*b"\t\n").collect();
    bytes.sort_by_key(|byte| (!is_plain(*byte), *byte < b'a'));

    struct Step {
        states: Vec<StateID>,
        from: usize,
        byte: u8,
    }
    let mut steps =
        vec![Step { states: patterns.iter().map(|pattern| pattern.start).collect(), from: 0, byte: 0 }];
    let mut waiting = VecDeque::from([(0, 0)]);
    let mut done = HashSet::new();
    while let Some((at, length)) = waiting.pop_front() {
        if !done.insert(steps[at].states.clone()) {
            continue;
        }
        if patterns.iter().zip(&steps[at].states).all(|(pattern, state)| pattern.accepts(*state)) {
            let mut text = Vec::new();
            let mut step = at;
            while step != 0 {
                text.push(steps[step].byte);
                step = steps[step].from;
            }
            text.reverse();
            // Patterns only match valid text.
            return String::from_utf8(text).map_or(Common::Unknown, Common::Text);
        }
        if steps.len() > MAX_STATES {
            return Common::Unknown;
        }
        for &byte in &bytes {
            // The second and later bytes of a character do not add to the length.
            let is_same_character = byte & 0xc0 == 0x80;
            let length = length + usize::from(!is_same_character);
            let states: Vec<StateID> = patterns
                .iter()
                .zip(&steps[at].states)
                .map(|(pattern, state)| pattern.automaton.next_state(*state, byte))
                .collect();
            let is_dead =
                patterns.iter().zip(&states).any(|(pattern, state)| pattern.automaton.is_dead_state(*state));
            if length > longest || is_dead || done.contains(&states) {
                continue;
            }
            steps.push(Step { states, from: at, byte });
            let next = (steps.len() - 1, length);
            if is_same_character { waiting.push_front(next) } else { waiting.push_back(next) }
        }
    }
    Common::Nothing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_cover_the_whole_text() {
        for (pattern, yes, no) in [
            ("start|stop", vec!["start", "stop"], vec!["start now", "please stop", "", "starto"]),
            (
                "[A-Z]{2}-[0-9]{6}",
                vec!["AB-123456"],
                vec!["xxAB-123456", "AB-1234567", "AB-123456\n", "AB-12345٣"],
            ),
            ("a*?", vec!["", "aaa"], vec!["b"]),
            ("a|ab", vec!["a", "ab"], vec!["abb"]),
            (".", vec!["x", "ö", "😀"], vec!["", "\n", "xx"]),
        ] {
            let compiled = Pattern::new(pattern).unwrap();
            for text in yes {
                assert!(compiled.matches(text), "{pattern} {text:?}");
            }
            for text in no {
                assert!(!compiled.matches(text), "{pattern} {text:?}");
            }
        }
    }

    #[test]
    fn only_simple_patterns() {
        for pattern in [
            "^a",
            "a$",
            r"\bx",
            r"\d",
            r"[\w]",
            r"\pL",
            "(?i)a",
            "(?i:a)",
            "(?=a)",
            r"(a)\1",
            "(",
            "a{100000}{100000}",
        ] {
            assert!(Pattern::new(pattern).is_err(), "{pattern}");
        }
        for pattern in ["(?:a)", "(a)", r"\.", "[[:digit:]]", r"[$]\^"] {
            assert!(Pattern::new(pattern).is_ok(), "{pattern}");
        }
    }

    #[test]
    fn common_texts_are_found() {
        let find = |patterns: &[&str], longest| {
            let patterns: Vec<Pattern> = patterns.iter().map(|text| Pattern::new(text).unwrap()).collect();
            match common(&patterns.iter().collect::<Vec<_>>(), longest) {
                Common::Text(text) => Some(text),
                Common::Nothing => None,
                Common::Unknown => panic!("{patterns:?}"),
            }
        };
        assert_eq!(find(&[], 5).as_deref(), Some(""));
        assert_eq!(find(&["[a-z]+", "[x-z0-9]{3}"], 5).as_deref(), Some("xxx"));
        assert_eq!(find(&["[a-z]+", "[x-z0-9]{3}"], 2), None);
        assert_eq!(find(&["a.*", ".*b"], 9).as_deref(), Some("ab"));
        assert_eq!(find(&["[a-c]*", "[d-f]+"], 9), None);
        assert_eq!(find(&["ö{3}"], 3).as_deref(), Some("ööö"));
        assert_eq!(find(&["\u{7}"], 3), None);
    }
}
