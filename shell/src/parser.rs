//! Turns text into a syntax tree. Anything that is not supported is an error,
//! never a guess.

use std::cell::OnceCell;
use std::fmt;
use std::rc::Rc;

use crate::ast::*;
use crate::text::ansi_c;

const MAX_DEPTH: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub line: usize,
    pub message: String,
    /// More input could make the text valid.
    pub incomplete: bool,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

type Result<T> = std::result::Result<T, Error>;

struct Pending {
    delimiter: String,
    quoted: bool,
    strip_tabs: bool,
    body: Rc<OnceCell<Word>>,
}

pub struct Parser {
    text: Vec<char>,
    position: usize,
    line: usize,
    pending: Vec<Pending>,
    depth: usize,
    open_document: bool,
    retries: usize,
}

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

fn is_meta(c: char) -> bool {
    is_blank(c) || matches!(c, '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>')
}

pub fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

pub fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

pub fn is_name(text: &str) -> bool {
    text.starts_with(is_name_start) && text.chars().all(is_name_char)
}

fn push_literal(parts: &mut Word, c: char) {
    if let Some(Part::Literal(text)) = parts.last_mut() {
        text.push(c);
    } else {
        parts.push(Part::Literal(c.to_string()));
    }
}

const BAD_SUBSTITUTION: &str = "bad substitution";
const MAX_RETRIES: usize = 10_000;

const UNARY: &[&str] = &[
    "-a", "-b", "-c", "-d", "-e", "-f", "-g", "-h", "-k", "-n", "-o", "-p", "-r", "-s", "-t", "-u", "-v",
    "-w", "-x", "-z", "-G", "-L", "-N", "-O", "-R", "-S",
];
const BINARY: &[&str] =
    &["=", "==", "!=", "=~", "-eq", "-ne", "-lt", "-le", "-gt", "-ge", "-nt", "-ot", "-ef"];

impl Parser {
    pub fn new(text: &str, first_line: usize) -> Self {
        Parser {
            text: text.chars().collect(),
            position: 0,
            line: first_line,
            pending: Vec::new(),
            depth: 0,
            open_document: false,
            retries: 0,
        }
    }

    pub fn position(&self) -> usize {
        self.position
    }

    /// The text that was read since `start`.
    pub fn since(&self, start: usize) -> String {
        self.text[start..self.position].iter().collect()
    }

    /// Whether a here-document was still open when the text ended.
    pub fn open_document(&self) -> bool {
        self.open_document
    }

    /// The next complete command line, or `None` at the end.
    pub fn next_command(&mut self) -> Result<Option<List>> {
        self.skip_newlines()?;
        if self.peek().is_none() {
            return Ok(None);
        }
        let mut list = Vec::new();
        loop {
            let chain = self.chain()?;
            self.skip_blanks();
            let background = self.background();
            list.push(Item { chain, background });
            let separated = background || self.eat_semicolon();
            self.skip_blanks();
            match self.peek() {
                None => break,
                Some('\n') => {
                    self.newline()?;
                    break;
                }
                Some(_) if separated => {}
                Some(_) => return Err(self.unexpected()),
            }
        }
        Ok(Some(list))
    }

    /// Parses all of `text` as the inside of double quotes, as in a
    /// here-document or a prompt.
    fn document(text: &str, line: usize, depth: usize) -> Result<Word> {
        let mut parser = Parser::new(text, line);
        parser.depth = depth;
        parser.quoted_parts(None)
    }

    /// Reads the text again in another way. Nested deeply enough, that would
    /// never end.
    fn go_back(&mut self, (position, line): (usize, usize)) -> Result<()> {
        self.retries += 1;
        if self.retries > MAX_RETRIES {
            return self.error("too many nested `(('");
        }
        (self.position, self.line) = (position, line);
        Ok(())
    }

    // Reading characters.

    fn peek(&self) -> Option<char> {
        self.text.get(self.position).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.text.get(self.position + offset).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.position += 1;
        if c == '\n' {
            self.line += 1;
        }
        Some(c)
    }

    fn at(&self, text: &str) -> bool {
        text.chars().enumerate().all(|(i, c)| self.peek_at(i) == Some(c))
    }

    fn eat(&mut self, text: &str) -> bool {
        let found = self.at(text);
        if found {
            for _ in text.chars() {
                self.bump();
            }
        }
        found
    }

    fn error<T>(&self, message: impl Into<String>) -> Result<T> {
        Err(Error { line: self.line, message: message.into(), incomplete: false })
    }

    fn incomplete(&self, wanted: &str) -> Error {
        Error {
            line: self.line,
            message: format!("syntax error: unexpected end of file, expected {wanted}"),
            incomplete: true,
        }
    }

    fn unexpected(&self) -> Error {
        let Some(c) = self.peek() else { return self.incomplete("more") };
        let token =
            if c == '\n' { "newline".to_string() } else { self.peek_word().unwrap_or_else(|| c.to_string()) };
        Error {
            line: self.line,
            message: format!("syntax error near unexpected token `{token}'"),
            incomplete: false,
        }
    }

    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.depth >= MAX_DEPTH {
            return self.error("nested too deeply");
        }
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }

    fn skip_blanks(&mut self) {
        loop {
            match self.peek() {
                Some(c) if is_blank(c) => {
                    self.bump();
                }
                Some('\\') if self.peek_at(1) == Some('\n') => {
                    self.eat("\\\n");
                }
                Some('#') => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.bump();
                    }
                }
                _ => return,
            }
        }
    }

    fn skip_newlines(&mut self) -> Result<()> {
        self.skip_blanks();
        while self.peek() == Some('\n') {
            self.newline()?;
            self.skip_blanks();
        }
        Ok(())
    }

    /// Passes a newline and reads the here-documents that start after it.
    fn newline(&mut self) -> Result<()> {
        self.bump();
        for pending in std::mem::take(&mut self.pending) {
            let first_line = self.line;
            let mut body = String::new();
            loop {
                if self.peek().is_none() {
                    self.open_document = true;
                    break;
                }
                let mut line = String::new();
                while let Some(c) = self.bump() {
                    line.push(c);
                    if c == '\n' {
                        break;
                    }
                }
                let line = if pending.strip_tabs { line.trim_start_matches('\t') } else { &line };
                if line.strip_suffix('\n').unwrap_or(line) == pending.delimiter {
                    break;
                }
                body.push_str(line);
            }
            let word = if pending.quoted {
                vec![Part::Quoted(body)]
            } else {
                Parser::document(&body, first_line, self.depth)?
            };
            // Each body is filled exactly once, here.
            let _ = pending.body.set(word);
        }
        Ok(())
    }

    /// The unquoted word at the current position, if it is complete.
    fn peek_word(&self) -> Option<String> {
        let mut word = String::new();
        let mut offset = 0;
        while let Some(c) = self.peek_at(offset) {
            if is_meta(c) {
                break;
            }
            if matches!(c, '"' | '\'' | '\\' | '$' | '`') {
                return None;
            }
            word.push(c);
            offset += 1;
        }
        (!word.is_empty()).then_some(word)
    }

    fn at_word(&self, word: &str) -> bool {
        self.at(word) && self.peek_at(word.chars().count()).is_none_or(is_meta)
    }

    fn eat_word(&mut self, word: &str) -> bool {
        self.at_word(word) && self.eat(word)
    }

    fn expect_word(&mut self, word: &str) -> Result<()> {
        self.skip_newlines()?;
        if self.eat_word(word) {
            Ok(())
        } else if self.peek().is_none() {
            Err(self.incomplete(&format!("`{word}'")))
        } else {
            Err(self.unexpected())
        }
    }

    fn expect(&mut self, c: char) -> Result<()> {
        if self.peek() == Some(c) {
            self.bump();
            Ok(())
        } else if self.peek().is_none() {
            Err(self.incomplete(&format!("`{c}'")))
        } else {
            Err(self.unexpected())
        }
    }

    fn name(&mut self) -> Option<String> {
        self.peek().filter(|c| is_name_start(*c))?;
        let mut name = String::new();
        while let Some(c) = self.peek().filter(|c| is_name_char(*c)) {
            name.push(c);
            self.bump();
        }
        Some(name)
    }

    // Lists and pipelines.

    fn background(&mut self) -> bool {
        self.peek() == Some('&') && self.peek_at(1) != Some('&') && self.eat("&")
    }

    fn eat_semicolon(&mut self) -> bool {
        self.peek() == Some(';') && !matches!(self.peek_at(1), Some(';' | '&')) && self.eat(";")
    }

    fn at_block_end(&self) -> bool {
        match self.peek() {
            None | Some(')') => true,
            Some(';') => matches!(self.peek_at(1), Some(';' | '&')),
            _ => ["then", "else", "elif", "fi", "do", "done", "esac", "}"]
                .iter()
                .any(|word| self.at_word(word)),
        }
    }

    /// Commands up to a word or sign that ends a block.
    fn block(&mut self) -> Result<List> {
        self.nested(|p| {
            let mut list = Vec::new();
            loop {
                p.skip_newlines()?;
                if p.at_block_end() {
                    return Ok(list);
                }
                let chain = p.chain()?;
                p.skip_blanks();
                let background = p.background();
                list.push(Item { chain, background });
                let separated = background || p.eat_semicolon();
                p.skip_blanks();
                if !separated && p.peek() != Some('\n') && !p.at_block_end() {
                    return Err(p.unexpected());
                }
            }
        })
    }

    fn full_block(&mut self) -> Result<List> {
        let list = self.block()?;
        if list.is_empty() { Err(self.unexpected()) } else { Ok(list) }
    }

    fn chain(&mut self) -> Result<Chain> {
        let first = self.pipeline()?;
        let mut rest = Vec::new();
        loop {
            self.skip_blanks();
            let join = if self.eat("&&") {
                Join::And
            } else if self.eat("||") {
                Join::Or
            } else {
                return Ok(Chain { first, rest });
            };
            self.skip_newlines()?;
            rest.push((join, self.pipeline()?));
        }
    }

    fn pipeline(&mut self) -> Result<Pipeline> {
        let mut negate = false;
        let mut timed = false;
        self.skip_blanks();
        loop {
            if self.eat_word("!") {
                negate = !negate;
            } else if self.eat_word("time") {
                timed = true;
                self.skip_blanks();
                self.eat_word("-p");
            } else {
                break;
            }
            self.skip_blanks();
        }
        let mut stages = Vec::new();
        loop {
            let command = self.nested(Self::command)?;
            self.skip_blanks();
            let more = self.peek() == Some('|') && self.peek_at(1) != Some('|');
            let pipe_errors = more && self.eat("|") && self.eat("&");
            stages.push(Stage { command, pipe_errors });
            if !more {
                return Ok(Pipeline { timed, negate, stages });
            }
            self.skip_newlines()?;
        }
    }

    // Commands.

    fn command(&mut self) -> Result<Command> {
        self.skip_blanks();
        let line = self.line;
        let kind = if self.at("((") {
            match self.arith_command()? {
                Some(kind) => kind,
                None => self.subshell()?,
            }
        } else if self.peek() == Some('(') {
            self.subshell()?
        } else {
            match self.peek_word().as_deref() {
                Some("{") => {
                    self.eat("{");
                    let list = self.full_block()?;
                    self.expect_word("}")?;
                    Kind::Group(list)
                }
                Some("[[") => {
                    self.eat("[[");
                    let condition = self.condition()?;
                    self.expect_word("]]")?;
                    Kind::Condition(condition)
                }
                Some("if") => self.if_command()?,
                Some("for") => self.for_command()?,
                Some("select") => {
                    self.eat("select");
                    let (name, words) = self.loop_words()?;
                    Kind::Select { name, words, body: self.loop_body()? }
                }
                Some(word @ ("while" | "until")) => {
                    self.eat(word);
                    let condition = self.full_block()?;
                    Kind::While { until: word == "until", condition, body: self.loop_body()? }
                }
                Some("case") => self.case_command()?,
                Some("function") => {
                    let start = self.position;
                    self.eat("function");
                    self.skip_blanks();
                    let Some(name) = self.peek_word() else { return Err(self.unexpected()) };
                    self.eat(&name);
                    self.skip_blanks();
                    if self.eat("(") {
                        self.skip_blanks();
                        self.expect(')')?;
                    }
                    self.function(name, start)?
                }
                Some("coproc") => return self.error("`coproc' is not supported yet"),
                Some("then" | "else" | "elif" | "fi" | "do" | "done" | "esac" | "}") => {
                    return Err(self.unexpected());
                }
                _ => return self.simple(line),
            }
        };
        let mut redirects = Vec::new();
        if !matches!(kind, Kind::Function(_)) {
            self.skip_blanks();
            while let Some(redirect) = self.redirect()? {
                redirects.push(redirect);
                self.skip_blanks();
            }
        }
        Ok(Command { line, kind, redirects })
    }

    fn subshell(&mut self) -> Result<Kind> {
        self.expect('(')?;
        let list = self.full_block()?;
        self.expect(')')?;
        Ok(Kind::Subshell(list))
    }

    /// `((...))`, or `None` if these are two nested subshells.
    fn arith_command(&mut self) -> Result<Option<Kind>> {
        let start = (self.position, self.line);
        self.eat("((");
        match self.arith_text(|p| p.at("))"))? {
            Some(word) => {
                self.eat("))");
                Ok(Some(Kind::Arith(word)))
            }
            None => {
                self.go_back(start)?;
                Ok(None)
            }
        }
    }

    fn if_command(&mut self) -> Result<Kind> {
        self.eat("if");
        let mut branches = Vec::new();
        loop {
            let condition = self.full_block()?;
            self.expect_word("then")?;
            branches.push((condition, self.full_block()?));
            if self.eat_word("elif") {
                continue;
            }
            let otherwise = if self.eat_word("else") { Some(self.full_block()?) } else { None };
            self.expect_word("fi")?;
            return Ok(Kind::If { branches, otherwise });
        }
    }

    fn for_command(&mut self) -> Result<Kind> {
        self.eat("for");
        self.skip_blanks();
        if self.eat("((") {
            let mut parts = Vec::new();
            for end in [";", ";", "))"] {
                match self.arith_text(|p| p.at(end))? {
                    Some(word) => parts.push(word),
                    None => return Err(self.unexpected()),
                }
                self.eat(end);
            }
            self.skip_blanks();
            self.eat_semicolon();
            let body = self.loop_body()?;
            let mut parts = parts.into_iter();
            let mut next = || parts.next().unwrap_or_default();
            return Ok(Kind::ForArith { init: next(), condition: next(), step: next(), body });
        }
        let (name, words) = self.loop_words()?;
        Ok(Kind::For { name, words, body: self.loop_body()? })
    }

    fn loop_words(&mut self) -> Result<(String, Option<Vec<Word>>)> {
        self.skip_blanks();
        let Some(name) = self.name() else { return Err(self.unexpected()) };
        self.skip_newlines()?;
        let mut words = None;
        if self.eat_word("in") {
            let mut list = Vec::new();
            loop {
                self.skip_blanks();
                match self.peek() {
                    Some('<' | '>') if self.peek_at(1) == Some('(') => list.push(self.word()?),
                    Some(c) if !is_meta(c) => list.push(self.word()?),
                    _ => break,
                }
            }
            words = Some(list);
            if !matches!(self.peek(), None | Some(';' | '\n')) {
                return Err(self.unexpected());
            }
        }
        self.eat_semicolon();
        Ok((name, words))
    }

    fn loop_body(&mut self) -> Result<List> {
        self.skip_newlines()?;
        let end = if self.eat_word("{") {
            "}"
        } else {
            self.expect_word("do")?;
            "done"
        };
        let body = self.full_block()?;
        self.expect_word(end)?;
        Ok(body)
    }

    fn case_command(&mut self) -> Result<Kind> {
        self.eat("case");
        self.skip_blanks();
        let word = self.word()?;
        self.expect_word("in")?;
        let mut arms = Vec::new();
        loop {
            self.skip_newlines()?;
            if self.eat_word("esac") {
                return Ok(Kind::Case { word, arms });
            }
            self.eat("(");
            let mut patterns = Vec::new();
            loop {
                self.skip_blanks();
                patterns.push(self.word()?);
                self.skip_blanks();
                if !self.eat("|") {
                    break;
                }
            }
            self.expect(')')?;
            let body = self.block()?;
            let end = if self.eat(";;&") {
                ArmEnd::TestNext
            } else if self.eat(";;") {
                ArmEnd::Stop
            } else if self.eat(";&") {
                ArmEnd::FallThrough
            } else if self.at_word("esac") {
                ArmEnd::Stop
            } else if self.peek().is_none() {
                return Err(self.incomplete("`esac'"));
            } else {
                return Err(self.unexpected());
            };
            arms.push(Arm { patterns, body, end });
        }
    }

    fn function(&mut self, name: String, start: usize) -> Result<Kind> {
        self.skip_newlines()?;
        if self.peek().is_none() {
            return Err(self.incomplete("a function body"));
        }
        let body = self.nested(Self::command)?;
        if matches!(body.kind, Kind::Simple { .. } | Kind::Function(_)) {
            return self.error("syntax error: a function body must be a compound command");
        }
        let source = self.text[start..self.position].iter().collect();
        Ok(Kind::Function(Rc::new(Function { name, body, source })))
    }

    fn simple(&mut self, line: usize) -> Result<Command> {
        let start = self.position;
        let mut assignments = Vec::new();
        let mut args: Vec<Arg> = Vec::new();
        let mut redirects = Vec::new();
        let mut declares = false;
        loop {
            self.skip_blanks();
            if let Some(redirect) = self.redirect()? {
                redirects.push(redirect);
                continue;
            }
            let process = matches!(self.peek(), Some('<' | '>')) && self.peek_at(1) == Some('(');
            if !process && self.peek().is_none_or(is_meta) {
                break;
            }
            if (args.is_empty() || declares)
                && let Some(assignment) = self.assignment()?
            {
                if args.is_empty() {
                    assignments.push(assignment);
                } else {
                    args.push(Arg::Assignment(assignment));
                }
                continue;
            }
            let word = self.word()?;
            if args.is_empty()
                && let [Part::Literal(name)] = &word[..]
            {
                declares = matches!(name.as_str(), "declare" | "typeset" | "local" | "export" | "readonly");
                if assignments.is_empty() && redirects.is_empty() {
                    let name = name.clone();
                    self.skip_blanks();
                    if self.eat("(") {
                        self.skip_blanks();
                        self.expect(')')?;
                        let kind = self.function(name, start)?;
                        return Ok(Command { line, kind, redirects });
                    }
                }
            }
            args.push(Arg::Word(word));
        }
        if assignments.is_empty() && args.is_empty() && redirects.is_empty() {
            return Err(self.unexpected());
        }
        Ok(Command { line, kind: Kind::Simple { assignments, args }, redirects })
    }

    fn assignment(&mut self) -> Result<Option<Assignment>> {
        let start = (self.position, self.line);
        let Some(name) = self.name() else { return Ok(None) };
        let index = if self.peek() == Some('[') { self.subscript()? } else { None };
        let append = self.eat("+=");
        if !append && !self.eat("=") {
            (self.position, self.line) = start;
            return Ok(None);
        }
        let value = if self.peek() == Some('(') {
            self.bump();
            AssignedValue::Array(self.elements()?)
        } else {
            AssignedValue::Scalar(self.optional_word()?)
        };
        Ok(Some(Assignment { name, index, append, value }))
    }

    fn elements(&mut self) -> Result<Vec<Element>> {
        let mut elements = Vec::new();
        loop {
            self.skip_newlines()?;
            if self.eat(")") {
                return Ok(elements);
            }
            if self.peek().is_none() {
                return Err(self.incomplete("`)'"));
            }
            let start = (self.position, self.line);
            if self.peek() == Some('[')
                && let Some(index) = self.subscript()?
            {
                let append = self.eat("+=");
                if append || self.eat("=") {
                    let value = self.optional_word()?;
                    elements.push(Element { index: Some(index), append, value });
                    continue;
                }
            }
            (self.position, self.line) = start;
            let value = self.word()?;
            elements.push(Element { index: None, append: false, value });
        }
    }

    /// `[...]`, or `None` with the position somewhere after it when the
    /// brackets do not match.
    fn subscript(&mut self) -> Result<Option<Word>> {
        self.expect('[')?;
        let word = match self.arith_text(|p| matches!(p.peek(), Some(']' | '\n'))) {
            Ok(Some(word)) => word,
            Ok(None) => return Ok(None),
            Err(error) if error.incomplete => return Ok(None),
            Err(error) => return Err(error),
        };
        Ok(self.eat("]").then_some(word))
    }

    // Conditions.

    fn condition(&mut self) -> Result<Condition> {
        self.nested(|p| {
            let mut left = p.condition_and()?;
            loop {
                p.skip_newlines()?;
                if !p.eat("||") {
                    return Ok(left);
                }
                left = Condition::Or(Box::new(left), Box::new(p.condition_and()?));
            }
        })
    }

    fn condition_and(&mut self) -> Result<Condition> {
        let mut left = self.condition_term()?;
        loop {
            self.skip_newlines()?;
            if !self.eat("&&") {
                return Ok(left);
            }
            left = Condition::And(Box::new(left), Box::new(self.condition_term()?));
        }
    }

    fn condition_term(&mut self) -> Result<Condition> {
        self.skip_newlines()?;
        if self.eat_word("!") {
            let inner = self.nested(Self::condition_term)?;
            return Ok(Condition::Not(Box::new(inner)));
        }
        if self.eat("(") {
            let inner = self.condition()?;
            self.expect(')')?;
            return Ok(inner);
        }
        if self.at_word("]]") {
            return Err(self.unexpected());
        }
        if let Some(operator) = self.peek_word().filter(|w| UNARY.contains(&w.as_str())) {
            let start = (self.position, self.line);
            self.eat(&operator);
            self.skip_blanks();
            let binary = self.peek_word().is_some_and(|w| BINARY.contains(&w.as_str()));
            if !binary && !self.at_word("]]") && !self.peek().is_none_or(is_meta) {
                return Ok(Condition::Unary(operator, self.word()?));
            }
            (self.position, self.line) = start;
        }
        let left = self.word()?;
        self.skip_blanks();
        let operator = match self.peek() {
            Some(c @ ('<' | '>')) => Some(c.to_string()),
            _ => self.peek_word().filter(|w| BINARY.contains(&w.as_str())),
        };
        let Some(operator) = operator else { return Ok(Condition::Word(left)) };
        self.eat(&operator);
        self.skip_blanks();
        let right = if operator == "=~" { self.regex_word()? } else { self.word()? };
        Ok(Condition::Binary(operator, left, right))
    }

    /// The word after `=~`, where signs such as `(` and `|` belong to it.
    fn regex_word(&mut self) -> Result<Word> {
        let mut parts = Vec::new();
        let mut depth = 0;
        loop {
            match self.peek() {
                None => return Err(self.incomplete("`]]'")),
                Some('\n') => break,
                Some(c) if is_blank(c) && depth == 0 => break,
                Some(')') if depth == 0 => break,
                Some(c) => {
                    if self.quoting(&mut parts, false)? {
                        continue;
                    }
                    depth += i32::from(c == '(') - i32::from(c == ')');
                    push_literal(&mut parts, c);
                    self.bump();
                }
            }
        }
        if parts.is_empty() { Err(self.unexpected()) } else { Ok(parts) }
    }

    // Redirects.

    fn redirect(&mut self) -> Result<Option<Redirect>> {
        let start = (self.position, self.line);
        let mut fd = None;
        let mut variable = None;
        if self.peek().is_some_and(|c| c.is_ascii_digit()) {
            let mut digits = String::new();
            while let Some(c) = self.peek().filter(char::is_ascii_digit) {
                digits.push(c);
                self.bump();
            }
            fd = digits.parse().ok();
        } else if self.eat("{") {
            variable = self.name().filter(|_| self.eat("}"));
        }
        let moved = self.position != start.0;
        let direct = matches!(self.peek(), Some('<' | '>'))
            && (self.peek_at(1) != Some('(') || moved)
            && (!moved || fd.is_some() || variable.is_some());
        if !direct && (moved || !self.at("&>")) {
            (self.position, self.line) = start;
            return Ok(None);
        }

        const SIGNS: &[&str] = &["&>>", "&>", "<<<", "<<-", "<<", "<&", "<>", "<", ">>", ">&", ">|", ">"];
        let Some(sign) = SIGNS.iter().find(|sign| self.at(sign)) else {
            return Err(self.unexpected());
        };
        self.eat(sign);
        self.skip_blanks();
        let target = self.word()?;
        let kind = match *sign {
            "&>>" => RedirectKind::Both { target, append: true },
            "&>" => RedirectKind::Both { target, append: false },
            "<<<" => RedirectKind::HereString(target),
            "<<" | "<<-" => {
                let (delimiter, quoted) = self.delimiter(&target)?;
                let body = Rc::new(OnceCell::new());
                self.pending.push(Pending {
                    delimiter,
                    quoted,
                    strip_tabs: *sign == "<<-",
                    body: Rc::clone(&body),
                });
                RedirectKind::HereDocument(body)
            }
            "<&" => RedirectKind::CopyInput(target),
            ">&" => RedirectKind::CopyOutput(target),
            "<>" => RedirectKind::ReadWrite(target),
            "<" => RedirectKind::Read(target),
            ">>" => RedirectKind::Append(target),
            _ => RedirectKind::Write { target, force: *sign == ">|" },
        };
        Ok(Some(Redirect { fd, variable, kind }))
    }

    fn delimiter(&self, word: &[Part]) -> Result<(String, bool)> {
        let mut text = String::new();
        let mut quoted = false;
        for part in word {
            match part {
                Part::Literal(literal) => text.push_str(literal),
                Part::Quoted(literal) => {
                    quoted = true;
                    text.push_str(literal);
                }
                Part::DoubleQuoted(parts) => {
                    quoted = true;
                    text.push_str(&self.delimiter(parts)?.0);
                }
                _ => return self.error("the end mark of a here-document must be plain text"),
            }
        }
        Ok((text, quoted))
    }

    // Words.

    fn word(&mut self) -> Result<Word> {
        let start = self.position;
        let word = self.optional_word()?;
        if self.position == start { Err(self.unexpected()) } else { Ok(word) }
    }

    fn optional_word(&mut self) -> Result<Word> {
        let mut parts = Vec::new();
        loop {
            let Some(c) = self.peek() else { return Ok(parts) };
            if self.quoting(&mut parts, false)? {
                continue;
            }
            if matches!(c, '<' | '>') && self.peek_at(1) == Some('(') {
                self.eat(if c == '<' { "<(" } else { ">(" });
                let list = self.full_block()?;
                self.expect(')')?;
                parts.push(Part::Process { input: c == '<', list });
            } else if matches!(c, '?' | '*' | '+' | '@' | '!') && self.peek_at(1) == Some('(') {
                self.extended_glob(&mut parts)?;
            } else if is_meta(c) {
                return Ok(parts);
            } else {
                push_literal(&mut parts, c);
                self.bump();
            }
        }
    }

    /// `@(a|b)` and the like. The signs stay unquoted text for the matcher.
    fn extended_glob(&mut self, parts: &mut Word) -> Result<()> {
        let mut depth = 0;
        loop {
            let Some(c) = self.peek() else { return Err(self.incomplete("`)'")) };
            if self.quoting(parts, false)? {
                continue;
            }
            push_literal(parts, c);
            self.bump();
            match c {
                '(' => depth += 1,
                ')' if depth == 1 => return Ok(()),
                ')' => depth -= 1,
                _ => {}
            }
        }
    }

    /// Handles quotes, backslashes and `$` in the same way everywhere outside
    /// double quotes. Returns false if the next character is none of these.
    fn quoting(&mut self, parts: &mut Word, in_quotes: bool) -> Result<bool> {
        match self.peek() {
            Some('\\') if !in_quotes => {
                self.bump();
                match self.bump() {
                    None => push_literal(parts, '\\'),
                    Some('\n') => {}
                    Some(c) => parts.push(Part::Quoted(c.to_string())),
                }
            }
            Some('\'') if !in_quotes => {
                self.bump();
                let mut text = String::new();
                loop {
                    match self.bump() {
                        None => return Err(self.incomplete("a closing quote")),
                        Some('\'') => break,
                        Some(c) => text.push(c),
                    }
                }
                parts.push(Part::Quoted(text));
            }
            Some('"') if !in_quotes => {
                self.bump();
                let inner = self.quoted_parts(Some('"'))?;
                parts.push(Part::DoubleQuoted(inner));
            }
            Some('$') => self.dollar(parts, in_quotes)?,
            Some('`') => {
                let line = self.line;
                self.bump();
                let mut text = String::new();
                loop {
                    match self.bump() {
                        None => return Err(self.incomplete("a closing backquote")),
                        Some('`') => break,
                        Some('\\') => match self.bump() {
                            Some(c @ ('`' | '\\' | '$')) => text.push(c),
                            Some('"') if in_quotes => text.push('"'),
                            Some(c) => text.extend(['\\', c]),
                            None => text.push('\\'),
                        },
                        Some(c) => text.push(c),
                    }
                }
                let mut inner = Parser::new(&text, line);
                inner.depth = self.depth;
                let list = inner.block()?;
                if inner.peek().is_some() {
                    return Err(inner.unexpected());
                }
                parts.push(Part::Command(list));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Text inside double quotes up to `end`, or to the end of the text.
    fn quoted_parts(&mut self, end: Option<char>) -> Result<Word> {
        let mut parts = Vec::new();
        loop {
            match self.peek() {
                None if end.is_none() => return Ok(parts),
                None => return Err(self.incomplete("a closing quote")),
                c if c == end => {
                    self.bump();
                    return Ok(parts);
                }
                Some('\\') => {
                    self.bump();
                    match self.peek() {
                        Some('\n') => {
                            self.bump();
                        }
                        Some(c) if matches!(c, '$' | '`' | '\\') || end == Some(c) => {
                            self.bump();
                            push_literal(&mut parts, c);
                        }
                        _ => push_literal(&mut parts, '\\'),
                    }
                }
                Some(c) => {
                    if !self.quoting(&mut parts, true)? {
                        push_literal(&mut parts, c);
                        self.bump();
                    }
                }
            }
        }
    }

    fn dollar(&mut self, parts: &mut Word, in_quotes: bool) -> Result<()> {
        self.bump();
        let plain = |name: String| {
            Part::Parameter(Box::new(Parameter {
                name,
                index: None,
                indirect: false,
                operation: Operation::None,
            }))
        };
        match self.peek() {
            Some('(') => {
                if self.at("((") {
                    let start = (self.position, self.line);
                    self.eat("((");
                    if let Some(word) = self.nested(|p| p.arith_text(|p| p.at("))")))? {
                        self.eat("))");
                        parts.push(Part::Arith(word));
                        return Ok(());
                    }
                    self.go_back(start)?;
                }
                self.bump();
                let list = self.block()?;
                self.expect(')')?;
                parts.push(Part::Command(list));
            }
            Some('{') => {
                self.bump();
                let parameter = self.nested(|p| p.braced(in_quotes))?;
                parts.push(Part::Parameter(Box::new(parameter)));
            }
            Some('\'') if !in_quotes => {
                self.bump();
                let mut text = String::new();
                loop {
                    match self.bump() {
                        None => return Err(self.incomplete("a closing quote")),
                        Some('\'') => break,
                        Some('\\') => {
                            text.push('\\');
                            text.extend(self.bump());
                        }
                        Some(c) => text.push(c),
                    }
                }
                parts.push(Part::Quoted(ansi_c(&text)));
            }
            Some('"') if !in_quotes => {
                self.bump();
                let inner = self.quoted_parts(Some('"'))?;
                parts.push(Part::DoubleQuoted(inner));
            }
            Some('[') => return self.error("`$[...]' is not supported, use `$((...))'"),
            Some(c) if is_name_start(c) => {
                let name = self.name().unwrap_or_default();
                parts.push(plain(name));
            }
            Some(c) if c.is_ascii_digit() || "@*#?-$!".contains(c) => {
                self.bump();
                parts.push(plain(c.to_string()));
            }
            _ => push_literal(parts, '$'),
        }
        Ok(())
    }

    /// The inside of `${...}`.
    fn braced(&mut self, in_quotes: bool) -> Result<Parameter> {
        let start = (self.position, self.line);
        match self.known_braced(in_quotes) {
            Err(error) if error.message == BAD_SUBSTITUTION => {}
            result => return result,
        }
        // Skipped here, since such code may never run.
        (self.position, self.line) = start;
        let mut depth = 1;
        while depth > 0 {
            match self.bump() {
                None => return Err(self.incomplete("`}'")),
                Some('{') => depth += 1,
                Some('}') => depth -= 1,
                Some('\\') => {
                    self.bump();
                }
                _ => {}
            }
        }
        let name = self.text[start.0..self.position - 1].iter().collect();
        Ok(Parameter { name, index: None, indirect: false, operation: Operation::Unknown })
    }

    fn known_braced(&mut self, in_quotes: bool) -> Result<Parameter> {
        let special = |c: char| "@*#?-$!".contains(c);
        let mut indirect = false;
        let mut length = false;
        let next = self.peek_at(1);
        if self.peek() == Some('#')
            && next.is_some_and(|c| is_name_char(c) || (special(c) && self.peek_at(2) == Some('}')))
        {
            self.bump();
            length = true;
        } else if self.peek() == Some('!')
            && next.is_some_and(|c| is_name_char(c) || (special(c) && self.peek_at(2) == Some('}')))
        {
            self.bump();
            indirect = true;
        }

        let name = match self.peek() {
            Some(c) if is_name_start(c) => self.name().unwrap_or_default(),
            Some(c) if c.is_ascii_digit() => {
                let mut digits = String::new();
                while let Some(c) = self.peek().filter(char::is_ascii_digit) {
                    digits.push(c);
                    self.bump();
                }
                digits
            }
            Some(c) if special(c) => {
                self.bump();
                c.to_string()
            }
            None => return Err(self.incomplete("`}'")),
            _ => return self.error(BAD_SUBSTITUTION),
        };

        let mut index = None;
        if self.peek() == Some('[') && name.starts_with(is_name_start) {
            index = if self.eat("[@]") {
                Some(Index::At)
            } else if self.eat("[*]") {
                Some(Index::Star)
            } else {
                match self.subscript()? {
                    Some(word) => Some(Index::Of(word)),
                    None => return self.error(BAD_SUBSTITUTION),
                }
            };
        }

        if indirect && self.peek() == Some('}') && matches!(index, Some(Index::At | Index::Star)) {
            self.bump();
            return Ok(Parameter { name, index, indirect: false, operation: Operation::Keys });
        }
        if indirect && index.is_none() && (self.at("@}") || self.at("*}")) {
            let star = self.peek() == Some('*');
            self.position += 2;
            let operation = Operation::Names { star };
            return Ok(Parameter { name, index, indirect: false, operation });
        }

        let operation = if length { Operation::Length } else { self.operation(in_quotes)? };
        if self.peek().is_some_and(|c| c != '}') {
            return self.error(BAD_SUBSTITUTION);
        }
        self.expect('}')?;
        Ok(Parameter { name, index, indirect, operation })
    }

    fn operation(&mut self, in_quotes: bool) -> Result<Operation> {
        let colon = self.peek() == Some(':');
        if let Some(kind @ ('-' | '=' | '?' | '+')) = self.peek_at(usize::from(colon)) {
            self.position += 1 + usize::from(colon);
            let word = self.operand(in_quotes, false, false)?;
            return Ok(Operation::Default { kind, colon, word });
        }
        let Some(c) = self.peek() else { return Err(self.incomplete("`}'")) };
        Ok(match c {
            '}' => Operation::None,
            ':' => {
                self.bump();
                let end = |p: &Self| matches!(p.peek(), Some(':' | '}'));
                let Some(offset) = self.arith_text(end)? else { return Err(self.unexpected()) };
                let mut length = None;
                if self.eat(":") {
                    length = self.arith_text(|p| p.peek() == Some('}'))?;
                }
                Operation::Substring { offset, length }
            }
            '#' | '%' => {
                self.bump();
                let longest = self.eat(&c.to_string());
                let pattern = self.operand(in_quotes, true, false)?;
                if c == '#' {
                    Operation::RemovePrefix { longest, pattern }
                } else {
                    Operation::RemoveSuffix { longest, pattern }
                }
            }
            '/' => {
                self.bump();
                let mode = if self.eat("/") {
                    ReplaceMode::All
                } else if self.eat("#") {
                    ReplaceMode::Prefix
                } else if self.eat("%") {
                    ReplaceMode::Suffix
                } else {
                    ReplaceMode::First
                };
                // In `${path////-}` the third slash is what to replace.
                let slash = mode == ReplaceMode::All && self.eat("/");
                let mut pattern = self.operand(in_quotes, true, true)?;
                if slash {
                    pattern.insert(0, Part::Quoted("/".to_string()));
                }
                let replacement =
                    if self.eat("/") { self.operand(in_quotes, true, false)? } else { Vec::new() };
                Operation::Replace { mode, pattern, replacement }
            }
            '^' | ',' => {
                self.bump();
                let all = self.eat(&c.to_string());
                let pattern = self.operand(in_quotes, true, false)?;
                let pattern = (!pattern.is_empty()).then_some(pattern);
                Operation::Case { upper: c == '^', all, pattern }
            }
            '@' => {
                self.bump();
                match self.bump() {
                    Some(c @ ('Q' | 'E' | 'P' | 'A' | 'a' | 'U' | 'u' | 'L' | 'K' | 'k')) => {
                        Operation::Transform(c)
                    }
                    _ => return self.error(BAD_SUBSTITUTION),
                }
            }
            _ => return self.error(BAD_SUBSTITUTION),
        })
    }

    /// The word behind an operator in `${...}`. In a `pattern`, quotes keep
    /// their meaning even inside double quotes.
    fn operand(&mut self, in_quotes: bool, pattern: bool, stop_at_slash: bool) -> Result<Word> {
        let literal_quotes = in_quotes && !pattern;
        let mut parts = Vec::new();
        loop {
            match self.peek() {
                None => return Err(self.incomplete("`}'")),
                Some('}') => return Ok(parts),
                Some('/') if stop_at_slash => return Ok(parts),
                Some('\'') if literal_quotes => {
                    self.bump();
                    push_literal(&mut parts, '\'');
                }
                Some('\\') if literal_quotes => {
                    self.bump();
                    match self.peek() {
                        Some('\n') => {
                            self.bump();
                        }
                        Some(c @ ('$' | '`' | '"' | '\\' | '}')) => {
                            self.bump();
                            parts.push(Part::Quoted(c.to_string()));
                        }
                        _ => push_literal(&mut parts, '\\'),
                    }
                }
                Some(c) => {
                    if !self.quoting(&mut parts, false)? {
                        push_literal(&mut parts, c);
                        self.bump();
                    }
                }
            }
        }
    }

    /// Arithmetic text up to where `stop` holds outside all brackets, or
    /// `None` if the brackets do not match.
    fn arith_text(&mut self, stop: impl Fn(&Self) -> bool) -> Result<Option<Word>> {
        let mut parts = Vec::new();
        let mut depth = 0;
        let mut questions = 0;
        loop {
            let Some(c) = self.peek() else { return Err(self.incomplete("a closing bracket")) };
            let in_ternary = c == ':' && questions > 0;
            if depth == 0 && !in_ternary && stop(self) {
                return Ok(Some(parts));
            }
            if self.quoting(&mut parts, false)? {
                continue;
            }
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' if depth == 0 => return Ok(None),
                ')' | ']' => depth -= 1,
                '?' => questions += 1,
                ':' if in_ternary => questions -= 1,
                _ => {}
            }
            push_literal(&mut parts, c);
            self.bump();
        }
    }
}
