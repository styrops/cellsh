//! Colours for text: what a person types at the prompt, and files in an
//! editor. It looks at one line at a time and never fails, so it is a good
//! guess rather than a parser.

use std::ops::Range;

use crate::builtins::KEYWORDS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Keyword,
    /// A name in the place of a command.
    Command,
    Option,
    Text,
    Number,
    Variable,
    Key,
    Comment,
    Operator,
    Title,
}

impl Kind {
    /// The number for an ANSI escape sequence. These are the colours of the
    /// terminal, so they fit its theme.
    pub fn color(self) -> &'static str {
        match self {
            Kind::Keyword => "35",
            Kind::Command => "32",
            Kind::Option => "36",
            Kind::Text => "33",
            Kind::Number => "95",
            Kind::Variable => "96",
            Kind::Key => "94",
            Kind::Comment => "90",
            Kind::Operator => "36",
            Kind::Title => "1;94",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Plain,
    Shell,
    Markdown,
    Yaml,
    Json,
    Toml,
    Rust,
    Python,
    C,
    Go,
    JavaScript,
}

/// What an unfinished text or comment on the lines before is waiting for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Open {
    #[default]
    Nothing,
    Text(&'static str),
    Comment(&'static str),
    /// The first lines of a Markdown file.
    Front,
    Code,
}

struct Rules {
    comment: &'static str,
    block: Option<(&'static str, &'static str)>,
    /// Texts, and whether they can go on over several lines.
    quotes: &'static [(&'static str, bool)],
    keywords: &'static str,
}

impl Language {
    pub fn of(path: &str, first_line: &str) -> Self {
        let name = path.rsplit('/').next().unwrap_or_default();
        match name.rsplit_once('.').map_or(name, |(_, end)| end) {
            "sh" | "bash" | ".bashrc" => Language::Shell,
            "md" => Language::Markdown,
            "yaml" | "yml" => Language::Yaml,
            "json" => Language::Json,
            "toml" => Language::Toml,
            "rs" => Language::Rust,
            "py" => Language::Python,
            "c" | "h" | "cpp" | "hpp" | "cc" => Language::C,
            "go" => Language::Go,
            "js" | "ts" | "mjs" | "jsx" | "tsx" => Language::JavaScript,
            _ if first_line.starts_with("#!") && first_line.contains("sh") => Language::Shell,
            _ => Language::Plain,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Language::Plain => "text",
            Language::Shell => "shell",
            Language::Markdown => "markdown",
            Language::Yaml => "yaml",
            Language::Json => "json",
            Language::Toml => "toml",
            Language::Rust => "rust",
            Language::Python => "python",
            Language::C => "c",
            Language::Go => "go",
            Language::JavaScript => "javascript",
        }
    }

    fn rules(self) -> Rules {
        const SIMPLE: &[(&str, bool)] = &[("\"", false), ("'", false)];
        const DOUBLE: &[(&str, bool)] = &[("\"", false)];
        let slashes = Some(("/*", "*/"));
        match self {
            Language::Rust => Rules {
                comment: "//",
                block: slashes,
                quotes: &[("\"", true)],
                keywords: "as async await break const continue crate dyn else enum extern false fn for if impl in \
                           let loop match mod move mut pub ref return self Self static struct super trait true type \
                           unsafe use where while",
            },
            Language::Python => Rules {
                comment: "#",
                block: None,
                quotes: &[("\"\"\"", true), ("'''", true), ("\"", false), ("'", false)],
                keywords: "and as assert async await break class continue def del elif else except False finally for \
                           from global if import in is lambda None nonlocal not or pass raise return True try while \
                           with yield",
            },
            Language::C => Rules {
                comment: "//",
                block: slashes,
                quotes: SIMPLE,
                keywords: "auto bool break case char class const continue default do double else enum extern false \
                           float for goto if inline int long namespace new nullptr private public return short signed \
                           sizeof static struct switch template this true typedef union unsigned using virtual void \
                           volatile while",
            },
            Language::Go => Rules {
                comment: "//",
                block: slashes,
                quotes: &[("`", true), ("\"", false), ("'", false)],
                keywords: "break case chan const continue default defer else fallthrough false for func go goto if \
                           import interface map nil package range return select struct switch true type var",
            },
            Language::JavaScript => Rules {
                comment: "//",
                block: slashes,
                quotes: &[("`", true), ("\"", false), ("'", false)],
                keywords: "async await break case catch class const continue default delete do else export extends \
                           false finally for from function if import in instanceof interface let new null of return \
                           static super switch this throw true try type typeof undefined var void while yield",
            },
            Language::Json => Rules { comment: "", block: None, quotes: DOUBLE, keywords: "true false null" },
            Language::Yaml | Language::Toml => {
                Rules { comment: "#", block: None, quotes: SIMPLE, keywords: "true false null yes no on off" }
            }
            _ => Rules { comment: "", block: None, quotes: &[], keywords: "" },
        }
    }

    /// The coloured parts of a line, by bytes and in order. `open` goes from
    /// one line to the next.
    pub fn line(self, text: &str, open: &mut Open) -> Vec<(Range<usize>, Kind)> {
        match self {
            Language::Plain => Vec::new(),
            Language::Shell => Shell::line(text, open),
            Language::Markdown => markdown(text, open),
            _ => code(self, text, open),
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The length of the start of `text` for which `accept` holds.
fn while_of(text: &str, accept: impl Fn(char) -> bool) -> usize {
    text.find(|c| !accept(c)).unwrap_or(text.len())
}

/// Where a quoted text ends, after its closing mark.
fn end_of_text(text: &str, mark: &str) -> Option<usize> {
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if rest.starts_with(mark) {
            return Some(at + mark.len());
        }
        let mut chars = rest.chars();
        let c = chars.next()?;
        at += c.len_utf8();
        if c == '\\' && mark != "`" {
            at += chars.next().map_or(0, char::len_utf8);
        }
    }
    None
}

fn code(language: Language, text: &str, open: &mut Open) -> Vec<(Range<usize>, Kind)> {
    let rules = language.rules();
    let mut parts = Vec::new();
    let mut at = 0;
    match std::mem::take(open) {
        Open::Text(mark) => match end_of_text(text, mark) {
            Some(end) => {
                parts.push((0..end, Kind::Text));
                at = end;
            }
            None => {
                *open = Open::Text(mark);
                return vec![(0..text.len(), Kind::Text)];
            }
        },
        Open::Comment(mark) => match text.find(mark) {
            Some(end) => {
                parts.push((0..end + mark.len(), Kind::Comment));
                at = end + mark.len();
            }
            None => {
                *open = Open::Comment(mark);
                return vec![(0..text.len(), Kind::Comment)];
            }
        },
        _ => {}
    }
    if matches!(language, Language::Yaml | Language::Toml) && at == 0 {
        let start = while_of(text, |c| c == ' ' || c == '-');
        let length = while_of(&text[start..], |c| is_word(c) || ".-/".contains(c));
        let after = text[start + length..].trim_start();
        let is_key = if language == Language::Yaml {
            after.starts_with(':') && after[1..].chars().next().is_none_or(char::is_whitespace)
        } else {
            after.starts_with('=')
        };
        if length > 0 && is_key {
            parts.push((start..start + length, Kind::Key));
            at = start + length;
        } else if language == Language::Toml && text.trim_start().starts_with('[') {
            return vec![(0..text.len(), Kind::Title)];
        }
    }
    while at < text.len() {
        let rest = &text[at..];
        let before = text[..at].chars().next_back();
        let c = rest.chars().next().unwrap_or_default();
        let starts_word = before.is_none_or(|c| !is_word(c));
        let hash = rules.comment == "#" && before.is_some_and(|c| !c.is_whitespace());
        if !rules.comment.is_empty() && rest.starts_with(rules.comment) && !hash {
            parts.push((at..text.len(), Kind::Comment));
            break;
        }
        if let Some((start, end)) = rules.block.filter(|(start, _)| rest.starts_with(start)) {
            let length = rest[start.len()..].find(end).map(|length| start.len() + length + end.len());
            if length.is_none() {
                *open = Open::Comment(end);
            }
            let end = at + length.unwrap_or(rest.len());
            parts.push((at..end, Kind::Comment));
            at = end;
            continue;
        }
        if let Some((mark, long)) = rules.quotes.iter().find(|(mark, _)| rest.starts_with(mark)) {
            let length = end_of_text(&rest[mark.len()..], mark).map(|length| length + mark.len());
            if length.is_none() && *long {
                *open = Open::Text(mark);
            }
            // An apostrophe in plain text is not the start of a quote.
            if length.is_none() && !long && !starts_word {
                at += mark.len();
                continue;
            }
            let end = at + length.unwrap_or(rest.len());
            let is_key = language == Language::Json && text[end..].trim_start().starts_with(':');
            parts.push((at..end, if is_key { Kind::Key } else { Kind::Text }));
            at = end;
            continue;
        }
        if c.is_ascii_digit() && starts_word {
            let length = while_of(rest, |c| is_word(c) || c == '.');
            parts.push((at..at + length, Kind::Number));
            at += length;
            continue;
        }
        if is_word(c) {
            let length = while_of(rest, is_word);
            if rules.keywords.split_whitespace().any(|word| word == &rest[..length]) {
                parts.push((at..at + length, Kind::Keyword));
            } else if rest[length..].starts_with('(') {
                parts.push((at..at + length, Kind::Command));
            }
            at += length;
            continue;
        }
        at += c.len_utf8();
    }
    parts
}

fn markdown(text: &str, open: &mut Open) -> Vec<(Range<usize>, Kind)> {
    let whole = |kind| if text.is_empty() { Vec::new() } else { vec![(0..text.len(), kind)] };
    let is_fence = text.trim_start().starts_with("```");
    match open {
        Open::Front => {
            if text.trim_end() == "---" {
                *open = Open::Nothing;
                return whole(Kind::Comment);
            }
            return code(Language::Yaml, text, &mut Open::Nothing);
        }
        Open::Code => {
            if is_fence {
                *open = Open::Nothing;
            }
            return whole(Kind::Text);
        }
        _ => {}
    }
    if is_fence {
        *open = Open::Code;
        return whole(Kind::Text);
    }
    if text.starts_with('#') {
        return whole(Kind::Title);
    }
    if text.starts_with('>') || text.trim_end() == "---" {
        return whole(Kind::Comment);
    }
    let mut parts = Vec::new();
    let indent = while_of(text, |c| c == ' ');
    let list = &text[indent..];
    let digits = while_of(list, |c| c.is_ascii_digit());
    let mark = match digits {
        0 if ["- ", "* ", "+ "].iter().any(|mark| list.starts_with(mark)) => 1,
        1.. if list[digits..].starts_with(". ") => digits + 1,
        _ => 0,
    };
    if mark > 0 {
        parts.push((indent..indent + mark, Kind::Operator));
    }
    let mut at = indent + mark;
    while at < text.len() {
        let rest = &text[at..];
        let found = [("`", "`", Kind::Text), ("**", "**", Kind::Keyword), ("[", ")", Kind::Key)]
            .into_iter()
            .filter(|(start, _, _)| rest.starts_with(start))
            .find_map(|(start, end, kind)| {
                let length = rest[start.len()..].find(end)? + start.len() + end.len();
                (start != "[" || rest[..length].contains("](")).then_some((length, kind))
            });
        match found {
            Some((length, kind)) => {
                parts.push((at..at + length, kind));
                at += length;
            }
            None => at += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    parts
}

/// Reads shell commands.
struct Shell<'a> {
    text: &'a str,
    at: usize,
    parts: Vec<(Range<usize>, Kind)>,
}

impl Shell<'_> {
    fn line(text: &str, open: &mut Open) -> Vec<(Range<usize>, Kind)> {
        let mut shell = Shell { text, at: 0, parts: Vec::new() };
        if let Open::Text(mark) = std::mem::take(open)
            && !shell.quoted(0, mark)
        {
            *open = Open::Text(mark);
            return shell.parts;
        }
        // Whether the next word is a command.
        let mut command = shell.at == 0;
        while let Some(c) = shell.rest().chars().next() {
            let start = shell.at;
            match c {
                ' ' | '\t' => shell.at += 1,
                // Several lines at the prompt.
                '\n' => {
                    shell.at += 1;
                    command = true;
                }
                '#' => {
                    let length = shell.rest().find('\n').unwrap_or(shell.rest().len());
                    shell.push(length, Kind::Comment);
                }
                '|' | '&' | ';' | '(' | ')' => {
                    shell.push(1, Kind::Operator);
                    command = true;
                }
                '<' | '>' => {
                    let length = while_of(shell.rest(), |c| "<>&|-".contains(c));
                    shell.push(length, Kind::Operator);
                }
                _ => {
                    let redirect = shell.parts.last().is_some_and(|(range, kind)| {
                        *kind == Kind::Operator
                            && shell.text[range.clone()].contains(['<', '>'])
                            && shell.text[range.end..start].trim().is_empty()
                    });
                    if let Some(mark) = shell.word(command && !redirect, &mut command) {
                        *open = Open::Text(mark);
                    }
                }
            }
        }
        shell.parts
    }

    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    fn push(&mut self, length: usize, kind: Kind) {
        if length > 0 {
            self.parts.push((self.at..self.at + length, kind));
        }
        self.at += length;
    }

    /// Reads one word. Returns the quote that is still open at the end.
    fn word(&mut self, first: bool, command: &mut bool) -> Option<&'static str> {
        const ENDS: &str = " \t\n|&;()<>";
        let is_plain = |c: char| !ENDS.contains(c) && !"'\"$`\\".contains(c);
        let length = while_of(self.rest(), is_plain);
        let word = &self.rest()[..length];
        let ended = self.rest()[length..].chars().next().is_none_or(|c| ENDS.contains(c));
        let name = while_of(word, is_word);
        if first {
            let after = &word[name..];
            if name > 0 && (after.starts_with('=') || after.starts_with("+=") || after.starts_with('[')) {
                self.push(name, Kind::Variable);
            } else if ended && KEYWORDS.contains(&word) {
                *command = !["for", "case", "select", "function", "[[", "in"].contains(&word);
                self.push(length, Kind::Keyword);
            } else {
                *command = false;
                self.push(length, Kind::Command);
            }
        } else if ended && ["in", "do", "]]"].contains(&word) {
            *command = word == "do";
            self.push(length, Kind::Keyword);
        } else if word.starts_with('-') {
            self.push(length, Kind::Option);
        } else if ended && !word.is_empty() && word.chars().all(|c| c.is_ascii_digit()) {
            self.push(length, Kind::Number);
        }
        while let Some(c) = self.rest().chars().next().filter(|c| !ENDS.contains(*c)) {
            match c {
                '\'' | '"' => {
                    let start = self.at;
                    self.at += 1;
                    let mark = if c == '"' { "\"" } else { "'" };
                    if !self.quoted(start, mark) {
                        return Some(mark);
                    }
                }
                '$' => {
                    let length = self.variable();
                    let opens = self.rest().starts_with("$(");
                    self.push(length, if opens { Kind::Operator } else { Kind::Variable });
                    if opens {
                        *command = true;
                        return None;
                    }
                }
                '\\' => self.at += 1 + self.rest()[1..].chars().next().map_or(0, char::len_utf8),
                '`' => {
                    self.push(1, Kind::Operator);
                    *command = first || self.text[..self.at - 1].matches('`').count().is_multiple_of(2);
                    return None;
                }
                _ => self.at += c.len_utf8(),
            }
        }
        None
    }

    /// The length of what starts with a dollar sign.
    fn variable(&self) -> usize {
        let after = &self.rest()[1..];
        match after.chars().next() {
            Some('{') => after.find('}').map_or(self.rest().len(), |end| end + 2),
            Some('(') => 2,
            Some(c) if is_word(c) => 1 + while_of(after, is_word),
            Some(c) if "?!#@*$-".contains(c) => 2,
            _ => 1,
        }
    }

    /// Reads the rest of a quoted text that began at `start`. False if it
    /// does not end here.
    fn quoted(&mut self, mut start: usize, mark: &str) -> bool {
        while let Some(c) = self.rest().chars().next() {
            if self.rest().starts_with(mark) {
                self.at += 1;
                self.parts.push((start..self.at, Kind::Text));
                return true;
            }
            if mark == "\"" && c == '$' {
                let length = self.variable();
                if length > 1 && !self.rest().starts_with("$(") {
                    if self.at > start {
                        self.parts.push((start..self.at, Kind::Text));
                    }
                    self.push(length, Kind::Variable);
                    start = self.at;
                    continue;
                }
            }
            self.at += c.len_utf8();
            if mark == "\"" && c == '\\' {
                self.at += self.rest().chars().next().map_or(0, char::len_utf8);
            }
        }
        if self.at > start {
            self.parts.push((start..self.at, Kind::Text));
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, Language, Open};

    fn shown(language: Language, text: &str) -> String {
        let mut open = Open::default();
        let parts = language.line(text, &mut open);
        let show =
            |(range, kind): &(std::ops::Range<usize>, Kind)| format!("{kind:?}:{}", &text[range.clone()]);
        parts.iter().map(show).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn commands_are_recognised() {
        for (text, expected) in [
            ("ls -l /kb | grep x", "Command:ls Option:-l Operator:| Command:grep"),
            ("x=1 echo \"a $x b\"", "Variable:x Command:echo Text:\"a  Variable:$x Text: b\""),
            (
                "if true; then ls; fi",
                "Keyword:if Command:true Operator:; Keyword:then Command:ls Operator:; Keyword:fi",
            ),
            ("for i in 1 a; do", "Keyword:for Keyword:in Number:1 Operator:; Keyword:do"),
            ("> out cat", "Operator:> Command:cat"),
            ("a=$(ls) # c", "Variable:a Operator:$( Command:ls Operator:) Comment:# c"),
            ("echo 'open", "Command:echo Text:'open"),
        ] {
            assert_eq!(shown(Language::Shell, text), expected, "{text}");
        }
    }

    #[test]
    fn files_are_recognised() {
        assert_eq!(shown(Language::Yaml, "name: 'x' # y"), "Key:name Text:'x' Comment:# y");
        assert_eq!(shown(Language::Json, r#"{"a": "b", "c": 1}"#), r#"Key:"a" Text:"b" Key:"c" Number:1"#);
        assert_eq!(shown(Language::Markdown, "- see [a](b) `c`"), "Operator:- Key:[a](b) Text:`c`");
        assert_eq!(
            shown(Language::Rust, "let x = f(1); // é"),
            "Keyword:let Command:f Number:1 Comment:// é"
        );
    }

    #[test]
    fn any_text_gives_parts_in_order() {
        let pieces = [
            "é", "'", "\"", "$", "{", "}", "(", "\\", "`", "#", "/*", "\"\"\"", "[", " ", "a", "=", "<", "-",
            "1",
        ];
        let mut seed = 1u32;
        for _ in 0..20_000 {
            let mut text = String::new();
            for _ in 0..12 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                text.push_str(pieces[(seed >> 16) as usize % pieces.len()]);
            }
            for language in
                [Language::Shell, Language::Markdown, Language::Yaml, Language::Json, Language::Python]
            {
                for mut open in
                    [Open::Nothing, Open::Text("\""), Open::Comment("*/"), Open::Front, Open::Code]
                {
                    let mut last = 0;
                    for (range, _) in language.line(&text, &mut open) {
                        assert!(range.start >= last && range.end > range.start, "{language:?} {text}");
                        assert!(text.get(range.clone()).is_some(), "{language:?} {text}");
                        last = range.end;
                    }
                }
            }
        }
    }
}
