//! What rules are made of.

use std::fmt;
use std::sync::Arc;

use crate::decide::fits;
use crate::json::Json;
use crate::number::Number;
use crate::pattern::Pattern;
use crate::request::{Scheme, Url, write_start};

/// The file with what all commands share. The others have the name of a
/// command.
pub const COMMON: &str = "common";

/// The header with the number of a command. Whoever sends it again with the same
/// number gets the first answer.
pub const NUMBER: &str = "idempotency-key";

#[derive(Debug, Default)]
pub struct Rules {
    pub allows: Vec<Rule>,
    pub nevers: Vec<Rule>,
    /// What other cells may ask of this one. In them, the site is the cell
    /// that asks.
    pub accepts: Vec<Accept>,
    pub sites: Vec<Site>,
    pub readings: Vec<Reading>,
}

/// An `allow`, a `never` or what an `accept` lets in.
#[derive(Debug)]
pub struct Rule {
    /// The name of the file, which is that of the command.
    pub file: String,
    pub line: usize,
    /// Empty for any method, which only a `never` has.
    pub methods: Vec<String>,
    pub site: Site,
    pub path: Vec<Segment>,
    pub limit: Option<Limit>,
    pub when: Vec<Condition>,
    pub query: Fields,
    pub headers: Vec<Field>,
    /// If empty, the usual one for the body.
    pub content_types: Vec<String>,
    pub body: BodyRule,
    /// What another cell may answer. Without this it can only say how it went.
    pub reply: Option<Value>,
}

#[derive(Debug)]
pub struct Accept {
    pub rule: Rule,
    /// The name in the address.
    pub place: String,
    pub keep: Keep,
    /// What starts when something arrives, instead of a program that waits.
    pub run: Option<Run>,
    /// How long the answer may take.
    pub seconds: u64,
    /// How long something counts after it arrived.
    pub valid: Option<u64>,
}

/// What becomes of something that arrives while nobody is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// It is refused.
    Nothing,
    /// Only the newest counts.
    Latest,
    /// They wait in order, up to so many.
    Queue(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub line: String,
    /// The commands in it that may send requests.
    pub with: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Site {
    /// Empty for an address that was written out.
    pub name: String,
    pub scheme: Scheme,
    /// Without the `*.` of a wildcard.
    pub host: String,
    /// Whether it stands for all hosts below that one.
    pub wildcard: bool,
    pub port: u16,
    /// Whether it may be a machine on a private network.
    pub local: bool,
    /// The name of the login to add.
    pub login: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Segment {
    Exactly(String),
    Any {
        name: String,
        value: Value,
    },
    /// One or more parts, whatever they are.
    Rest,
}

#[derive(Debug, Clone)]
pub struct Limit {
    pub count: usize,
    pub seconds: u64,
}

#[derive(Debug)]
pub struct Reading {
    pub name: String,
    pub line: usize,
    pub value: Value,
    pub url: Url,
    /// The way to the value in the answer.
    pub field: Vec<String>,
    pub seconds: u64,
}

#[derive(Debug)]
pub struct Condition {
    pub reading: String,
    pub value: Value,
}

#[derive(Debug)]
pub enum Fields {
    Anything,
    These(Vec<Field>),
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub optional: bool,
    pub value: Value,
}

#[derive(Debug)]
pub enum BodyRule {
    /// For an `allow` that there is none, for a `never` that it does not matter.
    Empty,
    Json(Value),
    Form(Vec<Field>),
    Plain(Value),
}

#[derive(Clone, Debug)]
pub enum Value {
    Anything,
    Number(Range),
    Choice(Vec<String>),
    Text {
        longest: Option<usize>,
        pattern: Option<Arc<Pattern>>,
    },
    /// Both, or only this one.
    Bool(Option<bool>),
    List {
        longest: usize,
        item: Box<Value>,
    },
    Fields(Vec<Field>),
}

/// The ends of a range, and whether they belong to it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Range {
    pub whole: bool,
    pub low: Option<(Number, bool)>,
    pub high: Option<(Number, bool)>,
}

impl Range {
    pub fn holds(&self, number: Number) -> bool {
        (!self.whole || number.is_whole())
            && self.low.is_none_or(|(low, included)| number > low || included && number == low)
            && self.high.is_none_or(|(high, included)| number < high || included && number == high)
    }

    pub fn meet(&self, other: &Range) -> Range {
        let tighter = |a: Option<(Number, bool)>, b: Option<(Number, bool)>, low: bool| match (a, b) {
            (Some(a), Some(b)) if a.0 == b.0 => Some((a.0, a.1 && b.1)),
            (Some(a), Some(b)) => Some(if (a.0 > b.0) == low { a } else { b }),
            (a, b) => a.or(b),
        };
        Range {
            whole: self.whole || other.whole,
            low: tighter(self.low, other.low, true),
            high: tighter(self.high, other.high, false),
        }
    }

    pub fn is_empty(&self) -> bool {
        match (self.lowest_whole(), self.low, self.high) {
            (Some(lowest), ..) if self.whole => self.high.is_some() && !self.holds(lowest),
            (_, Some(low), Some(high)) => low.0 > high.0 || low.0 == high.0 && !(low.1 && high.1),
            _ => false,
        }
    }

    fn lowest_whole(&self) -> Option<Number> {
        self.low.map(|(low, included)| if included { low.round_up() } else { low.next_whole() })
    }

    /// A number in it that is easy to read.
    pub fn example(&self) -> Option<Number> {
        let fits = |number: Number| self.holds(number);
        let candidates = [
            self.lowest_whole(),
            self.low.map(|(low, _)| low),
            self.high
                .map(|(high, included)| if included { high.round_down() } else { high.previous_whole() }),
            self.high.map(|(high, _)| high),
            self.low.and_then(|(low, _)| low.just_above(fits)),
            self.high.and_then(|(high, _)| high.just_below(fits)),
            Some(Number::from(0)),
        ];
        candidates.into_iter().flatten().find(|number| fits(*number))
    }
}

impl Value {
    /// Whether it can be written in one line.
    pub fn is_simple(&self) -> bool {
        match self {
            Value::Fields(_) => false,
            Value::List { item, .. } => item.is_simple(),
            _ => true,
        }
    }
}

impl Site {
    /// How its addresses begin, in its only form.
    pub fn start(&self) -> String {
        write_start(
            self.scheme,
            &format!("{}{}", if self.wildcard { "*." } else { "" }, self.host),
            self.port,
        )
    }

    pub fn covers(&self, url: &Url) -> bool {
        self.scheme == url.scheme && self.port == url.port && self.covers_host(&url.host)
    }

    pub fn covers_host(&self, host: &str) -> bool {
        match host.strip_suffix(&self.host) {
            Some("") => !self.wildcard,
            Some(before) => self.wildcard && before.ends_with('.'),
            None => false,
        }
    }
}

impl Rule {
    /// The address, as in the rule but with the site written out.
    pub fn target(&self) -> String {
        let methods = if self.methods.is_empty() { "any".to_string() } else { self.methods.join(" or ") };
        let path: String = self.path.iter().map(|segment| format!("/{segment}")).collect();
        format!("{methods} {}{path}", self.site.start())
    }

    /// Whether a reply is one that the rule speaks of. The error is the reason.
    pub fn fits_reply(&self, reply: &Json) -> Result<(), String> {
        match &self.reply {
            Some(value) => fits(value, reply, "reply"),
            None => Err("the rule says nothing of a reply".to_string()),
        }
    }

    /// The name under which its uses are counted. Another limit or address
    /// starts from zero.
    pub fn key(&self) -> String {
        let limit = self.limit.as_ref().map(Limit::to_string).unwrap_or_default();
        format!("{} {} {limit}", self.file, self.target())
    }

    /// Where it is, for a message.
    pub fn place(&self) -> String {
        format!("{}.rules, line {}", self.file, self.line)
    }
}

impl Accept {
    /// Whether something further may be sent because of it. A command without
    /// `with` can send nothing, and a state is only read.
    pub fn leads_on(&self) -> bool {
        self.run.as_ref().map_or(!self.is_state(), |run| !run.with.is_empty())
    }

    /// Whether it only gives what a program in this cell said before.
    pub fn is_state(&self) -> bool {
        self.rule.methods == ["GET"] && self.run.is_none()
    }
}

impl fmt::Display for Segment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Segment::Exactly(text) => f.write_str(text),
            Segment::Any { name, .. } => write!(f, "{{{name}}}"),
            Segment::Rest => f.write_str("*"),
        }
    }
}

const UNITS: [(&str, u64); 4] = [("second", 1), ("minute", 60), ("hour", 3600), ("day", 24 * 3600)];

/// A time in the words of the rules.
pub fn written_time(seconds: u64) -> String {
    let (name, unit) =
        UNITS.iter().rev().find(|(_, unit)| seconds.is_multiple_of(*unit)).unwrap_or(&UNITS[0]);
    let count = seconds / unit;
    format!("{count} {name}{}", if count == 1 { "" } else { "s" })
}

pub fn unit(word: &str) -> Option<u64> {
    UNITS.iter().find(|(name, _)| *name == word).map(|(_, seconds)| *seconds)
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unit = UNITS.iter().find(|(_, seconds)| *seconds == self.seconds).map_or("", |(name, _)| name);
        write!(f, "at most {} per {unit}", self.count)
    }
}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.whole { "whole number" } else { "number" })?;
        if let (Some((low, true)), Some((high, true))) = (self.low, self.high) {
            return write!(f, " {low} to {high}");
        }
        if let Some((low, included)) = self.low {
            write!(f, " {} {low}", if included { "at least" } else { "above" })?;
        }
        if let Some((high, included)) = self.high {
            let and = if self.low.is_some() { " and" } else { "" };
            write!(f, "{and} {} {high}", if included { "at most" } else { "below" })?;
        }
        Ok(())
    }
}

/// In the words of the language.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Anything => f.write_str("anything"),
            Value::Number(range) => write!(f, "{range}"),
            Value::Choice(choices) => {
                let quoted: Vec<String> =
                    choices.iter().map(|text| Json::Text(text.clone()).to_string()).collect();
                f.write_str(&quoted.join(" or "))
            }
            Value::Text { longest, pattern } => {
                f.write_str("text")?;
                if let Some(longest) = longest {
                    write!(f, " up to {longest}")?;
                }
                pattern.iter().try_for_each(|pattern| write!(f, " like {}", pattern.text))
            }
            Value::Bool(None) => f.write_str("yes-or-no"),
            Value::Bool(Some(value)) => f.write_str(if *value { "yes" } else { "no" }),
            Value::List { longest, item } if item.is_simple() => write!(f, "list up to {longest} of {item}"),
            Value::List { longest, .. } => write!(f, "list up to {longest}"),
            Value::Fields(_) => f.write_str("fields"),
        }
    }
}

/// Several connections to a cell are decided at the same time.
const _: () = {
    const fn is_shared<T: Send + Sync>() {}
    is_shared::<Rules>();
};
