//! Reads rule files. Whatever is not understood is an error, since a line
//! that is skipped could be one that somebody relies on.

use std::collections::HashMap;
use std::sync::Arc;

use crate::number::Number;
use crate::pattern::{Common, Pattern, common};
use crate::request::{Scheme, Url, is_json, is_reserved, is_segment, is_token, read_host, read_start};
use crate::rules::*;

type Result<T> = std::result::Result<T, Wrong>;

/// What is wrong, and on which line.
struct Wrong(usize, String);

const MAX_COUNT: usize = 10_000;
const MAX_LIST: usize = 100_000;

/// Words that begin a line of a rule, so no part of a path has such a name.
const WORDS: [&str; 6] = ["at", "body", "header", "query", "reply", "when"];

/// The longest that an answer from another cell, or something that waits, may
/// take in seconds.
const LONGEST_ANSWER: u64 = 3600;
const LONGEST_VALID: u64 = 30 * 24 * 3600;

/// How long an answer may take if the rule does not say it.
const USUAL_ANSWER: u64 = 30;

/// A line, with the lines that are further in below it.
#[derive(Clone)]
struct Line<'a> {
    number: usize,
    text: &'a str,
    below: Vec<Line<'a>>,
}

impl Line<'_> {
    fn wrong<T>(&self, message: impl Into<String>) -> Result<T> {
        Err(Wrong(self.number, message.into()))
    }

    fn alone(&self) -> Result<()> {
        match self.below.first() {
            Some(line) => line.wrong("this line belongs to nothing. Is it too far in?"),
            None => Ok(()),
        }
    }
}

/// Without a comment, which begins with a `#` after a space. A pattern goes
/// on to the end of its line, and a quoted text can have any character.
fn without_comment(text: &str) -> &str {
    let mut quoted = false;
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        match c {
            '"' if before != '\\' => quoted = !quoted,
            '#' if !quoted && before == ' ' => return text[..at].trim_end(),
            'l' if !quoted && before == ' ' && text[at..].starts_with("like ") => break,
            _ => {}
        }
        before = c;
    }
    text.trim_end()
}

fn lines(text: &str) -> Result<Vec<Line<'_>>> {
    let mut flat = Vec::new();
    for (number, line) in (1..).zip(text.lines()) {
        let content = line.trim_start_matches(' ');
        let used = without_comment(content);
        if used.is_empty() {
            continue;
        }
        if used.contains(|c: char| c.is_control()) {
            return Err(Wrong(number, "use spaces, and no tabs or other control characters".to_string()));
        }
        flat.push((line.len() - content.len(), Line { number, text: used, below: Vec::new() }));
    }
    // From the end, so each line is complete when it is put below another.
    let mut open: Vec<(usize, Line)> = Vec::new();
    while let Some((indent, mut line)) = flat.pop() {
        while open.last().is_some_and(|(other, _)| *other > indent) {
            line.below.extend(open.pop().map(|(_, below)| below));
        }
        open.push((indent, line));
    }
    let mut lines: Vec<Line> = Vec::new();
    for (indent, line) in open.into_iter().rev() {
        if indent > 0 {
            return line.wrong("this line is further in than the first one");
        }
        lines.push(line);
    }
    check_even(&lines, text)?;
    Ok(lines)
}

/// All lines below the same one must be equally far in.
fn check_even(lines: &[Line], text: &str) -> Result<()> {
    let indent = |line: &Line| {
        let all = text.lines().nth(line.number - 1).unwrap_or_default();
        all.len() - all.trim_start_matches(' ').len()
    };
    for line in lines {
        if indent(line) != indent(&lines[0]) {
            return line.wrong(format!("this line should be as far in as line {}", lines[0].number));
        }
        check_even(&line.below, text)?;
    }
    Ok(())
}

/// The words of a line, taken from the start.
struct Words<'a> {
    line: usize,
    rest: &'a str,
}

impl<'a> Words<'a> {
    fn new(line: &Line<'a>) -> Self {
        Words { line: line.number, rest: line.text }
    }

    fn wrong<T>(&self, message: impl Into<String>) -> Result<T> {
        Err(Wrong(self.line, message.into()))
    }

    fn peek(&self) -> &'a str {
        self.rest.split(' ').next().unwrap_or_default()
    }

    fn next(&mut self) -> &'a str {
        let word = self.peek();
        self.rest = self.rest[word.len()..].trim_start_matches(' ');
        word
    }

    fn takes(&mut self, words: &str) -> bool {
        let mut ahead = Words { line: self.line, rest: self.rest };
        let found = words.split(' ').all(|word| ahead.next() == word);
        if found {
            self.rest = ahead.rest;
        }
        found
    }

    /// A name, in quotes if it has unusual characters.
    fn name(&mut self) -> Result<String> {
        if self.rest.starts_with('"') {
            return self.quoted();
        }
        match self.next() {
            word if is_token(word) => Ok(word.to_string()),
            "" => self.wrong("a name is missing here"),
            word => {
                self.wrong(format!("{word} is not a name. Put it in quotes if it has unusual characters"))
            }
        }
    }

    fn quoted(&mut self) -> Result<String> {
        let mut text = String::new();
        let mut chars = self.rest.char_indices().skip(1);
        while let Some((at, c)) = chars.next() {
            match c {
                '"' => {
                    let after = &self.rest[at + 1..];
                    if !after.is_empty() && !after.starts_with(' ') {
                        return self.wrong("there should be a space after the quote");
                    }
                    self.rest = after.trim_start_matches(' ');
                    return Ok(text);
                }
                '\\' => match chars.next() {
                    Some((_, c @ ('"' | '\\'))) => text.push(c),
                    _ => return self.wrong("in quotes, \\ only goes before \" and another \\"),
                },
                c => text.push(c),
            }
        }
        self.wrong("a quote is missing at the end")
    }

    fn number(&mut self) -> Result<Number> {
        let word = self.next();
        match Number::parse_plain(word) {
            Some(number) => Ok(number),
            None if word.is_empty() => self.wrong("a number is missing here"),
            None => self.wrong(format!("{word} is not a number, or has more than 15 digits")),
        }
    }

    fn count(&mut self, most: usize) -> Result<usize> {
        let word = self.next();
        let digits = !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_digit());
        match word.parse() {
            Ok(count) if digits && count <= most => Ok(count),
            _ => self.wrong(format!("{word:?} should be a whole number, and at most {most}")),
        }
    }

    /// A time in seconds, such as `20 seconds`.
    fn time(&mut self, most: u64) -> Result<u64> {
        let count = self.count(MAX_COUNT)? as u64;
        let word = self.next();
        match unit(word.strip_suffix('s').unwrap_or(word)).map(|unit| unit * count) {
            Some(seconds) if (1..=most).contains(&seconds) => Ok(seconds),
            Some(_) => self.wrong(format!("this is from 1 second to {}", written_time(most))),
            None => self.wrong("write a time as: 20 seconds. It can also be minutes, hours or days"),
        }
    }

    fn end(&self) -> Result<()> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            self.wrong(format!("{:?} is not understood here", self.rest))
        }
    }
}

/// Where values stand. Outside JSON, all values are text.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Json,
    Text,
    Path,
}

/// What the names in a file stand for.
#[derive(Clone, Default)]
struct Names {
    sites: HashMap<String, Site>,
    types: HashMap<String, Value>,
}

struct Parser<'n> {
    names: &'n Names,
    never: bool,
    /// Whether it is about what comes in, so a cell needs no `cell://`.
    accept: bool,
}

impl Rules {
    /// Reads the files of a cell: `common`, and one for each command. The
    /// error says what is wrong and where.
    pub fn parse(files: &[(String, String)]) -> std::result::Result<Self, String> {
        let mut rules = Rules::default();
        let mut shared = Names::default();
        let common = files.iter().filter(|(name, _)| name == COMMON);
        for (name, text) in common.chain(files.iter().filter(|(name, _)| name != COMMON)) {
            rules
                .file(name, text, &mut shared)
                .map_err(|Wrong(line, message)| format!("{name}.rules, line {line}: {message}"))?;
        }
        rules.check_places()?;
        Ok(rules)
    }

    /// Rules for the same place differ only in who may do what there.
    fn check_places(&self) -> std::result::Result<(), String> {
        for (number, accept) in self.accepts.iter().enumerate() {
            let same = |other: &&Accept| other.place == accept.place && other.is_state() == accept.is_state();
            let differs = |other: &&Accept| {
                (&other.rule.file, other.keep, &other.run, other.seconds, other.valid)
                    != (&accept.rule.file, accept.keep, &accept.run, accept.seconds, accept.valid)
            };
            if let Some(other) = self.accepts[..number].iter().filter(same).find(differs) {
                return Err(format!(
                    "{}: /{} is used in {} too. There, only the cell, the method, the content and at most can \
                     be different",
                    accept.rule.place(),
                    accept.place,
                    other.rule.place()
                ));
            }
        }
        Ok(())
    }

    fn file(&mut self, file: &str, text: &str, shared: &mut Names) -> Result<()> {
        let is_common = file == COMMON;
        let mut names = shared.clone();
        let lines = lines(text)?;
        // Names can be used before the line that explains them.
        let begins = |line: &Line, word: &str| line.text.split(' ').next() == Some(word);
        for line in lines.iter().filter(|line| begins(line, "site")) {
            let site = site(line, is_common)?;
            if names.sites.contains_key(&site.name) {
                return line.wrong(format!("there is a site {} already", site.name));
            }
            self.sites.push(site.clone());
            names.sites.insert(site.name.clone(), site);
        }
        for line in lines.iter().filter(|line| begins(line, "type")) {
            let mut words = Words::new(line);
            words.next();
            let name = words.name()?;
            let taken = [
                "above",
                "anything",
                "at",
                "below",
                "list",
                "no",
                "number",
                "optional",
                "text",
                "whole",
                "yes",
                "yes-or-no",
            ];
            if taken.contains(&name.as_str()) || names.types.contains_key(&name) {
                return line.wrong(format!("{name} means something already"));
            }
            let parser = Parser { names: &names, never: false, accept: false };
            let value = parser.value(line, &mut words, Place::Json)?;
            names.types.insert(name, value);
        }
        for line in lines.iter().filter(|line| begins(line, "reading")) {
            if !is_common {
                return line.wrong("a reading belongs in common.rules");
            }
            let reading = reading(line, &names)?;
            if self.readings.iter().any(|known| known.name == reading.name) {
                return line.wrong(format!("there is a reading {} already", reading.name));
            }
            self.readings.push(reading);
        }
        for line in &lines {
            match line.text.split(' ').next().unwrap_or_default() {
                "site" | "type" | "reading" => {}
                "never" if !is_common => {
                    return line.wrong("a never belongs in common.rules, since it goes for all commands");
                }
                "allow" if is_common => {
                    return line.wrong("an allow belongs in the file of a command, such as wget.rules");
                }
                "never" => {
                    let never = Parser { names: &names, never: true, accept: false }.rule(
                        file,
                        line,
                        &self.readings,
                    )?;
                    self.nevers.push(never);
                }
                "allow" => {
                    let allow = Parser { names: &names, never: false, accept: false }.rule(
                        file,
                        line,
                        &self.readings,
                    )?;
                    self.allows.push(allow);
                }
                "accept" => {
                    let parser = Parser { names: &names, never: false, accept: true };
                    self.accepts.push(parser.accept(file, line, is_common)?);
                }
                word => {
                    return line.wrong(format!(
                        "a line cannot begin with {word:?}. It is site, type, {}",
                        if is_common { "reading, never or accept" } else { "allow or accept" }
                    ));
                }
            }
        }
        if is_common {
            *shared = names;
        }
        Ok(())
    }
}

/// A site, and what comes after its address.
fn address<'a>(words: &Words, text: &'a str) -> Result<(Site, &'a str)> {
    let wrong = |error| Wrong(words.line, error);
    let (scheme, host, port, rest) = read_start(text).map_err(wrong)?;
    let (wildcard, host) = host.strip_prefix("*.").map_or((false, host), |host| (true, host));
    let host = read_host(host).map_err(wrong)?;
    let is_number = host.starts_with('[') || host.parse::<std::net::Ipv4Addr>().is_ok();
    if scheme == Scheme::Cell && (wildcard || is_number || host.contains('.')) {
        return words.wrong("after cell:// is the name of one cell");
    }
    if wildcard && (is_number || !host.contains('.')) {
        return words.wrong("*. goes before a name with a dot, as in *.example.com");
    }
    // Whoever writes one of these means it.
    let local = scheme != Scheme::Cell && (is_number || host == "localhost");
    Ok((Site { name: String::new(), scheme, host, wildcard, port, local, login: None }, rest))
}

impl Site {
    /// Reads the start of an address, without a path.
    pub fn parse(text: &str) -> std::result::Result<Self, String> {
        let words = Words { line: 0, rest: text };
        let (site, rest) = address(&words, text).map_err(|Wrong(_, message)| message)?;
        if rest.is_empty() { Ok(site) } else { Err(START.to_string()) }
    }
}

const START: &str = "a site is only the start of an address, without a path";

fn site(line: &Line, is_common: bool) -> Result<Site> {
    let mut words = Words::new(line);
    words.next();
    let name = words.name()?;
    let (mut site, rest) = address(&words, words.peek())?;
    if !rest.is_empty() {
        return line.wrong(START);
    }
    words.next();
    words.end()?;
    site.name = name;
    if site.scheme == Scheme::Cell {
        line.alone()?;
    }
    for below in &line.below {
        below.alone()?;
        let mut words = Words::new(below);
        match words.next() {
            "local" => site.local = true,
            "login" if !is_common => return below.wrong("a site with a login belongs in common.rules"),
            "login" if site.wildcard => return below.wrong("a login is for one host, not for all below it"),
            "login" if site.login.is_none() => site.login = Some(words.name()?),
            word => {
                return below
                    .wrong(format!("{word:?} is not understood here. A site can have local and login"));
            }
        }
        words.end()?;
    }
    if site.login.is_some() && site.scheme == Scheme::Http && !site.local {
        return line
            .wrong("with http, others can read the login. Use https, or `local` if the network is yours");
    }
    Ok(site)
}

fn reading(line: &Line, names: &Names) -> Result<Reading> {
    let mut words = Words::new(line);
    words.next();
    let name = words.name()?;
    let parser = Parser { names, never: false, accept: false };
    let value = parser.simple(&mut words, Place::Json)?;
    if !matches!(value, Value::Number(_) | Value::Choice(_) | Value::Bool(_)) {
        return line.wrong("a reading is a number, a choice or yes-or-no");
    }
    let (mut url, mut field, mut seconds) = (None, None, None);
    for below in &line.below {
        below.alone()?;
        let mut words = Words::new(below);
        if words.takes("GET") {
            let (site, path) = parser.target(&mut words)?;
            let host = if site.wildcard { None } else { Some(&site.host) };
            let Some(host) = host.filter(|_| url.is_none()) else {
                return below.wrong("a reading has one address, on one host");
            };
            let start = crate::request::write_start(site.scheme, host, site.port);
            url = Some(Url::parse(&format!("{start}{path}")).map_err(|error| Wrong(below.number, error))?);
        } else if words.takes("at most") {
            seconds = Some(words.count(24 * 3600)? as u64);
            if !(words.takes("seconds old") || words.takes("second old")) {
                return below.wrong("write it as: at most 2 seconds old");
            }
        } else if let Some(path) = words.peek().strip_prefix("body.") {
            field = Some(path.split('.').map(str::to_string).collect());
            words.next();
        } else {
            return below
                .wrong("a reading has a GET, a field such as body.vibration, and at most N seconds old");
        }
        words.end()?;
    }
    match (url, field, seconds) {
        (Some(url), Some(field), Some(seconds)) => {
            Ok(Reading { name, line: line.number, value, url, field, seconds })
        }
        _ => line.wrong("a reading needs a GET, a field such as body.vibration, and at most N seconds old"),
    }
}

impl Parser<'_> {
    /// A site and a path, or a whole address.
    fn target<'a>(&self, words: &mut Words<'a>) -> Result<(Site, &'a str)> {
        let first = words.next();
        let (site, path) = if first.contains("://") {
            address(words, first)?
        } else if self.accept && !first.starts_with('/') {
            (address(words, &format!("cell://{first}"))?.0, words.next())
        } else {
            let Some(site) = self.names.sites.get(first) else {
                return words.wrong(format!(
                    "there is no site {first:?}. Write an address, or explain it with: site"
                ));
            };
            (site.clone(), words.next())
        };
        if !path.starts_with('/') {
            return words.wrong("the path is missing. It begins with /, and /* is everything");
        }
        Ok((site, path))
    }

    fn rule(&self, file: &str, line: &Line, readings: &[Reading]) -> Result<Rule> {
        let mut words = Words::new(line);
        words.next();
        let mut methods = Vec::new();
        if !(self.never && words.takes("any")) {
            loop {
                let method = words.next();
                if method.is_empty() || !method.bytes().all(|byte| byte.is_ascii_uppercase()) {
                    let any = if self.never { ", or any" } else { "" };
                    return words.wrong(format!("a method is missing, such as GET{any}"));
                }
                methods.push(method.to_string());
                if !words.takes("or") {
                    break;
                }
            }
        }
        let (site, path) = self.target(&mut words)?;
        words.end()?;
        let mut rule = Rule {
            file: file.to_string(),
            line: line.number,
            methods,
            site,
            path: self.path(&words, path)?,
            limit: None,
            when: Vec::new(),
            query: Fields::These(Vec::new()),
            headers: Vec::new(),
            content_types: Vec::new(),
            body: BodyRule::Empty,
            reply: None,
        };
        let is_cell = rule.site.scheme == Scheme::Cell;
        if self.accept && !is_cell {
            return line.wrong("only other cells can ask for something here");
        }
        let mut seen: Vec<String> = Vec::new();
        for below in &line.below {
            let mut words = Words::new(below);
            let first = words.peek().to_string();
            if first != "when" {
                if seen.contains(&first) {
                    return below.wrong(format!("{first} is there twice"));
                }
                seen.push(first.clone());
            }
            match first.as_str() {
                "at" => self.limit(below, &mut words, &mut rule)?,
                "when" => self.when(below, &mut words, &mut rule, readings)?,
                "query" | "header" if is_cell => {
                    return below.wrong("between cells there is only a body and a reply");
                }
                "reply" if !is_cell || self.never => {
                    return below.wrong("a reply is only in an allow for another cell, and in an accept");
                }
                "reply" => {
                    words.next();
                    rule.reply = Some(self.value(below, &mut words, Place::Json)?);
                }
                "query" => {
                    words.next();
                    rule.query = if words.takes("anything") {
                        below.alone()?;
                        Fields::Anything
                    } else {
                        Fields::These(self.fields(below, Place::Text)?)
                    };
                    words.end()?;
                }
                "header" => {
                    words.next();
                    words.end()?;
                    self.headers(below, &mut rule)?;
                }
                "body" => {
                    words.next();
                    rule.body = self.body(below, &mut words)?;
                }
                _ => {
                    let name = words.name()?;
                    let part = rule.path.iter_mut().find_map(|segment| match segment {
                        Segment::Any { name: known, value } if *known == name => Some(value),
                        _ => None,
                    });
                    let Some(part) = part else {
                        return below.wrong(format!(
                            "{name:?} is not understood here. It is query, header, body, reply, when, at most, or a part \
                             of the path in {{ }}"
                        ));
                    };
                    *part = self.simple(&mut words, Place::Path)?;
                    words.end()?;
                    below.alone()?;
                }
            }
        }
        if !self.never {
            for segment in &rule.path {
                if let Segment::Any { name, .. } = segment
                    && !seen.contains(name)
                {
                    return line
                        .wrong(format!("say below what {{{name}}} may be, such as: {name} text up to 50"));
                }
            }
            if is_cell {
                let add = |fields: &mut Vec<Field>, name: &str, value| {
                    fields.push(Field { name: name.to_string(), optional: true, value });
                };
                if rule.methods == ["GET"] {
                    if let Fields::These(fields) = &mut rule.query {
                        add(fields, "follow", Value::Choice(vec![String::new()]));
                    }
                } else {
                    add(&mut rule.headers, NUMBER, Value::Text { longest: Some(100), pattern: None });
                }
            }
            if !rule.headers.iter().any(|field| field.name == "accept") {
                // Harmless, and most programs send it.
                let value = Value::Text { longest: Some(200), pattern: None };
                rule.headers.push(Field { name: "accept".to_string(), optional: true, value });
            }
        }
        if is_cell && matches!(rule.body, BodyRule::Form(_) | BodyRule::Plain(_)) {
            return line.wrong("between cells, a body is JSON");
        }
        let fits = match &rule.body {
            BodyRule::Json(_) => rule.content_types.iter().all(|kind| is_json(kind)),
            _ => rule.content_types.is_empty(),
        };
        if !fits {
            return line.wrong("the content type does not fit the body. A form and plain text have only one");
        }
        if !self.never
            && !matches!(rule.body, BodyRule::Empty)
            && rule.methods.iter().any(|method| matches!(method.as_str(), "GET" | "HEAD"))
        {
            return line.wrong("GET and HEAD have no body");
        }
        Ok(rule)
    }

    /// What other cells may ask, and what becomes of it.
    fn accept(&self, file: &str, line: &Line, is_common: bool) -> Result<Accept> {
        let mut about = line.clone();
        let own = |line: &Line| {
            matches!(line.text.split(' ').next(), Some("answer" | "keep" | "run" | "valid" | "with"))
        };
        about.below.retain(|line| !own(line));
        let rule = self.rule(file, &about, &[])?;
        let place = match rule.path.as_slice() {
            [Segment::Exactly(name)] if is_token(name) => name.clone(),
            _ => return line.wrong("after the cell is one name, such as /setpoint"),
        };
        let is_get = rule.methods.iter().any(|method| method == "GET");
        if is_get && rule.methods.len() > 1 {
            return line.wrong("write a rule of its own for GET");
        }
        let (mut keep, mut run, mut with, mut seconds, mut valid) = (None, None, None, None, None);
        for below in line.below.iter().filter(|line| own(line)) {
            below.alone()?;
            let mut words = Words::new(below);
            let is_new = match words.next() {
                "answer" if words.takes("within") => seconds.replace(words.time(LONGEST_ANSWER)?).is_none(),
                "valid" if words.takes("for") => valid.replace(words.time(LONGEST_VALID)?).is_none(),
                "keep" if words.takes("latest") => keep.replace(Keep::Latest).is_none(),
                "keep" => {
                    let count = words.count(MAX_COUNT)?;
                    if count == 0 {
                        return below.wrong("write it as: keep latest, or: keep 20");
                    }
                    keep.replace(Keep::Queue(count)).is_none()
                }
                "run" if !words.rest.is_empty() => {
                    run.replace(std::mem::take(&mut words.rest).to_string()).is_none()
                }
                "with" => {
                    let mut names = vec![words.name()?];
                    while words.takes("and") {
                        names.push(words.name()?);
                    }
                    with.replace(names).is_none()
                }
                _ => {
                    return below.wrong(
                        "write it as: run COMMAND, with PROGRAM, keep latest, keep 20, valid for 60 seconds or \
                         answer within 20 seconds",
                    );
                }
            };
            words.end()?;
            if !is_new {
                return below.wrong("this is there twice");
            }
        }
        if with.is_some() && run.is_none() {
            return line.wrong("with says which programs in a run may send requests, but there is no run");
        }
        let run = run.map(|line| Run { line, with: with.unwrap_or_default() });
        // A program only gets what its own rules speak of.
        if run.is_some() != is_common {
            return line.wrong(if is_common {
                "without a run, this belongs in the file of the program that it is for"
            } else {
                "a run is not for one program, so this belongs in common.rules"
            });
        }
        let (keep, is_kept) = (keep.unwrap_or(Keep::Nothing), keep.is_some());
        if is_get && is_kept {
            return line.wrong("nothing is kept of a GET");
        }
        if is_kept && (seconds.is_some() && run.is_none() || rule.reply.is_some()) {
            return line
                .wrong("what is kept is answered when it is in, so there is no reply and no time for it");
        }
        if matches!(keep, Keep::Queue(_)) && valid.is_none() {
            return line.wrong(
                "old messages can be dangerous. Say how long they count, such as: valid for 60 seconds",
            );
        }
        let is_state = is_get && run.is_none();
        if is_state && (seconds.is_some() || rule.reply.is_none()) {
            return line.wrong("a GET without a run needs a reply, and is answered at once");
        }
        if !is_state && !is_kept && valid.is_some() {
            return line.wrong("this is not kept, so it cannot become too old. Did you mean: answer within?");
        }
        Ok(Accept { rule, place, keep, run, seconds: seconds.unwrap_or(USUAL_ANSWER), valid })
    }

    fn path(&self, words: &Words, text: &str) -> Result<Vec<Segment>> {
        let parts: Vec<&str> = text.split('/').skip(1).collect();
        let mut path: Vec<Segment> = Vec::new();
        for (number, part) in parts.iter().enumerate() {
            let is_last = number + 1 == parts.len();
            path.push(if let Some(name) = part.strip_prefix('{').and_then(|part| part.strip_suffix('}')) {
                if !is_token(name) || WORDS.contains(&name) {
                    return words.wrong(format!("{{{name}}} needs another name"));
                }
                if path
                    .iter()
                    .any(|segment| matches!(segment, Segment::Any { name: known, .. } if known == name))
                {
                    return words.wrong(format!("{{{name}}} is there twice"));
                }
                Segment::Any { name: name.to_string(), value: Value::Anything }
            } else if *part == "*" && is_last {
                Segment::Rest
            } else if part.contains(['*', '{', '}']) {
                return words.wrong("in a path, * is only the last part, and { } goes around a whole part");
            } else if part.contains(['?', '#']) {
                return words.wrong("the part after ? goes on lines of its own, below: query");
            } else if is_segment(part) || part.is_empty() && is_last {
                Segment::Exactly(part.to_string())
            } else {
                return words.wrong(format!("the path has an unclear part, {part:?}"));
            });
        }
        Ok(path)
    }

    fn limit(&self, line: &Line, words: &mut Words, rule: &mut Rule) -> Result<()> {
        line.alone()?;
        if self.never || !words.takes("at most") {
            return line.wrong("only an allow can have a limit, such as: at most 100 per hour");
        }
        let count = words.count(MAX_COUNT)?;
        words.takes("times");
        let per = words.takes("per");
        let Some(seconds) = unit(words.next()).filter(|_| per && count > 0) else {
            return line.wrong("write it as: at most 100 per hour. It can also be second, minute or day");
        };
        rule.limit = Some(Limit { count, seconds });
        words.end()
    }

    fn when(&self, line: &Line, words: &mut Words, rule: &mut Rule, readings: &[Reading]) -> Result<()> {
        line.alone()?;
        words.next();
        loop {
            let name = words.name()?;
            let Some(reading) = readings.iter().find(|reading| reading.name == name) else {
                return line.wrong(format!("there is no reading {name:?} in common.rules"));
            };
            let sign = words.next();
            let value = if let Value::Number(_) = reading.value {
                let number = words.number()?;
                let (low, high) = match sign {
                    "<" => (None, Some((number, false))),
                    "<=" => (None, Some((number, true))),
                    ">" => (Some((number, false)), None),
                    ">=" => (Some((number, true)), None),
                    "=" => (Some((number, true)), Some((number, true))),
                    _ => {
                        return line
                            .wrong(format!("write it as: when {name} < 7. It can be <, <=, >, >= or ="));
                    }
                };
                Value::Number(Range { whole: false, low, high })
            } else if sign == "=" {
                let value = self.simple(words, Place::Json)?;
                match (&reading.value, &value) {
                    (Value::Choice(known), Value::Choice(given))
                        if given.iter().all(|text| known.contains(text)) => {}
                    (Value::Bool(_), Value::Bool(Some(_))) => {}
                    _ => return line.wrong(format!("{name} is {}", reading.value)),
                }
                value
            } else {
                return line.wrong(format!("write it as: when {name} = ..."));
            };
            rule.when.push(Condition { reading: name, value });
            if !words.takes("and") {
                return words.end();
            }
        }
    }

    fn headers(&self, line: &Line, rule: &mut Rule) -> Result<()> {
        for (mut field, below) in self.fields(line, Place::Text)?.into_iter().zip(&line.below) {
            field.name = field.name.to_ascii_lowercase();
            if is_reserved(&field.name) || !is_token(&field.name) {
                return below.wrong(format!("programs cannot set the header {}", field.name));
            }
            if field.name == "content-type" {
                rule.content_types = match field.value {
                    Value::Choice(kinds) if !self.never && !field.optional => kinds,
                    _ => return below.wrong("a content type is a text in quotes, and only in an allow"),
                };
            } else if rule.headers.iter().any(|known| known.name == field.name) {
                return below.wrong(format!("{} is there twice", field.name));
            } else {
                rule.headers.push(field);
            }
        }
        Ok(())
    }

    fn body(&self, line: &Line, words: &mut Words) -> Result<BodyRule> {
        if words.takes("form") {
            words.end()?;
            return Ok(BodyRule::Form(self.fields(line, Place::Text)?));
        }
        if words.takes("plain") {
            let value = self.simple(words, Place::Text)?;
            words.end()?;
            line.alone()?;
            return Ok(BodyRule::Plain(value));
        }
        Ok(BodyRule::Json(self.value(line, words, Place::Json)?))
    }

    fn fields(&self, line: &Line, place: Place) -> Result<Vec<Field>> {
        if line.below.is_empty() {
            return line.wrong("the lines that say what may be in it are missing");
        }
        let mut fields: Vec<Field> = Vec::new();
        for below in &line.below {
            let mut words = Words::new(below);
            let name = words.name()?;
            if fields.iter().any(|field| field.name == name) {
                return below.wrong(format!("{name} is there twice"));
            }
            let optional = words.takes("optional");
            if optional && self.never {
                return below
                    .wrong("in a never, nothing is optional: it is about requests that have all of this");
            }
            let value = self.value(below, &mut words, place)?;
            fields.push(Field { name, optional, value });
        }
        Ok(fields)
    }

    /// A value that can go on in the lines below.
    fn value(&self, line: &Line, words: &mut Words, place: Place) -> Result<Value> {
        if words.rest.is_empty() {
            if place != Place::Json {
                return line.wrong("say what it may be, such as: text up to 50");
            }
            return Ok(Value::Fields(self.fields(line, place)?));
        }
        let mut ahead = Words { line: words.line, rest: words.rest };
        if place == Place::Json && ahead.takes("list") {
            let longest = self.longest(&mut ahead)?;
            if ahead.rest.is_empty() {
                let item = Box::new(Value::Fields(self.fields(line, place)?));
                words.rest = ahead.rest;
                return Ok(Value::List { longest, item });
            }
        }
        let value = self.simple(words, place)?;
        words.end()?;
        line.alone()?;
        Ok(value)
    }

    /// The most a list may have. A `never` is about any list.
    fn longest(&self, words: &mut Words) -> Result<usize> {
        match (words.takes("up to"), self.never) {
            (true, false) => words.count(MAX_LIST),
            (false, true) => Ok(usize::MAX),
            (false, false) => words.wrong("say how long the list may be, such as: list up to 10 of text"),
            (true, true) => words.wrong("in a never, a list has no length"),
        }
    }

    /// A value in one line.
    fn simple(&self, words: &mut Words, place: Place) -> Result<Value> {
        let value = match words.peek() {
            text if text.starts_with('"') => {
                let mut choices = vec![words.quoted()?];
                while words.takes("or") {
                    choices.push(words.quoted()?);
                }
                if place == Place::Path && !choices.iter().all(|text| is_segment(text)) {
                    return words.wrong("that cannot be one part of a path");
                }
                Value::Choice(choices)
            }
            "number" | "whole" | "above" | "below" | "at" => Value::Number(self.range(words)?),
            "text" => {
                words.next();
                let longest = if words.takes("up to") { Some(words.count(usize::MAX)?) } else { None };
                words.takes("characters");
                let pattern = if words.takes("like") {
                    let text = std::mem::take(&mut words.rest);
                    Some(Pattern::new(text).map(Arc::new).map_err(|error| Wrong(words.line, error))?)
                } else {
                    None
                };
                if let Some(pattern) = &pattern
                    && let Common::Nothing = common(&[pattern], longest.unwrap_or(usize::MAX))
                {
                    return words.wrong("no text is like that and so short");
                }
                Value::Text { longest, pattern }
            }
            "yes-or-no" | "yes" | "no" => {
                let value = match words.next() {
                    "yes" => Some(true),
                    "no" => Some(false),
                    _ => None,
                };
                Value::Bool(value)
            }
            "anything" => {
                words.next();
                Value::Anything
            }
            "list" if place == Place::Json => {
                words.next();
                let longest = self.longest(words)?;
                if !words.takes("of") {
                    return words.wrong("say what is in the list, such as: list up to 10 of text");
                }
                Value::List { longest, item: Box::new(self.simple(words, place)?) }
            }
            "list" => return words.wrong("only JSON has lists"),
            "" => return words.wrong("say what it may be, such as: number 0 to 80"),
            word => match self.names.types.get(word) {
                Some(value)
                    if place == Place::Json || !matches!(value, Value::List { .. } | Value::Fields(_)) =>
                {
                    words.next();
                    value.clone()
                }
                Some(_) => return words.wrong(format!("{word} can only be used in JSON")),
                None => {
                    return words.wrong(format!(
                        "{word:?} is not a kind of value. It can be number, text, a text in quotes, yes-or-no, \
                         list, anything, or the name of a type"
                    ));
                }
            },
        };
        Ok(value)
    }

    fn range(&self, words: &mut Words) -> Result<Range> {
        let mut range = Range { whole: words.takes("whole"), ..Range::default() };
        let named = words.takes("number");
        if range.whole && !named {
            return words.wrong("write it as: whole number 1 to 5");
        }
        if words.rest.is_empty() {
            return Ok(range);
        }
        if Number::parse_plain(words.peek()).is_some() {
            let low = words.number()?;
            if !words.takes("to") {
                return words.wrong("write it as: number 0 to 80");
            }
            range.low = Some((low, true));
            range.high = Some((words.number()?, true));
        } else {
            loop {
                let (end, included) = if words.takes("above") {
                    (&mut range.low, false)
                } else if words.takes("at least") {
                    (&mut range.low, true)
                } else if words.takes("below") {
                    (&mut range.high, false)
                } else if words.takes("at most") {
                    (&mut range.high, true)
                } else {
                    return words.wrong("a number is 0 to 80, above 0, at least 0, below 80 or at most 80");
                };
                if end.is_some() {
                    return words.wrong("a number has at most one lower and one upper end");
                }
                *end = Some((words.number()?, included));
                if !words.takes("and") {
                    break;
                }
            }
        }
        if range.is_empty() {
            return words.wrong(format!("there is no {range}"));
        }
        Ok(range)
    }
}
