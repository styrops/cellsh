//! The syntax tree of a Bash script.

use std::cell::OnceCell;
use std::rc::Rc;

pub type Word = Vec<Part>;
pub type List = Vec<Item>;

#[derive(Debug, Clone)]
pub struct Item {
    pub chain: Chain,
    pub background: bool,
}

/// Pipelines joined by `&&` and `||`.
#[derive(Debug, Clone)]
pub struct Chain {
    pub first: Pipeline,
    pub rest: Vec<(Join, Pipeline)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    And,
    Or,
}

#[derive(Debug, Clone)]
pub struct Pipeline {
    /// `time`
    pub timed: bool,
    pub negate: bool,
    pub stages: Vec<Stage>,
}

#[derive(Debug, Clone)]
pub struct Stage {
    pub command: Command,
    /// `|&`: standard error goes into the pipe too.
    pub pipe_errors: bool,
}

#[derive(Debug, Clone)]
pub struct Command {
    pub line: usize,
    pub kind: Kind,
    pub redirects: Vec<Redirect>,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Simple { assignments: Vec<Assignment>, args: Vec<Arg> },
    Subshell(List),
    Group(List),
    If { branches: Vec<(List, List)>, otherwise: Option<List> },
    For { name: String, words: Option<Vec<Word>>, body: List },
    ForArith { init: Word, condition: Word, step: Word, body: List },
    Select { name: String, words: Option<Vec<Word>>, body: List },
    While { until: bool, condition: List, body: List },
    Case { word: Word, arms: Vec<Arm> },
    Function(Rc<Function>),
    Arith(Word),
    Condition(Condition),
}

#[derive(Debug)]
pub struct Function {
    pub name: String,
    pub body: Command,
    pub source: String,
}

#[derive(Debug, Clone)]
pub enum Arg {
    Word(Word),
    /// `name=value` after a command such as `declare` or `export`.
    Assignment(Assignment),
}

#[derive(Debug, Clone)]
pub struct Assignment {
    pub name: String,
    pub index: Option<Word>,
    pub append: bool,
    pub value: AssignedValue,
}

#[derive(Debug, Clone)]
pub enum AssignedValue {
    Scalar(Word),
    Array(Vec<Element>),
}

#[derive(Debug, Clone)]
pub struct Element {
    pub index: Option<Word>,
    pub append: bool,
    pub value: Word,
}

#[derive(Debug, Clone)]
pub struct Arm {
    pub patterns: Vec<Word>,
    pub body: List,
    pub end: ArmEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmEnd {
    /// `;;`
    Stop,
    /// `;&`
    FallThrough,
    /// `;;&`
    TestNext,
}

#[derive(Debug, Clone)]
pub enum Condition {
    Not(Box<Condition>),
    And(Box<Condition>, Box<Condition>),
    Or(Box<Condition>, Box<Condition>),
    Word(Word),
    Unary(String, Word),
    Binary(String, Word, Word),
}

#[derive(Debug, Clone)]
pub struct Redirect {
    pub fd: Option<u32>,
    /// `{name}>file` picks a free number and stores it in `name`.
    pub variable: Option<String>,
    pub kind: RedirectKind,
}

#[derive(Debug, Clone)]
pub enum RedirectKind {
    Read(Word),
    Write { target: Word, force: bool },
    Append(Word),
    ReadWrite(Word),
    CopyInput(Word),
    CopyOutput(Word),
    Both { target: Word, append: bool },
    HereDocument(Rc<OnceCell<Word>>),
    HereString(Word),
}

#[derive(Debug, Clone)]
pub enum Part {
    /// Unquoted text.
    Literal(String),
    /// Text from single quotes or behind a backslash.
    Quoted(String),
    DoubleQuoted(Vec<Part>),
    Parameter(Box<Parameter>),
    Command(List),
    Arith(Word),
    /// `<(...)` when `input`, otherwise `>(...)`.
    Process {
        input: bool,
        list: List,
    },
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: String,
    pub index: Option<Index>,
    /// `${!name}`
    pub indirect: bool,
    pub operation: Operation,
}

#[derive(Debug, Clone)]
pub enum Index {
    /// `[@]`
    At,
    /// `[*]`
    Star,
    Of(Word),
}

#[derive(Debug, Clone)]
pub enum Operation {
    None,
    Length,
    /// `-`, `=`, `?` or `+`; with `colon` an empty value counts as unset.
    Default {
        kind: char,
        colon: bool,
        word: Word,
    },
    Substring {
        offset: Word,
        length: Option<Word>,
    },
    RemovePrefix {
        longest: bool,
        pattern: Word,
    },
    RemoveSuffix {
        longest: bool,
        pattern: Word,
    },
    Replace {
        mode: ReplaceMode,
        pattern: Word,
        replacement: Word,
    },
    Case {
        upper: bool,
        all: bool,
        pattern: Option<Word>,
    },
    Transform(char),
    /// `${!name[@]}`
    Keys,
    /// Not a form Bash knows. Only an error if it is reached.
    Unknown,
    /// `${!prefix@}`
    Names {
        star: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceMode {
    First,
    All,
    Prefix,
    Suffix,
}
