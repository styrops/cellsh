//! Commands that are part of the shell, because they change the shell itself
//! or answer questions about it. `echo` is not among them, it is a program.

use std::collections::BTreeMap;

use crate::ast::{AssignedValue, Assignment};
use crate::exec::{Flow, Given, Shell, Status, compare};
use crate::files::{Found, absolute};
use crate::parser::is_name;
use crate::text::quote;
use crate::variables::{Key, Place, Scope, Value, Variable};

pub const BUILTINS: &[&str] = &[
    ".",
    ":",
    "[",
    "break",
    "builtin",
    "caller",
    "cd",
    "command",
    "continue",
    "declare",
    "detach",
    "dirs",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "getopts",
    "hash",
    "jobs",
    "let",
    "local",
    "mapfile",
    "popd",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "return",
    "set",
    "shift",
    "shopt",
    "source",
    "test",
    "trap",
    "true",
    "type",
    "typeset",
    "unset",
    "wait",
];

/// Known in Bash, and refused here rather than taken for a missing program.
const UNSUPPORTED: &[&str] = &[
    "alias", "bg", "bind", "compgen", "complete", "compopt", "disown", "enable", "fc", "fg", "help",
    "history", "kill", "logout", "suspend", "times", "ulimit", "umask", "unalias",
];

pub const KEYWORDS: &[&str] = &[
    "!", "[[", "]]", "case", "do", "done", "elif", "else", "esac", "fi", "for", "function", "if", "in",
    "select", "then", "until", "while", "{", "}",
];

/// An option with its value, which is empty for most.
type Flag = (char, String);

/// Splits off options such as `-ab` or `-n 5`. In `letters`, a colon follows
/// the ones that take a value.
fn options<'a>(
    shell: &mut Shell,
    command: &str,
    args: &'a [String],
    letters: &str,
) -> Result<(Vec<Flag>, &'a [String]), i32> {
    let mut found = Vec::new();
    let mut rest = args;
    while let Some(arg) = rest.first() {
        if arg == "--" {
            return Ok((found, &rest[1..]));
        }
        let Some(flags) = arg.strip_prefix('-').filter(|flags| !flags.is_empty()) else { break };
        rest = &rest[1..];
        for (i, c) in flags.char_indices() {
            let Some(at) = letters.find(c).filter(|_| c != ':') else {
                shell.report(&format!("{command}: -{c}: not a supported option"));
                return Err(2);
            };
            if letters[at + c.len_utf8()..].starts_with(':') {
                let joined = &flags[i + c.len_utf8()..];
                let value = if !joined.is_empty() {
                    joined.to_string()
                } else if let Some(next) = rest.first() {
                    rest = &rest[1..];
                    next.clone()
                } else {
                    shell.report(&format!("{command}: -{c}: option requires an argument"));
                    return Err(2);
                };
                found.push((c, value));
                break;
            }
            found.push((c, String::new()));
        }
    }
    Ok((found, rest))
}

macro_rules! options {
    ($shell:expr, $command:expr, $args:expr, $letters:expr) => {
        match options($shell, $command, $args, $letters) {
            Ok(found) => found,
            Err(status) => return Ok(status),
        }
    };
}

fn has(options: &[Flag], letter: char) -> bool {
    options.iter().any(|(found, _)| *found == letter)
}

fn value(options: &[Flag], letter: char) -> Option<&str> {
    options.iter().rev().find(|(found, _)| *found == letter).map(|(_, value)| value.as_str())
}

impl Shell {
    /// Runs a built-in command, or returns `None` if there is none.
    pub fn builtin(&mut self, name: &str, args: &[String]) -> Option<Status> {
        Some(match name {
            ":" | "true" | "hash" | "jobs" => Ok(0),
            "false" => Ok(1),
            "." | "source" => self.source_command(args),
            "[" => match args.split_last() {
                Some((last, args)) if last == "]" => self.test_command(args),
                _ => {
                    self.report("[: missing `]'");
                    Ok(2)
                }
            },
            "test" => self.test_command(args),
            "break" | "continue" => self.leave_loop(name, args),
            "builtin" => match args {
                [] => Ok(0),
                [name, args @ ..] => match self.builtin(name, args) {
                    Some(result) => result,
                    None => {
                        self.report(&format!("builtin: {name}: not a shell builtin"));
                        Ok(1)
                    }
                },
            },
            "caller" => self.caller(args),
            "cd" => self.cd(args),
            "command" => self.command_command(args),
            "declare" | "typeset" | "local" | "export" | "readonly" => {
                let given: Vec<Given> =
                    std::iter::once(name.to_string()).chain(args.iter().cloned()).map(Given::Text).collect();
                self.declaring(name, &given)?
            }
            "detach" => {
                if self.interactive && self.host.detach() {
                    return Some(Ok(0));
                }
                self.report("detach: only a session that was started with `cellsh NAME` goes on without you");
                Ok(1)
            }
            "dirs" | "pushd" | "popd" => self.folder_stack(name, args),
            "eval" => {
                let text = args.join(" ");
                self.evaluate(&text)
            }
            "exec" => {
                let [name, rest @ ..] = args else { return Some(Ok(0)) };
                let result = match self.builtin(name, rest) {
                    Some(result) => result,
                    None => self.program(args),
                };
                result.and_then(|status| Err(Flow::Exit(status)))
            }
            "exit" | "return" => self.leave(name, args),
            "getopts" => self.getopts(args),
            "let" => self.let_command(args),
            "mapfile" | "readarray" => self.mapfile(args),
            "printf" => self.printf(args),
            "pwd" => {
                let folder = format!("{}\n", self.state.folder);
                self.print(folder.as_bytes())
            }
            "read" => self.read(args),
            "set" => self.set_command(args),
            "shift" => self.shift(args),
            "shopt" => self.shopt(args),
            "trap" => self.trap(args),
            "type" => self.type_command(args),
            "unset" => self.unset(args),
            "wait" => self.wait(args),
            _ if UNSUPPORTED.contains(&name) => {
                self.report(&format!("{name}: not supported yet"));
                Ok(2)
            }
            _ => return None,
        })
    }

    fn source_command(&mut self, args: &[String]) -> Status {
        let [name, args @ ..] = args else {
            self.report("source: filename argument required");
            return Ok(2);
        };
        let mut found = self.files.find(&absolute(&self.state.folder, name));
        if !name.contains('/')
            && let Some((_, content)) = self.find_program(name)
        {
            found = Some(Found::File(content));
        }
        let Some(Found::File(content)) = found else {
            self.report(&format!("{name}: No such file or directory"));
            return Ok(1);
        };
        let text = String::from_utf8_lossy(&content.bytes.borrow()).into_owned();
        self.source(name, &text, args.to_vec())
    }

    fn number(&mut self, command: &str, text: &str) -> Option<i64> {
        let number = text.trim().parse().ok();
        if number.is_none() {
            self.report(&format!("{command}: {text}: numeric argument required"));
        }
        number
    }

    fn leave_loop(&mut self, name: &str, args: &[String]) -> Status {
        let levels = match args.first() {
            Some(text) => match self.number(name, text) {
                Some(levels) => levels,
                None => return Err(Flow::Exit(128)),
            },
            None => 1,
        };
        if self.state.loops == 0 {
            self.report(&format!("{name}: only meaningful in a `for', `while', or `until' loop"));
            return Ok(0);
        }
        if levels < 1 {
            self.report(&format!("{name}: {levels}: loop count out of range"));
            return Err(Flow::Break(self.state.loops));
        }
        let levels = (levels as u32).min(self.state.loops);
        Err(if name == "break" { Flow::Break(levels) } else { Flow::Continue(levels) })
    }

    fn leave(&mut self, name: &str, args: &[String]) -> Status {
        let status = match args.first() {
            Some(text) => self.number(name, text).unwrap_or(2) as i32 & 0xff,
            None => self.state.status,
        };
        if name == "exit" {
            return Err(Flow::Exit(status));
        }
        if self.state.calls.is_empty() {
            self.report("return: can only `return' from a function or sourced script");
            return Ok(2);
        }
        Err(Flow::Return(status))
    }

    fn caller(&mut self, args: &[String]) -> Status {
        let level = args.first().and_then(|text| text.parse::<usize>().ok());
        let names = self.elements("FUNCNAME");
        let sources = self.elements("BASH_SOURCE");
        let lines = self.elements("BASH_LINENO");
        let at = level.unwrap_or(0);
        if level.is_none() && names.is_empty() {
            return self.print(b"0 NULL\n");
        }
        if at + 1 >= names.len() {
            return Ok(1);
        }
        let (line, source) = (&lines[at].1, &sources[at + 1].1);
        let text = match level {
            Some(_) => format!("{line} {} {source}\n", names[at + 1].1),
            None => format!("{line} {source}\n"),
        };
        self.print(text.as_bytes())
    }

    // Folders.

    fn enter(&mut self, name: &str) -> Status {
        let path = absolute(&self.state.folder, name);
        match self.files.find(&path) {
            Some(Found::Folder) => {
                let old = std::mem::replace(&mut self.state.folder, path.clone());
                self.set("OLDPWD", &old)?;
                self.set("PWD", &path)?;
                Ok(0)
            }
            Some(Found::File(_)) => {
                self.report(&format!("cd: {name}: Not a directory"));
                Ok(1)
            }
            None => {
                self.report(&format!("cd: {name}: No such file or directory"));
                Ok(1)
            }
        }
    }

    fn cd(&mut self, args: &[String]) -> Status {
        // There are no links in a cell, so -L and -P mean the same.
        let (_, args) = options!(self, "cd", args, "LP");
        match args {
            [] => match self.text("HOME") {
                Some(home) => self.enter(&home),
                None => {
                    self.report("cd: HOME not set");
                    Ok(1)
                }
            },
            [name] if name == "-" => {
                let Some(old) = self.text("OLDPWD") else {
                    self.report("cd: OLDPWD not set");
                    return Ok(1);
                };
                let status = self.enter(&old)?;
                if status == 0 {
                    self.print(format!("{old}\n").as_bytes())?;
                }
                Ok(status)
            }
            [name] => self.enter(name),
            _ => {
                self.report("cd: too many arguments");
                Ok(1)
            }
        }
    }

    fn folder_stack(&mut self, name: &str, args: &[String]) -> Status {
        match (name, args) {
            ("dirs", [flag]) if flag == "-c" => {
                self.state.folder_stack.clear();
                return Ok(0);
            }
            ("dirs", []) => {}
            ("pushd", [folder]) if !folder.starts_with(['+', '-']) => {
                let old = self.state.folder.clone();
                let status = self.enter(folder)?;
                if status != 0 {
                    return Ok(status);
                }
                self.state.folder_stack.push(old);
            }
            ("pushd" | "popd", []) => {
                let Some(target) = self.state.folder_stack.pop() else {
                    let reason = if name == "popd" { "directory stack empty" } else { "no other directory" };
                    self.report(&format!("{name}: {reason}"));
                    return Ok(1);
                };
                if name == "pushd" {
                    self.state.folder_stack.push(self.state.folder.clone());
                }
                self.enter(&target)?;
            }
            _ => {
                self.report(&format!("{name}: these arguments are not supported yet"));
                return Ok(2);
            }
        }
        let home = self.text_or_empty("HOME");
        let folders: Vec<String> = std::iter::once(&self.state.folder)
            .chain(self.state.folder_stack.iter().rev())
            .map(|folder| match folder.strip_prefix(&home) {
                Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
                    format!("~{rest}")
                }
                _ => folder.clone(),
            })
            .collect();
        self.print(format!("{}\n", folders.join(" ")).as_bytes())
    }

    // Finding commands.

    fn kind(&self, name: &str) -> Option<(&'static str, String)> {
        if KEYWORDS.contains(&name) {
            Some(("keyword", format!("{name} is a shell keyword")))
        } else if let Some(function) = self.state.functions.get(name) {
            Some(("function", format!("{name} is a function\n{}", function.source)))
        } else if BUILTINS.contains(&name) {
            Some(("builtin", format!("{name} is a shell builtin")))
        } else {
            self.find_program(name).map(|(path, _)| ("file", format!("{name} is {path}")))
        }
    }

    fn type_command(&mut self, args: &[String]) -> Status {
        let (flags, names) = options!(self, "type", args, "tpP");
        let mut status = 0;
        for name in names {
            let kind = if has(&flags, 'P') {
                self.find_program(name).map(|(path, _)| ("file", path))
            } else {
                self.kind(name)
            };
            let Some((kind, text)) = kind else {
                if flags.is_empty() {
                    self.report(&format!("type: {name}: not found"));
                }
                status = 1;
                continue;
            };
            let line = if has(&flags, 't') {
                kind.to_string()
            } else if has(&flags, 'P') {
                text
            } else if has(&flags, 'p') {
                match self.find_program(name).filter(|_| kind == "file") {
                    Some((path, _)) => path,
                    None => continue,
                }
            } else {
                text
            };
            self.print(format!("{line}\n").as_bytes())?;
        }
        Ok(status)
    }

    fn command_command(&mut self, args: &[String]) -> Status {
        let (flags, args) = options!(self, "command", args, "pvV");
        if !has(&flags, 'v') && !has(&flags, 'V') {
            return if args.is_empty() { Ok(0) } else { self.run_unnamed(args) };
        }
        let mut status = 1;
        for name in args {
            let Some((kind, text)) = self.kind(name) else {
                if has(&flags, 'V') {
                    self.report(&format!("command: {name}: not found"));
                }
                continue;
            };
            status = 0;
            let line = if has(&flags, 'V') {
                text
            } else if kind == "file" {
                self.find_program(name).map(|(path, _)| path).unwrap_or_default()
            } else {
                name.clone()
            };
            self.print(format!("{line}\n").as_bytes())?;
        }
        Ok(status)
    }

    // Variables.

    /// `declare`, `typeset`, `local`, `export` and `readonly`. The first of
    /// the given words is the command itself.
    pub fn declaring(&mut self, command: &str, given: &[Given]) -> Option<Status> {
        if !["declare", "typeset", "local", "export", "readonly"].contains(&command) {
            return None;
        }
        Some(self.declare(command, given.get(1..).unwrap_or_default()))
    }

    fn declare(&mut self, command: &str, given: &[Given]) -> Status {
        let mut on = String::new();
        let mut off = String::new();
        let mut rest = given;
        while let [Given::Text(text), others @ ..] = rest {
            let flags = match text.strip_prefix(['-', '+']) {
                Some(flags) if !flags.is_empty() => flags,
                _ => break,
            };
            rest = others;
            if flags == "-" {
                break;
            }
            if let Some(wrong) = flags.chars().find(|c| !"aAilnruxpgfF".contains(*c)) {
                self.report(&format!("{command}: -{wrong}: not a supported option"));
                return Ok(2);
            }
            // `export -n` takes the attribute away.
            let removes = command == "export" && flags.contains('n');
            if removes {
                off.push('x');
            } else if text.starts_with('-') {
                on.push_str(flags);
            } else {
                off.push_str(flags);
            }
        }
        match command {
            "export" if !off.contains('x') => on.push('x'),
            "readonly" => on.push('r'),
            _ => {}
        }

        let in_function = self.state.scopes.iter().any(|scope| scope.is_function);
        if command == "local" && !in_function {
            self.report("local: can only be used in a function");
            return Ok(1);
        }
        if on.contains(['f', 'F']) {
            return self.print_functions(&on, rest);
        }
        if on.contains('p') || rest.is_empty() {
            return self.print_variables(command, &on, rest);
        }

        let is_local = in_function && !on.contains('g') && matches!(command, "declare" | "typeset" | "local");
        // All values are worked out first: in `local a=1 b=$a`, `b` gets the
        // value `a` had before.
        let mut scalars = Vec::new();
        for given in rest {
            scalars.push(match given {
                Given::Assignment(Assignment { value: AssignedValue::Scalar(word), .. }) => {
                    Some(self.expand_assigned(word)?)
                }
                _ => None,
            });
        }
        let mut status = 0;
        for (given, scalar) in rest.iter().zip(scalars) {
            let (name, assigned) = match given {
                Given::Assignment(assignment) => (assignment.name.clone(), None),
                Given::Text(text) => match text.split_once('=') {
                    Some((name, value)) => (name.to_string(), Some(value.to_string())),
                    None => (text.clone(), None),
                },
            };
            let (name, append) = match name.strip_suffix('+') {
                Some(name) if assigned.is_some() => (name.to_string(), true),
                _ => (name, false),
            };
            let (name, index) = match name.strip_suffix(']').and_then(|name| name.split_once('[')) {
                Some((name, index)) => (name.to_string(), Some(index.to_string())),
                None => (name, None),
            };
            if !self.check_name(&name) {
                status = 1;
                continue;
            }
            let assignment = if let Given::Assignment(assignment) = given { Some(assignment) } else { None };
            let index = match assignment.and_then(|assignment| assignment.index.as_ref()) {
                Some(word) => Some(self.expand_text(word)?),
                None => index,
            };
            let scalar = scalar.or(assigned);
            let append = append || assignment.is_some_and(|assignment| assignment.append);

            if is_local
                && let Some(scope) = self.state.scopes.iter_mut().rev().find(|scope| scope.is_function)
            {
                scope.variables.entry(name.clone()).or_default();
            }
            let has_value = scalar.is_some() || assignment.is_some();
            if has_value && self.variable(&name).is_some_and(|variable| variable.readonly) {
                self.report(&format!("{name}: readonly variable"));
                status = 1;
                continue;
            }

            if on.contains('n') && command != "export" {
                let variable = self.variable_mut(&name);
                variable.reference = true;
                if let Some(target) = scalar {
                    variable.value = Some(Value::Text(target));
                }
                continue;
            }
            let name = if off.contains('n') { name } else { self.resolve(&name) };
            let variable = self.variable_mut(&name);
            if on.contains('A') && !matches!(variable.value, Some(Value::Map(_))) {
                variable.value = Some(Value::Map(BTreeMap::new()));
            } else if on.contains('a') && !matches!(variable.value, Some(Value::List(_) | Value::Map(_))) {
                let old = match variable.value.take() {
                    Some(Value::Text(text)) => BTreeMap::from([(0, text)]),
                    _ => BTreeMap::new(),
                };
                variable.value = Some(Value::List(old));
            }
            for (flags, state) in [(&on, true), (&off, false)] {
                for flag in flags.chars() {
                    match flag {
                        'i' => variable.integer = state,
                        'l' => (variable.lower, variable.upper) = (state, variable.upper && !state),
                        'u' => (variable.upper, variable.lower) = (state, variable.lower && !state),
                        'x' => variable.exported = state,
                        'n' => variable.reference = state,
                        _ => {}
                    }
                }
            }
            if let Some(text) = scalar {
                let index = match index {
                    Some(index) => Some(self.key(&name, &index)?),
                    None => None,
                };
                self.write_place(&Place { name: name.clone(), index }, &text, append)?;
            } else if let Some(assignment) = assignment {
                self.assign(assignment, false)?;
            }
            if on.contains('r') {
                self.variable_mut(&name).readonly = true;
            }
        }
        Ok(status)
    }

    fn print_functions(&mut self, flags: &str, names: &[Given]) -> Status {
        let mut wanted: Vec<String> = names
            .iter()
            .filter_map(|given| if let Given::Text(text) = given { Some(text.clone()) } else { None })
            .collect();
        let all = wanted.is_empty();
        if all {
            wanted = self.state.functions.keys().cloned().collect();
            wanted.sort();
        }
        let mut status = 0;
        for name in wanted {
            let Some(function) = self.state.functions.get(&name) else {
                status = 1;
                continue;
            };
            let line = match (flags.contains('F'), all) {
                (true, true) => format!("declare -f {name}\n"),
                (true, false) => format!("{name}\n"),
                _ => format!("{}\n", function.source),
            };
            self.print(line.as_bytes())?;
        }
        Ok(status)
    }

    fn print_variables(&mut self, command: &str, flags: &str, names: &[Given]) -> Status {
        let mut text = String::new();
        let mut status = 0;
        if names.is_empty() {
            let wanted: String = flags.chars().filter(|c| "aAilnrux".contains(*c)).collect();
            let plain = command == "declare" && !flags.contains('p') && wanted.is_empty();
            for (name, variable) in self.visible() {
                let has = variable.flags();
                if !wanted.chars().all(|flag| has.contains(flag)) {
                    continue;
                }
                match &variable.value {
                    Some(Value::Text(value)) if plain => {
                        text.push_str(&format!("{name}={}\n", crate::text::quote_if_needed(value)));
                    }
                    _ => text.push_str(&format!("{}\n", variable.declaration(&name))),
                }
            }
        }
        for given in names {
            let Given::Text(name) = given else { continue };
            match self.variable(name) {
                Some(variable) => text.push_str(&format!("{}\n", variable.declaration(name))),
                None => {
                    self.report(&format!("{command}: {name}: not found"));
                    status = 1;
                }
            }
        }
        self.print(text.as_bytes())?;
        Ok(status)
    }

    fn unset(&mut self, args: &[String]) -> Status {
        let (flags, names) = options!(self, "unset", args, "vfn");
        let mut status = 0;
        for name in names {
            if has(&flags, 'f') {
                self.state.functions.remove(name);
                continue;
            }
            let (base, index) = match name.strip_suffix(']').and_then(|name| name.split_once('[')) {
                Some((base, index)) => (base, Some(index)),
                None => (name.as_str(), None),
            };
            let base = if has(&flags, 'n') { base.to_string() } else { self.resolve(base) };
            if !is_name(&base) {
                self.check_name(&base);
                status = 1;
                continue;
            }
            let Some(variable) = self.variable(&base) else {
                if !has(&flags, 'v') {
                    self.state.functions.remove(name);
                }
                continue;
            };
            if variable.readonly {
                self.report(&format!("unset: {base}: cannot unset: readonly variable"));
                status = 1;
                continue;
            }
            if let Some(index) = index {
                if index == "@" || index == "*" {
                    self.variable_mut(&base).value = Some(Value::List(BTreeMap::new()));
                    continue;
                }
                let key = self.key(&base, index)?;
                match (&mut self.variable_mut(&base).value, key) {
                    (Some(Value::List(items)), Key::Number(number)) => {
                        items.remove(&number);
                    }
                    (Some(Value::Map(items)), Key::Text(text)) => {
                        items.remove(&text);
                    }
                    _ => {
                        self.report(&format!("unset: {base}: not an array variable"));
                        status = 1;
                    }
                }
                continue;
            }
            let depth = self.state.scopes.len();
            for (i, scope) in self.state.scopes.iter_mut().enumerate().rev() {
                if !scope.variables.contains_key(&base) {
                    continue;
                }
                // A local variable stays local, only without a value.
                let own = scope.is_function && i + 1 == depth;
                if own {
                    scope.variables.insert(base.clone(), Variable::default());
                } else {
                    scope.variables.remove(&base);
                }
                break;
            }
        }
        Ok(status)
    }

    // Settings.

    fn set_command(&mut self, args: &[String]) -> Status {
        if args.is_empty() {
            let mut text = String::new();
            for (name, variable) in self.visible() {
                match &variable.value {
                    Some(Value::Text(value)) if value.is_empty() => text.push_str(&format!("{name}=\n")),
                    Some(Value::Text(value)) => {
                        text.push_str(&format!("{name}={}\n", crate::text::quote_if_needed(value)));
                    }
                    Some(_) => {
                        let line = variable.declaration(&name);
                        let start = line.find(&format!(" {name}=")).map_or(0, |at| at + 1);
                        text.push_str(&format!("{}\n", &line[start..]));
                    }
                    None => {}
                }
            }
            return self.print(text.as_bytes());
        }
        let mut rest = args;
        while let [arg, others @ ..] = rest {
            if arg == "--" {
                self.state.positional = others.to_vec();
                return Ok(0);
            }
            let Some(flags) = arg.strip_prefix(['-', '+']) else { break };
            let state = arg.starts_with('-');
            rest = others;
            if arg == "-" {
                self.state.options.xtrace = false;
                break;
            }
            for flag in flags.chars() {
                if flag == 'o' {
                    let Some((name, others)) = rest.split_first() else {
                        return self.print_options(state);
                    };
                    rest = others;
                    if !self.set_option(name, state) {
                        self.report(&format!("set: {name}: not a supported option name"));
                        return Ok(2);
                    }
                } else {
                    let mut known = false;
                    for (_, letter, on) in self.state.options.set_options() {
                        if letter == flag && letter != ' ' {
                            *on = state;
                            known = true;
                        }
                    }
                    if !known {
                        self.report(&format!("set: -{flag}: not a supported option"));
                        return Ok(2);
                    }
                }
            }
        }
        if !rest.is_empty() {
            self.state.positional = rest.to_vec();
        }
        Ok(0)
    }

    fn set_option(&mut self, name: &str, state: bool) -> bool {
        for (found, _, on) in self.state.options.set_options() {
            if found == name {
                *on = state;
                return true;
            }
        }
        false
    }

    fn print_options(&mut self, table: bool) -> Status {
        let mut text = String::new();
        for (name, _, on) in self.state.options.set_options() {
            if table {
                text.push_str(&format!("{name:<15}\t{}\n", if *on { "on" } else { "off" }));
            } else {
                text.push_str(&format!("set {}o {name}\n", if *on { '-' } else { '+' }));
            }
        }
        self.print(text.as_bytes())
    }

    fn shopt(&mut self, args: &[String]) -> Status {
        let (flags, names) = options!(self, "shopt", args, "supqo");
        if has(&flags, 'o') {
            self.report("shopt: -o: not supported, use `set -o'");
            return Ok(2);
        }
        let change = if has(&flags, 's') {
            Some(true)
        } else if has(&flags, 'u') {
            Some(false)
        } else {
            None
        };
        let mut status = 0;
        let mut text = String::new();
        let known: Vec<&str> = self.state.options.shell_options().iter().map(|(name, _)| *name).collect();
        for name in names {
            if !known.contains(&name.as_str()) {
                self.report(&format!("shopt: {name}: not a supported option name"));
                return Ok(1);
            }
        }
        for (name, on) in self.state.options.shell_options() {
            if !names.is_empty() && !names.iter().any(|wanted| wanted == name) {
                continue;
            }
            if let (Some(change), false) = (change, names.is_empty()) {
                *on = change;
                continue;
            }
            if change.is_some_and(|change| change != *on) {
                continue;
            }
            status |= i32::from(!*on && !names.is_empty());
            if has(&flags, 'p') {
                text.push_str(&format!("shopt -{} {name}\n", if *on { 's' } else { 'u' }));
            } else if !has(&flags, 'q') {
                text.push_str(&format!("{name:<15}\t{}\n", if *on { "on" } else { "off" }));
            }
        }
        self.print(text.as_bytes())?;
        Ok(status)
    }

    fn trap(&mut self, args: &[String]) -> Status {
        let print = args.is_empty() || args[0] == "-p";
        let args = if args.first().is_some_and(|arg| arg == "--" || arg == "-p") { &args[1..] } else { args };
        let signal = |text: &str| {
            let name = text.to_uppercase();
            let name = name.strip_prefix("SIG").unwrap_or(&name).to_string();
            match name.as_str() {
                "0" | "EXIT" => Some("EXIT".to_string()),
                "1" => Some("HUP".to_string()),
                "2" => Some("INT".to_string()),
                "15" => Some("TERM".to_string()),
                "ERR" | "HUP" | "INT" | "QUIT" | "PIPE" | "ALRM" | "TERM" | "USR1" | "USR2" | "WINCH" => {
                    Some(name)
                }
                _ => None,
            }
        };
        if print {
            let wanted: Vec<String> = args.iter().filter_map(|arg| signal(arg)).collect();
            let mut text = String::new();
            for (name, action) in &self.state.traps {
                if wanted.is_empty() || wanted.contains(name) {
                    let shown = if ["EXIT", "ERR"].contains(&name.as_str()) { "" } else { "SIG" };
                    text.push_str(&format!("trap -- {} {shown}{name}\n", quote(action)));
                }
            }
            return self.print(text.as_bytes());
        }
        let (action, names) = match args {
            [name] => (None, std::slice::from_ref(name)),
            [action, names @ ..] if action == "-" => (None, names),
            [action, names @ ..] => (Some(action), names),
            [] => return Ok(2),
        };
        for name in names {
            let Some(signal) = signal(name) else {
                self.report(&format!("trap: {name}: not a supported signal"));
                return Ok(1);
            };
            match action {
                Some(action) => self.state.traps.insert(signal, action.clone()),
                None => self.state.traps.remove(&signal),
            };
        }
        Ok(0)
    }

    fn shift(&mut self, args: &[String]) -> Status {
        let count = match args.first() {
            Some(text) => match self.number("shift", text) {
                Some(count) => count,
                None => return Ok(1),
            },
            None => 1,
        };
        if count < 0 || count as usize > self.state.positional.len() {
            return Ok(1);
        }
        self.state.positional.drain(..count as usize);
        Ok(0)
    }

    fn getopts(&mut self, args: &[String]) -> Status {
        let [letters, name, args @ ..] = args else {
            self.report("getopts: usage: getopts optstring name [arg ...]");
            return Ok(2);
        };
        let args = if args.is_empty() { self.state.positional.clone() } else { args.to_vec() };
        let silent = letters.starts_with(':');
        let mut at = self.text_or_empty("OPTIND").parse::<usize>().unwrap_or(1).max(1);
        let mut position = self.state.option_position;
        self.remove_variable("OPTARG");

        let current: Vec<char> = args.get(at - 1).map(|arg| arg.chars().collect()).unwrap_or_default();
        let is_option = current.len() > 1 && current[0] == '-';
        if !is_option || current == ['-', '-'] {
            if current == ['-', '-'] {
                at += 1;
            }
            self.set("OPTIND", &at.to_string())?;
            self.set(name, "?")?;
            return Ok(1);
        }
        let option = current.get(position).copied().unwrap_or('?');
        position += 1;
        let known = letters.find(option).filter(|_| option != ':');
        let wants = known.is_some_and(|at| letters[at + option.len_utf8()..].starts_with(':'));
        let mut result = option.to_string();
        let mut value = None;
        if known.is_none() {
            result = "?".to_string();
            if silent {
                value = Some(option.to_string());
            } else if self.text("OPTERR").as_deref() != Some("0") {
                self.report(&format!("illegal option -- {option}"));
            }
        } else if wants {
            if position < current.len() {
                value = Some(current[position..].iter().collect());
            } else if let Some(next) = args.get(at) {
                value = Some(next.clone());
                at += 1;
            } else if silent {
                result = ":".to_string();
                value = Some(option.to_string());
            } else {
                result = "?".to_string();
                self.report(&format!("option requires an argument -- {option}"));
            }
            position = current.len();
        }
        if position >= current.len() {
            at += 1;
            position = 1;
        }
        if let Some(value) = value {
            self.set("OPTARG", &value)?;
        }
        self.set("OPTIND", &at.to_string())?;
        self.state.option_position = position;
        self.set(name, &result)?;
        Ok(0)
    }

    fn remove_variable(&mut self, name: &str) {
        for scope in &mut self.state.scopes {
            let Scope { variables, .. } = scope;
            variables.remove(name);
        }
    }

    fn let_command(&mut self, args: &[String]) -> Status {
        let mut value = 0;
        for arg in args {
            value = match self.arith(arg) {
                Ok(value) => value,
                Err(Flow::Abort) => return Ok(1),
                Err(flow) => return Err(flow),
            };
        }
        Ok(i32::from(value == 0))
    }

    fn wait(&mut self, args: &[String]) -> Status {
        // Background commands have always finished by now.
        let mut status = 0;
        for arg in args {
            let id = arg.trim_start_matches('%').parse::<u32>().ok();
            status = match id.and_then(|id| self.jobs.get(&id)) {
                Some(status) => *status,
                None => {
                    self.report(&format!("wait: {arg}: no such job"));
                    127
                }
            };
        }
        Ok(status)
    }

    // Reading.

    fn read_byte(&self, fd: u32) -> Option<u8> {
        let mut byte = [0];
        let stream = self.state.fds.get(&fd)?;
        (stream.read(&*self.host, &mut byte) == 1).then_some(byte[0])
    }

    /// One line without its newline, or `None` at the end.
    pub fn read_line(&mut self, fd: u32) -> Result<Option<String>, Flow> {
        let mut bytes = Vec::new();
        loop {
            match self.read_byte(fd) {
                None if bytes.is_empty() => return Ok(None),
                None | Some(b'\n') => return Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
                Some(byte) => bytes.push(byte),
            }
            if self.host.interrupted() {
                return Err(Flow::Interrupted);
            }
        }
    }

    fn read(&mut self, args: &[String]) -> Status {
        let (flags, names) = options!(self, "read", args, "ersa:d:n:N:p:u:i:");
        if has(&flags, 'i') || has(&flags, 'e') {
            self.report("read: -e and -i are not supported yet");
            return Ok(2);
        }
        let fd = value(&flags, 'u').map_or(Some(0), |text| text.parse().ok());
        let Some(fd) = fd.filter(|fd| self.state.fds.contains_key(fd)) else {
            self.report("read: invalid file descriptor");
            return Ok(1);
        };
        if let Some(prompt) = value(&flags, 'p')
            && self.unary_test("-t", &fd.to_string())?
        {
            self.print_to(2, prompt.as_bytes())?;
        }
        let raw = has(&flags, 'r');
        let exact = value(&flags, 'N').is_some();
        let limit = value(&flags, 'N').or(value(&flags, 'n'));
        let limit = match limit.map(str::parse::<usize>) {
            Some(Ok(limit)) => Some(limit),
            None => None,
            Some(Err(_)) => {
                self.report("read: invalid number");
                return Ok(1);
            }
        };
        let end = match value(&flags, 'd') {
            _ if exact => None,
            Some(text) => Some(text.bytes().next().unwrap_or(0)),
            None => Some(b'\n'),
        };

        // Characters behind a backslash never split the line.
        let mut bytes: Vec<u8> = Vec::new();
        let mut escaped: Vec<bool> = Vec::new();
        let mut characters = 0;
        let mut complete = limit == Some(0);
        while !complete {
            let Some(byte) = self.read_byte(fd) else { break };
            if self.host.interrupted() {
                return Err(Flow::Interrupted);
            }
            if Some(byte) == end {
                complete = true;
                break;
            }
            if byte == b'\\' && !raw {
                match self.read_byte(fd) {
                    Some(b'\n') | None => continue,
                    Some(next) => {
                        bytes.push(next);
                        escaped.push(true);
                    }
                }
            } else if byte == 0 {
                continue;
            } else {
                bytes.push(byte);
                escaped.push(false);
            }
            let last = bytes[bytes.len() - 1];
            // Bytes 128 to 191 continue a character that has been counted.
            characters += usize::from(last & 0xc0 != 0x80);
            if limit.is_some_and(|limit| characters >= limit) {
                let more = std::str::from_utf8(&bytes).is_err_and(|error| error.error_len().is_none());
                complete = !more;
            }
        }
        let status = i32::from(!complete);

        let text = String::from_utf8_lossy(&bytes).into_owned();
        let valid = text.len() == bytes.len();
        let chars: Vec<(char, bool)> = text.char_indices().map(|(i, c)| (c, valid && escaped[i])).collect();
        if exact {
            let name = names.first().map_or("REPLY", String::as_str);
            self.set(name, &text)?;
            return Ok(status);
        }
        let separators = self.text("IFS").unwrap_or_else(|| " \t\n".to_string());
        if let Some(name) = value(&flags, 'a') {
            let name = name.to_string();
            let mut line = Line { chars: &chars, separators: &separators };
            line.skip_blanks();
            let mut items = Vec::new();
            while !line.chars.is_empty() {
                items.push(line.field());
            }
            self.set_list(&name, items)?;
            return Ok(status);
        }
        if names.is_empty() {
            self.set("REPLY", &text)?;
            return Ok(status);
        }
        let mut line = Line { chars: &chars, separators: &separators };
        line.skip_blanks();
        for (i, name) in names.iter().enumerate() {
            if !self.check_name(name) {
                return Ok(1);
            }
            let text = if i + 1 < names.len() { line.field() } else { line.rest() };
            self.set(name, &text)?;
        }
        Ok(status)
    }

    fn mapfile(&mut self, args: &[String]) -> Status {
        let (flags, names) = options!(self, "mapfile", args, "td:n:O:s:u:");
        let number = |letter| value(&flags, letter).map(|text| text.parse::<usize>());
        let (Ok(count), Ok(skip), Ok(origin), Ok(fd)) = (
            number('n').unwrap_or(Ok(0)),
            number('s').unwrap_or(Ok(0)),
            number('O').unwrap_or(Ok(0)),
            number('u').unwrap_or(Ok(0)),
        ) else {
            self.report("mapfile: invalid number");
            return Ok(1);
        };
        let end = value(&flags, 'd').map_or(b'\n', |text| text.bytes().next().unwrap_or(0));
        let name = names.first().map_or("MAPFILE", String::as_str);
        if !self.check_name(name) {
            return Ok(1);
        }
        let mut items = Vec::new();
        let mut current = Vec::new();
        while count == 0 || items.len() < count + skip {
            let byte = self.read_byte(fd as u32);
            let ends = byte == Some(end);
            if let Some(byte) = byte
                && !(ends && has(&flags, 't'))
            {
                current.push(byte);
            }
            if ends || (byte.is_none() && !current.is_empty()) {
                items.push(String::from_utf8_lossy(&current).into_owned());
                current.clear();
            }
            if byte.is_none() {
                break;
            }
            if self.host.interrupted() {
                return Err(Flow::Interrupted);
            }
        }
        items.drain(..skip.min(items.len()));
        if value(&flags, 'O').is_none() {
            self.set_list(name, items)?;
            return Ok(0);
        }
        for (i, item) in items.iter().enumerate() {
            let index = Some(Key::Number((origin + i) as i64));
            self.write_place(&Place { name: name.to_string(), index }, item, false)?;
        }
        Ok(0)
    }

    // `test`

    fn test_command(&mut self, args: &[String]) -> Status {
        match self.test(args) {
            Ok(true) => Ok(0),
            Ok(false) => Ok(1),
            Err(TestError::Wrong(message)) => {
                self.report(&format!("test: {message}"));
                Ok(2)
            }
            Err(TestError::Flow(flow)) => Err(flow),
        }
    }

    /// What the arguments mean depends first of all on how many there are.
    fn test(&mut self, args: &[String]) -> Result<bool, TestError> {
        let is_unary = |text: &str| {
            text.len() == 2 && text.starts_with('-') && "abcdefghknoprstuvwxzGLNORS".contains(&text[1..])
        };
        const BINARY: &[&str] =
            &["=", "==", "!=", "<", ">", "-eq", "-ne", "-lt", "-le", "-gt", "-ge", "-nt", "-ot", "-ef"];
        match args {
            [] => return Ok(false),
            [text] => return Ok(!text.is_empty()),
            [not, text] if not == "!" => return Ok(text.is_empty()),
            [operator, text] if is_unary(operator) => return Ok(self.unary_test(operator, text)?),
            [operator, _] => {
                return Err(TestError::Wrong(format!("{operator}: unary operator expected")));
            }
            [left, operator, right] if BINARY.contains(&operator.as_str()) => {
                if !operator.starts_with('-') || ["-nt", "-ot", "-ef"].contains(&operator.as_str()) {
                    return Ok(self.binary_test(operator, left, right));
                }
                let number = |text: &String| {
                    let wrong = || TestError::Wrong(format!("{text}: integer expression expected"));
                    text.trim().parse::<i64>().map_err(|_| wrong())
                };
                return Ok(compare(operator, number(left)?, number(right)?));
            }
            _ => {}
        }
        // `-o` binds weaker than `-a`. Both are found outside parentheses.
        for joiner in ["-o", "-a"] {
            let mut depth = 0;
            for (i, arg) in args.iter().enumerate() {
                match arg.as_str() {
                    "(" => depth += 1,
                    ")" => depth -= 1,
                    _ if arg == joiner && depth == 0 && i > 0 && i + 1 < args.len() => {
                        let left = self.test(&args[..i])?;
                        let right = self.test(&args[i + 1..])?;
                        return Ok(if joiner == "-o" { left || right } else { left && right });
                    }
                    _ => {}
                }
            }
        }
        match args {
            [not, rest @ ..] if not == "!" => Ok(!self.test(rest)?),
            [open, inner @ .., close] if open == "(" && close == ")" => self.test(inner),
            [_, operator, _] => Err(TestError::Wrong(format!("{operator}: binary operator expected"))),
            _ => Err(TestError::Wrong("too many arguments".to_string())),
        }
    }
}

enum TestError {
    Wrong(String),
    Flow(Flow),
}

impl From<Flow> for TestError {
    fn from(flow: Flow) -> Self {
        TestError::Flow(flow)
    }
}

/// A line that `read` is splitting.
struct Line<'a> {
    chars: &'a [(char, bool)],
    separators: &'a str,
}

impl Line<'_> {
    fn is_separator(&self, (c, escaped): (char, bool)) -> bool {
        !escaped && self.separators.contains(c)
    }

    fn is_blank(&self, c: (char, bool)) -> bool {
        self.is_separator(c) && c.0.is_ascii_whitespace()
    }

    fn skip_blanks(&mut self) {
        while let [first, rest @ ..] = self.chars
            && self.is_blank(*first)
        {
            self.chars = rest;
        }
    }

    fn field(&mut self) -> String {
        let end = self.chars.iter().position(|c| self.is_separator(*c)).unwrap_or(self.chars.len());
        let text = self.chars[..end].iter().map(|(c, _)| c).collect();
        self.chars = &self.chars[end..];
        self.skip_blanks();
        if let [first, rest @ ..] = self.chars
            && self.is_separator(*first)
            && end < usize::MAX
            && !self.is_blank(*first)
        {
            self.chars = rest;
            self.skip_blanks();
        }
        text
    }

    /// What is left for the last name.
    fn rest(&mut self) -> String {
        let all = self.chars;
        let field = self.field();
        if self.chars.is_empty() {
            return field;
        }
        let end = all.iter().rposition(|c| !self.is_blank(*c)).map_or(0, |last| last + 1);
        all[..end].iter().map(|(c, _)| c).collect()
    }
}
