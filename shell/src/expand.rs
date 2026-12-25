//! Expansion of words: braces, `~`, `$...`, splitting and file names.

use std::rc::Rc;

use crate::ast::*;
use crate::exec::{Flow, Shell, Waiting};
use crate::files::{Content, absolute};
use crate::host::Stream;
use crate::parser::is_name;
use crate::pattern::Pattern;
use crate::text::{ansi_c, quote};
use crate::variables::{Key, Place, Value};

const MAX_BRACE_WORDS: usize = 1_000_000;

/// How quoted text is marked in [`Field::pattern`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum Marking {
    Glob,
    Regex,
    Replacement,
}

#[derive(Debug, Default, Clone)]
struct Field {
    text: String,
    /// The same text, with the quoted parts marked as plain.
    pattern: String,
}

struct Fields {
    done: Vec<Field>,
    current: Option<Field>,
    /// Characters that split unquoted values, or `None` to never split.
    separators: Option<String>,
    /// Set inside `${name:-...}`, where written text is split as well.
    split_text: bool,
    marking: Marking,
}

impl Fields {
    fn new(separators: Option<String>, marking: Marking) -> Self {
        Fields { done: Vec::new(), current: None, separators, split_text: false, marking }
    }

    fn touch(&mut self) -> &mut Field {
        self.current.get_or_insert_default()
    }

    fn finish(&mut self) {
        self.done.push(self.current.take().unwrap_or_default());
    }

    fn plain(&mut self, text: &str) {
        let field = self.touch();
        field.text.push_str(text);
        field.pattern.push_str(text);
    }

    fn quoted(&mut self, text: &str) {
        let marking = self.marking;
        let field = self.touch();
        field.text.push_str(text);
        if marking == Marking::Regex {
            field.pattern.push_str(&regex::escape(text));
            return;
        }
        for c in text.chars() {
            let mark = match marking {
                Marking::Replacement => c == '&' || c == '\\',
                _ => !c.is_alphanumeric(),
            };
            if mark {
                field.pattern.push('\\');
            }
            field.pattern.push(c);
        }
    }

    /// The value of an expansion, split if it is unquoted.
    fn value(&mut self, text: &str, quoted: bool) {
        if quoted {
            return self.quoted(text);
        }
        let Some(separators) = self.separators.clone() else {
            if !text.is_empty() {
                self.plain(text);
            }
            return;
        };
        let is_space = |c: char| c.is_ascii_whitespace() && separators.contains(c);
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if !separators.contains(c) {
                self.plain(c.encode_utf8(&mut [0; 4]));
                continue;
            }
            // Blanks around one other separator count as part of it.
            let mut hard = !is_space(c);
            while let Some(next) = chars.peek().copied() {
                if is_space(next) {
                    chars.next();
                } else if !hard && separators.contains(next) {
                    hard = true;
                    chars.next();
                } else {
                    break;
                }
            }
            if hard || self.current.is_some() {
                self.finish();
            }
        }
    }

    fn into_fields(mut self) -> Vec<Field> {
        self.done.extend(self.current);
        self.done
    }

    fn into_one(self) -> Field {
        let mut whole = Field::default();
        for (i, field) in self.into_fields().into_iter().enumerate() {
            if i > 0 {
                whole.text.push(' ');
                whole.pattern.push(' ');
            }
            whole.text.push_str(&field.text);
            whole.pattern.push_str(&field.pattern);
        }
        whole
    }
}

/// What a parameter stands for.
enum Found {
    One(Option<String>),
    Many { items: Vec<String>, star: bool },
}

impl Shell {
    /// Expands words into arguments.
    pub fn expand_words(&mut self, words: &[Word]) -> Result<Vec<String>, Flow> {
        let mut out = Vec::new();
        for word in words {
            self.expand_word(word, &mut out)?;
        }
        Ok(out)
    }

    pub fn expand_word(&mut self, word: &Word, out: &mut Vec<String>) -> Result<(), Flow> {
        let has_brace = |part: &Part| if let Part::Literal(text) = part { text.contains('{') } else { false };
        if !self.state.options.braceexpand || !word.iter().any(has_brace) {
            return self.expand_single(word, out);
        }
        let words = braces(word);
        if words.len() > MAX_BRACE_WORDS {
            return Err(self.abort("brace expansion: too many words"));
        }
        words.iter().try_for_each(|word| self.expand_single(word, out))
    }

    fn expand_single(&mut self, word: &Word, out: &mut Vec<String>) -> Result<(), Flow> {
        let separators = self.text("IFS").unwrap_or_else(|| " \t\n".to_string());
        let mut fields = Fields::new(Some(separators), Marking::Glob);
        self.expand_parts(word, false, true, &mut fields)?;
        for field in fields.into_fields() {
            if self.state.options.noglob || !field.pattern.contains(['*', '?', '[', '(']) {
                out.push(field.text);
                continue;
            }
            let found = self.file_names(&field.pattern);
            if !found.is_empty() {
                out.extend(found);
            } else if self.state.options.failglob && self.is_magic(&field.pattern) {
                return Err(self.abort(&format!("no match: {}", field.text)));
            } else if !self.state.options.nullglob || !self.is_magic(&field.pattern) {
                out.push(field.text);
            }
        }
        Ok(())
    }

    fn one(&mut self, word: &Word, marking: Marking, tilde: bool) -> Result<Field, Flow> {
        let mut fields = Fields::new(None, marking);
        self.expand_parts(word, false, tilde, &mut fields)?;
        Ok(fields.into_one())
    }

    /// Expands a word without splitting it or looking for files.
    pub fn expand_text(&mut self, word: &Word) -> Result<String, Flow> {
        Ok(self.one(word, Marking::Glob, true)?.text)
    }

    /// As [`Self::expand_text`], where `~` also counts after each colon.
    pub fn expand_assigned(&mut self, word: &Word) -> Result<String, Flow> {
        if !word.iter().any(|part| matches!(part, Part::Literal(text) if text.contains(":~"))) {
            return self.expand_text(word);
        }
        let mut pieces: Vec<Word> = vec![Vec::new()];
        for part in word {
            let Part::Literal(text) = part else {
                pieces.last_mut().unwrap().push(part.clone());
                continue;
            };
            for (i, piece) in text.split(':').enumerate() {
                if i > 0 {
                    pieces.push(Vec::new());
                }
                if !piece.is_empty() {
                    pieces.last_mut().unwrap().push(Part::Literal(piece.to_string()));
                }
            }
        }
        let texts: Vec<String> =
            pieces.iter().map(|piece| self.expand_text(piece)).collect::<Result<_, _>>()?;
        Ok(texts.join(":"))
    }

    /// The body of a here-document, or arithmetic text.
    pub fn expand_document(&mut self, word: &Word) -> Result<String, Flow> {
        let mut fields = Fields::new(None, Marking::Glob);
        self.expand_parts(word, true, false, &mut fields)?;
        Ok(fields.into_one().text)
    }

    pub fn expand_pattern(&mut self, word: &Word, extended: bool) -> Result<Pattern, Flow> {
        let field = self.one(word, Marking::Glob, true)?;
        let written = word.iter().any(|part| matches!(part, Part::Literal(text) if text.contains('(')));
        let options = &self.state.options;
        let extended = extended || written || options.extglob;
        Ok(Pattern::new(&field.pattern, extended, options.nocasematch))
    }

    pub fn expand_regex(&mut self, word: &Word) -> Result<String, Flow> {
        Ok(self.one(word, Marking::Regex, true)?.pattern)
    }

    fn expand_parts(
        &mut self,
        parts: &[Part],
        quoted: bool,
        tilde: bool,
        fields: &mut Fields,
    ) -> Result<(), Flow> {
        for (i, part) in parts.iter().enumerate() {
            match part {
                Part::Literal(text) if quoted => fields.quoted(text),
                Part::Literal(text) => {
                    let mut rest = text.as_str();
                    // An argument such as `folder=~/x` looks like an assignment.
                    let start = match text.split_once('=') {
                        Some((name, _)) if fields.separators.is_some() && is_name(name) => name.len() + 1,
                        _ => 0,
                    };
                    if i == 0 && tilde && text[start..].starts_with('~') {
                        let end = text[start..].find('/').map_or(text.len(), |at| start + at);
                        if (end < text.len() || parts.len() == 1)
                            && let Some(home) = self.home(&text[start..end])
                        {
                            if start > 0 {
                                fields.plain(&text[..start]);
                            }
                            fields.quoted(&home);
                            rest = &text[end..];
                        }
                    }
                    if fields.split_text {
                        fields.value(rest, false);
                    } else if !rest.is_empty() {
                        fields.plain(rest);
                    }
                }
                Part::Quoted(text) => fields.quoted(text),
                Part::DoubleQuoted(inner) => {
                    // "$@" without arguments gives no word at all.
                    let mut only_lists = !inner.is_empty();
                    for part in inner {
                        only_lists &= self.is_empty_list(part);
                    }
                    if !only_lists {
                        fields.touch();
                    }
                    self.expand_parts(inner, true, false, fields)?;
                }
                Part::Parameter(parameter) => self.parameter(parameter, quoted, fields)?,
                Part::Command(list) => {
                    let text = self.command_output(list)?;
                    fields.value(&text, quoted);
                }
                Part::Arith(word) => {
                    let text = self.expand_document(word)?;
                    let value = self.arith(&text)?.to_string();
                    fields.value(&value, quoted);
                }
                Part::Process { input, list } => {
                    let name = self.process(*input, list)?;
                    fields.quoted(&name);
                }
            }
        }
        Ok(())
    }

    fn is_empty_list(&self, part: &Part) -> bool {
        let Part::Parameter(parameter) = part else { return false };
        if matches!(parameter.operation, Operation::Default { .. } | Operation::Length) {
            return false;
        }
        match (&parameter.name[..], &parameter.index) {
            ("@", None) => self.state.positional.is_empty(),
            (name, Some(Index::At)) => self.elements(&self.resolve(name)).is_empty(),
            _ => matches!(parameter.operation, Operation::Names { star: false }),
        }
    }

    fn home(&self, tilde: &str) -> Option<String> {
        match tilde {
            "~" => self.text("HOME"),
            "~+" => self.text("PWD"),
            "~-" => self.text("OLDPWD"),
            _ => None,
        }
    }

    /// Runs `list` and returns its output without the final newlines.
    fn command_output(&mut self, list: &List) -> Result<String, Flow> {
        let content = Content::default();
        let stream = Stream::open(Rc::clone(&content), false, true, true);
        let status = self.subshell(|shell| {
            if !shell.state.options.inherit_errexit {
                shell.state.options.errexit = false;
            }
            shell.state.fds.insert(1, stream);
            if let Some(source) = only_reads(list) {
                let source = shell.expand_text(source)?;
                return shell.copy_file(&source);
            }
            shell.list(list)
        })?;
        self.substitution_status = Some(status);
        // Zero bytes cannot be part of a value.
        let bytes: Vec<u8> = content.bytes.borrow().iter().copied().filter(|b| *b != 0).collect();
        let text = String::from_utf8_lossy(&bytes);
        Ok(text.trim_end_matches('\n').to_string())
    }

    fn process(&mut self, input: bool, list: &List) -> Result<String, Flow> {
        let content = Content::default();
        let fd = (10..=63).rev().find(|fd| !self.state.fds.contains_key(fd));
        let Some(fd) = fd else { return Err(self.abort("too many open files")) };
        let stream = if input {
            let writer = Stream::open(Rc::clone(&content), false, true, true);
            self.subshell(|shell| {
                shell.state.fds.insert(1, writer);
                shell.list(list)
            })?;
            Stream::reader(content)
        } else {
            let fds = self.state.fds.clone();
            self.waiting.push(Waiting { input: Rc::clone(&content), list: list.clone(), fds });
            Stream::open(content, false, true, true)
        };
        self.state.fds.insert(fd, stream);
        self.process_fds.push(fd);
        Ok(format!("/dev/fd/{fd}"))
    }

    // Parameters.

    fn find(&mut self, name: &str, index: Option<&Index>) -> Result<Found, Flow> {
        let state = &self.state;
        Ok(Found::One(match name {
            "@" | "*" => {
                return Ok(Found::Many { items: state.positional.clone(), star: name == "*" });
            }
            "#" => Some(state.positional.len().to_string()),
            "?" => Some(state.status.to_string()),
            "$" => Some("1".to_string()),
            "!" => state.last_background.map(|id| id.to_string()),
            "-" => Some(state.options.letters()),
            _ if name.starts_with(|c: char| c.is_ascii_digit()) => {
                let number: usize = name.parse().unwrap_or(usize::MAX);
                match number.checked_sub(1) {
                    Some(place) => state.positional.get(place).cloned(),
                    None => Some(state.name.clone()),
                }
            }
            _ => {
                let mut name = self.resolve(name);
                let mut index = index.cloned();
                // A reference may point at one element.
                if let Some((array, key)) = name.strip_suffix(']').and_then(|n| n.split_once('[')) {
                    index = Some(Index::Of(vec![Part::Quoted(key.to_string())]));
                    name = array.to_string();
                }
                match index {
                    None => self.text(&name),
                    Some(Index::Of(word)) => {
                        let text = self.expand_text(&word)?;
                        let key = self.key(&name, &text)?;
                        self.read_place(&Place { name, index: Some(key) })
                    }
                    Some(index) => {
                        let items = self.elements(&name).into_iter().map(|(_, v)| v).collect();
                        return Ok(Found::Many { items, star: matches!(index, Index::Star) });
                    }
                }
            }
        }))
    }

    fn joiner(&self) -> String {
        self.text("IFS").map_or(" ".to_string(), |ifs| ifs.chars().take(1).collect())
    }

    fn emit(&mut self, found: Found, quoted: bool, fields: &mut Fields) {
        match found {
            Found::One(text) => fields.value(&text.unwrap_or_default(), quoted),
            Found::Many { items, star: true } if quoted || fields.separators.is_none() => {
                fields.value(&items.join(&self.joiner()), quoted);
            }
            Found::Many { items, .. } => {
                for (i, item) in items.iter().enumerate() {
                    if i > 0 && (quoted || fields.current.is_some()) {
                        fields.finish();
                    }
                    fields.value(item, quoted);
                }
            }
        }
    }

    fn parameter(&mut self, parameter: &Parameter, quoted: bool, fields: &mut Fields) -> Result<(), Flow> {
        let mut name = parameter.name.clone();
        let mut index = parameter.index.clone();

        match &parameter.operation {
            Operation::Unknown => {
                return Err(self.abort(&format!("${{{name}}}: bad substitution")));
            }
            Operation::Names { star } => {
                let names = self.visible().into_keys().filter(|found| found.starts_with(&name));
                let found = Found::Many { items: names.collect(), star: *star };
                self.emit(found, quoted, fields);
                return Ok(());
            }
            Operation::Keys => {
                let items = self.elements(&self.resolve(&name)).into_iter().map(|(key, _)| match key {
                    Key::Number(number) => number.to_string(),
                    Key::Text(text) => text,
                });
                let star = matches!(index, Some(Index::Star));
                self.emit(Found::Many { items: items.collect(), star }, quoted, fields);
                return Ok(());
            }
            _ => {}
        }

        if parameter.indirect {
            if let Some(variable) = self.variable(&name).filter(|variable| variable.reference) {
                let text = match &variable.value {
                    Some(Value::Text(text)) => text.clone(),
                    _ => String::new(),
                };
                fields.value(&text, quoted);
                return Ok(());
            }
            let target = match self.find(&name, index.as_ref())? {
                Found::One(Some(target)) => target,
                Found::Many { items, .. } if items.len() == 1 => items[0].clone(),
                _ => return Err(self.abort(&format!("{name}: invalid indirect expansion"))),
            };
            (name, index) = match target.strip_suffix(']').and_then(|t| t.split_once('[')) {
                Some((array, "@")) => (array.to_string(), Some(Index::At)),
                Some((array, "*")) => (array.to_string(), Some(Index::Star)),
                Some((array, key)) => {
                    (array.to_string(), Some(Index::Of(vec![Part::Quoted(key.to_string())])))
                }
                None => (target.clone(), None),
            };
            let special = name.len() == 1 && "@*#?-$!".contains(&name);
            if !is_name(&name) && !special && name.parse::<usize>().is_err() {
                return Err(self.abort(&format!("{target}: invalid variable name")));
            }
        }

        let found = self.find(&name, index.as_ref())?;
        let is_set = match &found {
            Found::One(text) => text.is_some(),
            Found::Many { items, .. } => !items.is_empty(),
        };

        if let Operation::Default { kind, colon, word } = &parameter.operation {
            let is_empty = match &found {
                Found::One(text) => text.as_ref().is_none_or(String::is_empty),
                Found::Many { items, .. } => items.is_empty() || (items.len() == 1 && items[0].is_empty()),
            };
            let present = is_set && !(*colon && is_empty);
            if *kind == '+' {
                return if present { self.default_word(word, quoted, fields) } else { Ok(()) };
            }
            if present {
                self.emit(found, quoted, fields);
                return Ok(());
            }
            return match kind {
                '-' => self.default_word(word, quoted, fields),
                '=' => {
                    if !is_name(&name) {
                        return Err(self.fatal(&format!("${name}: cannot assign in this way")));
                    }
                    let text = self.expand_text(word)?;
                    let key = match index {
                        Some(Index::Of(word)) => {
                            let text = self.expand_text(&word)?;
                            Some(self.key(&name, &text)?)
                        }
                        _ => None,
                    };
                    self.write_place(&Place { name, index: key }, &text, false)?;
                    fields.value(&text, quoted);
                    Ok(())
                }
                _ => {
                    let mut message = self.expand_text(word)?;
                    if message.is_empty() {
                        let what = if *colon { "parameter null or not set" } else { "parameter not set" };
                        message = what.to_string();
                    }
                    Err(self.fatal(&format!("{name}: {message}")))
                }
            };
        }

        let is_list = matches!(found, Found::Many { .. });
        if !is_set && !is_list && self.state.options.nounset {
            return Err(self.fatal(&format!("{name}: unbound variable")));
        }

        let found = match &parameter.operation {
            Operation::Length => {
                let length = match &found {
                    Found::One(text) => text.as_ref().map_or(0, |text| text.chars().count()),
                    Found::Many { items, .. } => items.len(),
                };
                Found::One(Some(length.to_string()))
            }
            Operation::Substring { offset, length } => {
                self.substring(&name, found, offset, length.as_ref())?
            }
            Operation::RemovePrefix { longest, pattern } => {
                let pattern = self.expand_pattern(pattern, false)?;
                each(found, |text| {
                    let chars: Vec<char> = text.chars().collect();
                    let ends = pattern.ends(&chars, 0);
                    let end = if *longest {
                        ends.iter().rposition(|end| *end)
                    } else {
                        ends.iter().position(|end| *end)
                    };
                    chars[end.unwrap_or(0)..].iter().collect()
                })
            }
            Operation::RemoveSuffix { longest, pattern } => {
                let pattern = self.expand_pattern(pattern, false)?;
                each(found, |text| {
                    let chars: Vec<char> = text.chars().collect();
                    let reaches = |start: &usize| pattern.ends(&chars, *start)[chars.len()];
                    let start = if *longest {
                        (0..=chars.len()).find(reaches)
                    } else {
                        (0..=chars.len()).rev().find(reaches)
                    };
                    chars[..start.unwrap_or(chars.len())].iter().collect()
                })
            }
            Operation::Replace { mode, pattern, replacement } => {
                let pattern = self.expand_pattern(pattern, false)?;
                let replacement = self.one(replacement, Marking::Replacement, true)?.pattern;
                each(found, |text| replace(&text, &pattern, &replacement, *mode))
            }
            Operation::Case { upper, all, pattern } => {
                let pattern = match pattern {
                    Some(word) => Some(self.expand_pattern(word, false)?),
                    None => None,
                };
                each(found, |text| change_case(&text, *upper, *all, pattern.as_ref()))
            }
            Operation::Transform(kind) => self.transform(*kind, &name, found, is_set)?,
            _ => found,
        };
        self.emit(found, quoted, fields);
        Ok(())
    }

    fn default_word(&mut self, word: &Word, quoted: bool, fields: &mut Fields) -> Result<(), Flow> {
        let outer = std::mem::replace(&mut fields.split_text, true);
        let result = self.expand_parts(word, quoted, true, fields);
        fields.split_text = outer;
        result
    }

    fn substring(
        &mut self,
        name: &str,
        found: Found,
        offset: &Word,
        length: Option<&Word>,
    ) -> Result<Found, Flow> {
        let offset = self.expand_document(offset)?;
        let offset = self.arith(&offset)?;
        let length = match length {
            Some(word) => {
                let text = self.expand_document(word)?;
                Some(self.arith(&text)?)
            }
            None => None,
        };
        let range = |shell: &mut Self, total: i64, is_list: bool| {
            let start = if offset < 0 { total + offset } else { offset };
            if start < 0 || start > total {
                return Ok(0..0);
            }
            let end = match length {
                None => total,
                Some(length) if length >= 0 => start.saturating_add(length).min(total),
                Some(length) if is_list || total + length < start => {
                    return Err(shell.abort(&format!("{length}: substring expression < 0")));
                }
                Some(length) => total + length,
            };
            Ok(start as usize..end as usize)
        };
        Ok(match found {
            Found::One(text) => {
                let chars: Vec<char> = text.unwrap_or_default().chars().collect();
                let range = range(self, chars.len() as i64, false)?;
                Found::One(Some(chars[range].iter().collect()))
            }
            Found::Many { mut items, star } if name == "@" || name == "*" => {
                items.insert(0, self.state.name.clone());
                let range = range(self, items.len() as i64, true)?;
                Found::Many { items: items[range].to_vec(), star }
            }
            Found::Many { items, star } => {
                // The offset counts index numbers, the length counts elements.
                let keys = self.elements(&self.resolve(name));
                let last = match keys.last() {
                    Some((Key::Number(number), _)) => number + 1,
                    _ => items.len() as i64,
                };
                let start = if offset < 0 { last + offset } else { offset };
                let count = match length {
                    Some(length) if length < 0 => {
                        return Err(self.abort(&format!("{length}: substring expression < 0")));
                    }
                    Some(length) => length as usize,
                    None => usize::MAX,
                };
                let chosen = keys.into_iter().enumerate().filter(|(i, (key, _))| {
                    start >= 0
                        && match key {
                            Key::Number(number) => *number >= start,
                            Key::Text(_) => *i as i64 >= start,
                        }
                });
                Found::Many { items: chosen.take(count).map(|(_, (_, v))| v).collect(), star }
            }
        })
    }

    fn transform(&mut self, kind: char, name: &str, found: Found, set: bool) -> Result<Found, Flow> {
        let variable = self.variable(&self.resolve(name)).cloned();
        Ok(match kind {
            'a' => Found::One(Some(variable.map(|v| v.flags()).unwrap_or_default())),
            _ if !set => found,
            'A' => {
                let text = match (&variable, &found) {
                    (Some(variable), Found::One(Some(text))) if variable.flags().is_empty() => {
                        format!("{name}={}", quote(text))
                    }
                    (Some(variable), Found::One(Some(text))) => {
                        format!("declare -{} {name}={}", variable.flags(), quote(text))
                    }
                    (Some(variable), _) => variable.declaration(name),
                    (None, _) => String::new(),
                };
                Found::One(Some(text))
            }
            'Q' => each(found, |text| quote(&text)),
            'E' => each(found, |text| ansi_c(&text)),
            'U' => each(found, |text| text.to_uppercase()),
            'u' => each(found, |text| change_case(&text, true, false, None)),
            'L' => each(found, |text| text.to_lowercase()),
            _ => return Err(self.abort(&format!("${{{name}@{kind}}} is not supported yet"))),
        })
    }

    // File names.

    fn is_magic(&self, pattern: &str) -> bool {
        Pattern::new(pattern, self.state.options.extglob || pattern.contains('('), false).is_magic()
    }

    /// The files that match, sorted.
    fn file_names(&self, pattern: &str) -> Vec<String> {
        let options = &self.state.options;
        if !self.is_magic(pattern) {
            return Vec::new();
        }
        let mut found: Vec<String> = vec![String::new()];
        let steps: Vec<&str> = pattern.split('/').collect();
        for (i, step) in steps.iter().enumerate() {
            let step = step.strip_suffix('\\').unwrap_or(step);
            let last = i + 1 == steps.len();
            let mut next = Vec::new();
            for base in &found {
                if options.globstar && step == "**" {
                    self.deep(base, last, &mut next);
                    continue;
                }
                if step.is_empty() {
                    next.push(if last { base.clone() } else { format!("{base}/") });
                    continue;
                }
                let matcher = Pattern::new(step, true, options.nocaseglob);
                let end = if last { "" } else { "/" };
                if let Some(name) = matcher.plain() {
                    let path = format!("{base}{name}");
                    let absolute = absolute(&self.state.folder, &path);
                    let ok = match self.files.find(&absolute) {
                        Some(crate::files::Found::Folder) => true,
                        Some(crate::files::Found::File(_)) => last,
                        None => false,
                    };
                    if ok {
                        next.push(path + end);
                    }
                    continue;
                }
                let folder = absolute(&self.state.folder, if base.is_empty() { "." } else { base });
                for name in self.files.list(&folder).unwrap_or_default() {
                    let hidden = name.starts_with('.') && !matcher.starts_with_dot() && !options.dotglob;
                    if hidden || !matcher.matches(&name) {
                        continue;
                    }
                    let is_folder = self.files.list(&absolute(&folder, &name)).is_some();
                    if last || is_folder {
                        next.push(format!("{base}{name}{end}"));
                    }
                }
            }
            found = next;
        }
        found.sort();
        found.dedup();
        found
    }

    /// `**`: this folder and everything below it.
    fn deep(&self, base: &str, last: bool, out: &mut Vec<String>) {
        if !last || !base.is_empty() {
            out.push(base.to_string());
        }
        let folder = absolute(&self.state.folder, if base.is_empty() { "." } else { base });
        for name in self.files.list(&folder).unwrap_or_default() {
            if name.starts_with('.') && !self.state.options.dotglob {
                continue;
            }
            let is_folder = self.files.list(&absolute(&folder, &name)).is_some();
            if last {
                out.push(format!("{base}{name}"));
            }
            if is_folder {
                let start = out.len();
                self.deep(&format!("{base}{name}/"), last, out);
                if last {
                    out.remove(start);
                }
            }
        }
    }
}

/// `$(<file)`
fn only_reads(list: &List) -> Option<&Word> {
    let [Item { chain, background: false }] = &list[..] else { return None };
    let [stage] = &chain.first.stages[..] else { return None };
    if !chain.rest.is_empty() || chain.first.negate {
        return None;
    }
    let Kind::Simple { assignments, args } = &stage.command.kind else { return None };
    match &stage.command.redirects[..] {
        [Redirect { fd: None | Some(0), variable: None, kind: RedirectKind::Read(word) }]
            if assignments.is_empty() && args.is_empty() =>
        {
            Some(word)
        }
        _ => None,
    }
}

fn each(found: Found, change: impl Fn(String) -> String) -> Found {
    match found {
        Found::One(text) => Found::One(text.map(change)),
        Found::Many { items, star } => Found::Many { items: items.into_iter().map(change).collect(), star },
    }
}

fn change_case(text: &str, upper: bool, all: bool, pattern: Option<&Pattern>) -> String {
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        let fits = pattern.is_none_or(|pattern| pattern.matches(&c.to_string()));
        if !fits || (i > 0 && !all) {
            out.push(c);
        } else if upper {
            out.extend(c.to_uppercase());
        } else {
            out.extend(c.to_lowercase());
        }
    }
    out
}

fn replace(text: &str, pattern: &Pattern, replacement: &str, mode: ReplaceMode) -> String {
    let fill = |out: &mut String, matched: &str| {
        let mut chars = replacement.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '&' => out.push_str(matched),
                '\\' if matches!(chars.peek(), Some('&' | '\\')) => out.extend(chars.next()),
                _ => out.push(c),
            }
        }
    };
    let mut out = String::new();
    if let Some(plain) = pattern.plain()
        && !plain.is_empty()
        && matches!(mode, ReplaceMode::First | ReplaceMode::All)
    {
        // Plain text is found much faster this way.
        let mut rest = text;
        while let Some(start) = rest.find(&plain) {
            out.push_str(&rest[..start]);
            fill(&mut out, &plain);
            rest = &rest[start + plain.len()..];
            if mode == ReplaceMode::First {
                break;
            }
        }
        return out + rest;
    }

    let chars: Vec<char> = text.chars().collect();
    let mut position = 0;
    let mut done = false;
    while position <= chars.len() {
        let candidate = match mode {
            _ if done => false,
            ReplaceMode::Prefix => position == 0,
            _ => true,
        };
        let end = candidate
            .then(|| pattern.ends(&chars, position))
            .and_then(|ends| match mode {
                ReplaceMode::Suffix => ends[chars.len()].then_some(chars.len()),
                _ => ends.iter().rposition(|end| *end),
            })
            // An empty match only counts at a fixed end of the text.
            .filter(|end| *end > position || matches!(mode, ReplaceMode::Prefix | ReplaceMode::Suffix));
        if let Some(end) = end {
            let matched: String = chars[position..end].iter().collect();
            fill(&mut out, &matched);
            done = mode != ReplaceMode::All;
            if end > position {
                position = end;
                continue;
            }
        }
        out.extend(chars.get(position));
        position += 1;
    }
    out
}

// Braces.

#[derive(Clone)]
enum Piece {
    Char(char),
    Other(Part),
}

/// `a{b,c}d` as `abd` and `acd`. Stops growing past the limit.
fn braces(word: &Word) -> Vec<Word> {
    let mut pieces = Vec::new();
    for part in word {
        match part {
            Part::Literal(text) => pieces.extend(text.chars().map(Piece::Char)),
            other => pieces.push(Piece::Other(other.clone())),
        }
    }
    expand_braces(&pieces, 0)
        .into_iter()
        .map(|pieces| {
            let mut word: Word = Vec::new();
            for piece in pieces {
                match (piece, word.last_mut()) {
                    (Piece::Char(c), Some(Part::Literal(text))) => text.push(c),
                    (Piece::Char(c), _) => word.push(Part::Literal(c.to_string())),
                    (Piece::Other(part), _) => word.push(part),
                }
            }
            word
        })
        .collect()
}

fn expand_braces(pieces: &[Piece], depth: usize) -> Vec<Vec<Piece>> {
    let is = |i: usize, c: char| matches!(pieces.get(i), Some(Piece::Char(found)) if *found == c);
    let opens = (0..pieces.len()).filter(|i| is(*i, '{'));
    for open in opens.take(if depth < 50 { usize::MAX } else { 0 }) {
        let mut level = 0;
        let mut commas = Vec::new();
        let close = (open..pieces.len()).find(|i| {
            if is(*i, '{') {
                level += 1;
            } else if is(*i, '}') {
                level -= 1;
            } else if is(*i, ',') && level == 1 {
                commas.push(*i);
            }
            level == 0
        });
        let Some(close) = close else { continue };
        let choices: Vec<Vec<Piece>> = if commas.is_empty() {
            match sequence(&pieces[open + 1..close]) {
                Some(words) => words.iter().map(|word| word.chars().map(Piece::Char).collect()).collect(),
                None => continue,
            }
        } else {
            let mut choices = Vec::new();
            let mut start = open + 1;
            for end in commas.into_iter().chain([close]) {
                choices.extend(expand_braces(&pieces[start..end], depth + 1));
                start = end + 1;
            }
            choices
        };
        let tails = expand_braces(&pieces[close + 1..], depth);
        let mut out = Vec::new();
        for choice in &choices {
            for tail in &tails {
                if out.len() > MAX_BRACE_WORDS {
                    return out;
                }
                out.push([&pieces[..open], choice, tail].concat());
            }
        }
        return out;
    }
    vec![pieces.to_vec()]
}

/// The inside of `{1..5}`, `{a..e}` or `{0..10..2}`.
fn sequence(pieces: &[Piece]) -> Option<Vec<String>> {
    let text: String = pieces
        .iter()
        .map(|piece| if let Piece::Char(c) = piece { Some(*c) } else { None })
        .collect::<Option<_>>()?;
    let parts: Vec<&str> = text.split("..").collect();
    let (from, to, step) = match parts[..] {
        [from, to] => (from, to, 1),
        [from, to, step] => (from, to, step.parse::<i64>().ok()?),
        _ => return None,
    };
    let step = step.unsigned_abs().max(1) as usize;
    let single = |text: &str| {
        let mut chars = text.chars();
        chars.next().filter(|c| c.is_ascii_alphabetic() && chars.next().is_none())
    };
    let count = |low: i64, high: i64| -> Vec<i64> {
        let up = low <= high;
        let (start, end) = if up { (low, high) } else { (high, low) };
        let most = MAX_BRACE_WORDS + 1;
        if up {
            (start..=end).step_by(step).take(most).collect()
        } else {
            (start..=end).rev().step_by(step).take(most).collect()
        }
    };
    if let (Some(from), Some(to)) = (single(from), single(to)) {
        let codes = count(from as i64, to as i64);
        return Some(codes.into_iter().map(|code| char::from(code as u8).to_string()).collect());
    }
    let (low, high): (i64, i64) = (from.parse().ok()?, to.parse().ok()?);
    let padded = |text: &str| {
        let digits = text.trim_start_matches('-');
        digits.len() > 1 && digits.starts_with('0')
    };
    let width =
        if padded(from) || padded(to) { from.len().max(to.len()).min(usize::from(u16::MAX)) } else { 0 };
    Some(count(low, high).into_iter().map(|n| format!("{n:0width$}")).collect())
}
