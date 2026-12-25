//! Variables, arrays and their attributes.

use std::collections::{BTreeMap, HashMap};

use crate::exec::{Flow, Shell};
use crate::text::quote_double;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Text(String),
    List(BTreeMap<i64, String>),
    /// Kept in key order. Bash promises no order at all.
    Map(BTreeMap<String, String>),
}

#[derive(Debug, Clone, Default)]
pub struct Variable {
    pub value: Option<Value>,
    pub exported: bool,
    pub readonly: bool,
    pub integer: bool,
    pub lower: bool,
    pub upper: bool,
    /// Refers to the variable whose name it holds.
    pub reference: bool,
}

impl Variable {
    pub fn flags(&self) -> String {
        let mut flags = String::new();
        let list = matches!(self.value, Some(Value::List(_)));
        let map = matches!(self.value, Some(Value::Map(_)));
        for (on, flag) in [
            (list, 'a'),
            (map, 'A'),
            (self.integer, 'i'),
            (self.reference, 'n'),
            (self.readonly, 'r'),
            (self.lower, 'l'),
            (self.upper, 'u'),
            (self.exported, 'x'),
        ] {
            if on {
                flags.push(flag);
            }
        }
        flags
    }

    /// As printed by `declare -p`.
    pub fn declaration(&self, name: &str) -> String {
        let mut flags = self.flags();
        if flags.is_empty() {
            flags.push('-');
        }
        let start = format!("declare -{flags} {name}");
        match &self.value {
            None => start,
            Some(Value::Text(text)) => format!("{start}={}", quote_double(text)),
            Some(Value::List(items)) => {
                let items: Vec<String> =
                    items.iter().map(|(k, v)| format!("[{k}]={}", quote_double(v))).collect();
                format!("{start}=({})", items.join(" "))
            }
            Some(Value::Map(items)) => {
                let items: String = items
                    .iter()
                    .map(|(k, v)| {
                        let plain = k.chars().all(|c| c.is_alphanumeric() || "_-./:".contains(c));
                        let key = if plain && !k.is_empty() { k.clone() } else { quote_double(k) };
                        format!("[{key}]={} ", quote_double(v))
                    })
                    .collect();
                format!("{start}=({items})")
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Scope {
    pub variables: HashMap<String, Variable>,
    /// False for the short scope of `NAME=value command`.
    pub is_function: bool,
}

/// One place that holds a text: a variable or an element of an array.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub name: String,
    pub index: Option<Key>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Number(i64),
    Text(String),
}

impl Shell {
    pub fn variable(&self, name: &str) -> Option<&Variable> {
        self.state.scopes.iter().rev().find_map(|scope| scope.variables.get(name))
    }

    /// The nearest variable of this name, or a new one that is global.
    pub fn variable_mut(&mut self, name: &str) -> &mut Variable {
        let scopes = &mut self.state.scopes;
        let found = scopes.iter().rposition(|scope| scope.variables.contains_key(name));
        scopes[found.unwrap_or(0)].variables.entry(name.to_string()).or_default()
    }

    /// Follows `declare -n` references to the real name.
    pub fn resolve(&self, name: &str) -> String {
        let mut name = name.to_string();
        for _ in 0..10 {
            match self.variable(&name) {
                Some(Variable { reference: true, value: Some(Value::Text(target)), .. }) => {
                    name = target.clone();
                }
                _ => break,
            }
        }
        name
    }

    /// The value of a variable used without an index.
    pub fn text(&self, name: &str) -> Option<String> {
        if let Some(text) = self.computed(name) {
            return Some(text);
        }
        match self.variable(name)?.value.as_ref()? {
            Value::Text(text) => Some(text.clone()),
            Value::List(items) => items.get(&0).cloned(),
            Value::Map(items) => items.get("0").cloned(),
        }
    }

    pub fn text_or_empty(&self, name: &str) -> String {
        self.text(name).unwrap_or_default()
    }

    /// Variables whose value depends on the moment they are read.
    fn computed(&self, name: &str) -> Option<String> {
        let state = &self.state;
        Some(match name {
            "LINENO" => state.line.to_string(),
            "SECONDS" => (self.host.now().as_secs() as i64 - state.seconds_base).to_string(),
            "EPOCHSECONDS" => self.host.now().as_secs().to_string(),
            "EPOCHREALTIME" => {
                let now = self.host.now();
                format!("{}.{:06}", now.as_secs(), now.subsec_micros())
            }
            "RANDOM" => self.next_random().to_string(),
            "SRANDOM" => self.host.random().to_string(),
            "BASH_SUBSHELL" => state.subshell.to_string(),
            "FUNCNAME" => state.calls.last()?.name.clone(),
            "BASH_SOURCE" | "BASH_LINENO" | "PIPESTATUS" => self.elements(name).into_iter().next()?.1,
            _ => return None,
        })
    }

    fn next_random(&self) -> u32 {
        // The "minimal standard" generator. The same seed gives the same
        // numbers as in Bash.
        let previous = self.state.last_random.get();
        loop {
            let seed = match self.state.random.get() {
                0 => 123_459_876,
                seed => seed,
            };
            let seed = (u64::from(seed) * 16807 % 2_147_483_647) as u32;
            self.state.random.set(seed);
            let value = ((seed >> 16) ^ (seed & 0xffff)) & 0x7fff;
            if value != previous {
                self.state.last_random.set(value);
                return value;
            }
        }
    }

    /// All elements with their keys. A plain variable is a list of one.
    pub fn elements(&self, name: &str) -> Vec<(Key, String)> {
        let state = &self.state;
        let calls = state.calls.iter().rev();
        let computed: Option<Vec<String>> = match name {
            "FUNCNAME" if state.calls.is_empty() => Some(Vec::new()),
            "FUNCNAME" => Some(calls.map(|call| call.name.clone()).chain(["main".into()]).collect()),
            "BASH_SOURCE" => {
                Some(calls.map(|call| call.source.clone()).chain([state.name.clone()]).collect())
            }
            "BASH_LINENO" => Some(calls.map(|call| call.line.to_string()).chain(["0".into()]).collect()),
            "PIPESTATUS" => Some(state.pipe_status.iter().map(i32::to_string).collect()),
            _ => None,
        };
        if let Some(texts) = computed {
            return (0..).map(Key::Number).zip(texts).collect();
        }
        match self.variable(name).and_then(|variable| variable.value.as_ref()) {
            Some(Value::List(items)) => items.iter().map(|(k, v)| (Key::Number(*k), v.clone())).collect(),
            Some(Value::Map(items)) => items.iter().map(|(k, v)| (Key::Text(k.clone()), v.clone())).collect(),
            _ => self.text(name).map(|text| (Key::Number(0), text)).into_iter().collect(),
        }
    }

    pub fn is_map(&self, name: &str) -> bool {
        matches!(self.variable(name), Some(Variable { value: Some(Value::Map(_)), .. }))
    }

    /// Turns the text between brackets into a key.
    pub fn key(&mut self, name: &str, index: &str) -> Result<Key, Flow> {
        if self.is_map(name) {
            return Ok(Key::Text(index.to_string()));
        }
        let mut number = self.arith(index)?;
        if number < 0 {
            let last = match self.variable(name).and_then(|variable| variable.value.as_ref()) {
                Some(Value::List(items)) => items.keys().next_back().map_or(0, |last| last + 1),
                Some(Value::Text(_)) => 1,
                _ => self.elements(name).len() as i64,
            };
            number += last;
            if number < 0 {
                return Err(self.abort(&format!("{name}[{index}]: bad array subscript")));
            }
        }
        Ok(Key::Number(number))
    }

    pub fn read_place(&self, place: &Place) -> Option<String> {
        let Some(key) = &place.index else { return self.text(&place.name) };
        match (self.variable(&place.name).and_then(|v| v.value.as_ref()), key) {
            (Some(Value::List(items)), Key::Number(number)) => items.get(number).cloned(),
            (Some(Value::Map(items)), Key::Text(text)) => items.get(text).cloned(),
            _ => self.elements(&place.name).into_iter().find(|(found, _)| found == key).map(|(_, text)| text),
        }
    }

    pub fn write_place(&mut self, place: &Place, text: &str, append: bool) -> Result<(), Flow> {
        let name = self.resolve(&place.name);
        if self.variable(&name).is_some_and(|variable| variable.readonly) {
            return Err(self.abort(&format!("{name}: readonly variable")));
        }
        match name.as_str() {
            "RANDOM" => {
                let seed = self.arith(text)? as u32;
                self.state.random.set(seed);
                return Ok(());
            }
            "SECONDS" => {
                let seconds = self.arith(text)?;
                self.state.seconds_base = self.host.now().as_secs() as i64 - seconds;
                return Ok(());
            }
            "FUNCNAME" | "BASH_SOURCE" | "BASH_LINENO" | "PIPESTATUS" | "BASH_SUBSHELL" | "EPOCHSECONDS"
            | "EPOCHREALTIME" | "LINENO" | "SRANDOM" => {
                return Ok(());
            }
            _ => {}
        }

        let place = Place { name: name.clone(), index: place.index.clone() };
        let old = if append { self.read_place(&place).unwrap_or_default() } else { String::new() };
        let attributes = self.variable(&name).cloned_flags();
        let new = if attributes.integer {
            let added = self.arith(text)?;
            let start = if append { self.arith(&old)? } else { 0 };
            start.wrapping_add(added).to_string()
        } else if attributes.lower {
            (old + text).to_lowercase()
        } else if attributes.upper {
            (old + text).to_uppercase()
        } else {
            old + text
        };

        let export = self.state.options.allexport;
        let variable = self.variable_mut(&name);
        variable.exported |= export;
        let value = variable.value.take();
        variable.value = Some(match (value, place.index) {
            (Some(Value::Map(mut items)), key) => {
                let key = match key {
                    Some(Key::Text(text)) => text,
                    Some(Key::Number(number)) => number.to_string(),
                    None => "0".to_string(),
                };
                items.insert(key, new);
                Value::Map(items)
            }
            (Some(Value::List(mut items)), key) => {
                let number = if let Some(Key::Number(number)) = key { number } else { 0 };
                items.insert(number, new);
                Value::List(items)
            }
            (_, None) => Value::Text(new),
            (before, Some(Key::Number(number))) => {
                let mut items = BTreeMap::new();
                if let Some(Value::Text(text)) = before {
                    items.insert(0, text);
                }
                items.insert(number, new);
                Value::List(items)
            }
            (_, Some(Key::Text(text))) => Value::Map(BTreeMap::from([(text, new)])),
        });
        if name == "OPTIND" {
            self.state.option_position = 1;
        }
        Ok(())
    }

    pub fn set(&mut self, name: &str, text: &str) -> Result<(), Flow> {
        self.write_place(&Place { name: name.to_string(), index: None }, text, false)
    }

    pub fn set_list(&mut self, name: &str, items: Vec<String>) -> Result<(), Flow> {
        let name = self.resolve(name);
        if self.variable(&name).is_some_and(|variable| variable.readonly) {
            return Err(self.abort(&format!("{name}: readonly variable")));
        }
        let items = (0..).zip(items).collect();
        self.variable_mut(&name).value = Some(Value::List(items));
        Ok(())
    }

    /// Exported variables, for programs.
    pub fn environment(&self) -> Vec<(String, String)> {
        let mut found = BTreeMap::new();
        for scope in &self.state.scopes {
            for (name, variable) in &scope.variables {
                match &variable.value {
                    Some(Value::Text(text)) if variable.exported => {
                        found.insert(name.clone(), text.clone());
                    }
                    _ => {
                        found.remove(name);
                    }
                }
            }
        }
        found.into_iter().collect()
    }

    /// Every visible variable, sorted by name.
    pub fn visible(&self) -> BTreeMap<String, Variable> {
        let mut found = BTreeMap::new();
        for scope in &self.state.scopes {
            for (name, variable) in &scope.variables {
                found.insert(name.clone(), variable.clone());
            }
        }
        found
    }
}

trait Flags {
    fn cloned_flags(&self) -> Variable;
}

impl Flags for Option<&Variable> {
    /// The attributes without the value.
    fn cloned_flags(&self) -> Variable {
        self.map_or_else(Variable::default, |variable| Variable {
            value: None,
            exported: variable.exported,
            readonly: variable.readonly,
            integer: variable.integer,
            lower: variable.lower,
            upper: variable.upper,
            reference: variable.reference,
        })
    }
}
