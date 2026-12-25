//! Arithmetic, as in `$((...))`.

use crate::exec::{Flow, Shell};
use crate::parser::{is_name_char, is_name_start};
use crate::variables::Place;

const MAX_DEPTH: usize = 100;

/// Longer signs first.
const SIGNS: &[&str] = &[
    "<<=", ">>=", "**", "++", "--", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+=", "-=", "*=", "/=",
    "%=", "&=", "^=", "|=", "<", ">", "=", "+", "-", "*", "/", "%", "&", "^", "|", "!", "~", "?", ":", ",",
    "(", ")",
];

struct Evaluator<'a> {
    shell: &'a mut Shell,
    source: &'a str,
    text: Vec<char>,
    position: usize,
    /// Set while passing over a part that must have no effect, such as the
    /// right side of `0 && x`.
    skip: bool,
    depth: usize,
}

impl Shell {
    /// Works out `text`. An error is reported here, before it is returned.
    pub fn arith(&mut self, text: &str) -> Result<i64, Flow> {
        if self.arith_depth >= MAX_DEPTH {
            return Err(self.abort(&format!("{text}: expression recursion level exceeded")));
        }
        self.arith_depth += 1;
        let mut evaluator = Evaluator {
            shell: self,
            source: text,
            text: text.chars().collect(),
            position: 0,
            skip: false,
            depth: 0,
        };
        let result = evaluator.all();
        self.arith_depth -= 1;
        result
    }
}

impl Evaluator<'_> {
    fn all(&mut self) -> Result<i64, Flow> {
        if self.sign().is_none() && self.position == self.text.len() {
            return Ok(0);
        }
        let value = self.comma()?;
        if self.sign().is_some() || self.position < self.text.len() {
            return self.error("syntax error in expression");
        }
        Ok(value)
    }

    fn error<T>(&mut self, message: &str) -> Result<T, Flow> {
        let rest: String = self.text[self.position.min(self.text.len())..].iter().collect();
        let source = self.source.trim();
        Err(self.shell.abort(&format!("{source}: {message} (error token is \"{rest}\")")))
    }

    /// The sign at the current position, after blanks.
    fn sign(&mut self) -> Option<&'static str> {
        while self.text.get(self.position).is_some_and(|c| c.is_whitespace()) {
            self.position += 1;
        }
        let rest = &self.text[self.position..];
        SIGNS
            .iter()
            .copied()
            .find(|sign| sign.len() <= rest.len() && sign.chars().zip(rest).all(|(a, b)| a == *b))
    }

    fn eat(&mut self, wanted: &str) -> bool {
        let found = self.sign() == Some(wanted);
        if found {
            self.position += wanted.len();
        }
        found
    }

    fn comma(&mut self) -> Result<i64, Flow> {
        if self.depth >= MAX_DEPTH {
            return self.error("nested too deeply");
        }
        self.depth += 1;
        let mut value = self.assignment()?;
        while self.eat(",") {
            value = self.assignment()?;
        }
        self.depth -= 1;
        Ok(value)
    }

    fn assignment(&mut self) -> Result<i64, Flow> {
        let start = self.position;
        if let Some(place) = self.place()? {
            let operator = match self.sign() {
                Some("=") => Some(""),
                Some(sign) if sign.ends_with('=') && !["==", "!=", "<=", ">="].contains(&sign) => {
                    Some(&sign[..sign.len() - 1])
                }
                _ => None,
            };
            if let Some(operator) = operator {
                self.position += operator.len() + 1;
                let right = self.assignment()?;
                let value = if operator.is_empty() {
                    right
                } else {
                    let left = self.load(&place)?;
                    self.apply(operator, left, right)?
                };
                self.store(&place, value)?;
                return Ok(value);
            }
        }
        self.position = start;
        self.ternary()
    }

    fn ternary(&mut self) -> Result<i64, Flow> {
        let condition = self.binary(0)?;
        if !self.eat("?") {
            return Ok(condition);
        }
        let skip = self.skip;
        self.skip = skip || condition == 0;
        let yes = self.comma()?;
        if !self.eat(":") {
            return self.error("`:' expected for conditional expression");
        }
        self.skip = skip || condition != 0;
        let no = self.assignment()?;
        self.skip = skip;
        Ok(if condition != 0 { yes } else { no })
    }

    fn binary(&mut self, level: usize) -> Result<i64, Flow> {
        const LEVELS: &[&[&str]] = &[
            &["||"],
            &["&&"],
            &["|"],
            &["^"],
            &["&"],
            &["==", "!="],
            &["<", ">", "<=", ">="],
            &["<<", ">>"],
            &["+", "-"],
            &["*", "/", "%"],
        ];
        let Some(signs) = LEVELS.get(level) else { return self.power() };
        let mut left = self.binary(level + 1)?;
        loop {
            let Some(sign) = self.sign().filter(|sign| signs.contains(sign)) else {
                return Ok(left);
            };
            self.position += sign.len();
            let skip = self.skip;
            match sign {
                "||" => self.skip |= left != 0,
                "&&" => self.skip |= left == 0,
                _ => {}
            }
            let right = self.binary(level + 1)?;
            self.skip = skip;
            left = self.apply(sign, left, right)?;
        }
    }

    fn apply(&mut self, sign: &str, left: i64, right: i64) -> Result<i64, Flow> {
        Ok(match sign {
            "||" => i64::from(left != 0 || right != 0),
            "&&" => i64::from(left != 0 && right != 0),
            "|" => left | right,
            "^" => left ^ right,
            "&" => left & right,
            "==" => i64::from(left == right),
            "!=" => i64::from(left != right),
            "<" => i64::from(left < right),
            ">" => i64::from(left > right),
            "<=" => i64::from(left <= right),
            ">=" => i64::from(left >= right),
            "<<" => left.wrapping_shl(right as u32),
            ">>" => left.wrapping_shr(right as u32),
            "+" => left.wrapping_add(right),
            "-" => left.wrapping_sub(right),
            "*" => left.wrapping_mul(right),
            _ if right == 0 && self.skip => 0,
            _ if right == 0 => return self.error("division by 0"),
            "/" => left.wrapping_div(right),
            _ => left.wrapping_rem(right),
        })
    }

    fn power(&mut self) -> Result<i64, Flow> {
        let base = self.unary()?;
        if !self.eat("**") {
            return Ok(base);
        }
        let exponent = self.power()?;
        if exponent < 0 {
            return if self.skip { Ok(0) } else { self.error("exponent less than 0") };
        }
        let (mut result, mut factor, mut left) = (1i64, base, exponent);
        while left > 0 {
            if left & 1 == 1 {
                result = result.wrapping_mul(factor);
            }
            factor = factor.wrapping_mul(factor);
            left >>= 1;
        }
        Ok(result)
    }

    fn unary(&mut self) -> Result<i64, Flow> {
        if self.depth >= MAX_DEPTH {
            return self.error("nested too deeply");
        }
        self.depth += 1;
        let result = self.unary_inner();
        self.depth -= 1;
        result
    }

    fn unary_inner(&mut self) -> Result<i64, Flow> {
        match self.sign() {
            Some(sign @ ("++" | "--")) => {
                let start = self.position;
                self.position += 2;
                if let Some(place) = self.place()? {
                    let step = if sign == "++" { 1 } else { -1 };
                    let value = self.load(&place)?.wrapping_add(step);
                    self.store(&place, value)?;
                    return Ok(value);
                }
                // `--5` is minus minus five.
                self.position = start + 1;
                let value = self.unary()?;
                Ok(if sign == "++" { value } else { value.wrapping_neg() })
            }
            Some(sign @ ("!" | "~" | "-" | "+")) => {
                self.position += 1;
                let value = self.unary()?;
                Ok(match sign {
                    "!" => i64::from(value == 0),
                    "~" => !value,
                    "-" => value.wrapping_neg(),
                    _ => value,
                })
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> Result<i64, Flow> {
        if self.eat("(") {
            let value = self.comma()?;
            return if self.eat(")") { Ok(value) } else { self.error("missing `)'") };
        }
        if let Some(place) = self.place()? {
            let value = self.load(&place)?;
            let step = match self.sign() {
                Some("++") => 1,
                Some("--") => -1,
                _ => return Ok(value),
            };
            self.position += 2;
            self.store(&place, value.wrapping_add(step))?;
            return Ok(value);
        }
        if self.text.get(self.position).is_some_and(char::is_ascii_digit) {
            return self.number();
        }
        self.error("syntax error: operand expected")
    }

    fn number(&mut self) -> Result<i64, Flow> {
        let start = self.position;
        while self.text.get(self.position).is_some_and(|c| is_name_char(*c) || "#@".contains(*c)) {
            self.position += 1;
        }
        let word: String = self.text[start..self.position].iter().collect();
        let (base, digits) = if let Some((base, digits)) = word.split_once('#') {
            (base.parse().unwrap_or(0), digits)
        } else if let Some(digits) = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")) {
            (16, digits)
        } else if word.len() > 1 && word.starts_with('0') {
            (8, &word[1..])
        } else {
            (10, word.as_str())
        };
        let wrong = |evaluator: &mut Self, message: &str| {
            evaluator.position = start;
            evaluator.error(message)
        };
        if !(2..=64).contains(&base) {
            return wrong(self, "invalid arithmetic base");
        }
        let mut value = 0i64;
        for c in digits.chars() {
            let digit = match c {
                '0'..='9' => c as i64 - '0' as i64,
                'a'..='z' => c as i64 - 'a' as i64 + 10,
                'A'..='Z' if base <= 36 => c as i64 - 'A' as i64 + 10,
                'A'..='Z' => c as i64 - 'A' as i64 + 36,
                '@' => 62,
                _ => 63,
            };
            if digit >= base {
                return wrong(self, "value too great for base");
            }
            value = value.wrapping_mul(base).wrapping_add(digit);
        }
        if digits.is_empty() && base != 8 {
            return wrong(self, "invalid number");
        }
        Ok(value)
    }

    /// A variable name with an optional index.
    fn place(&mut self) -> Result<Option<Place>, Flow> {
        self.sign();
        let start = self.position;
        if !self.text.get(start).is_some_and(|c| is_name_start(*c)) {
            return Ok(None);
        }
        while self.text.get(self.position).is_some_and(|c| is_name_char(*c)) {
            self.position += 1;
        }
        let name: String = self.text[start..self.position].iter().collect();
        let name = self.shell.resolve(&name);
        if self.text.get(self.position) != Some(&'[') {
            return Ok(Some(Place { name, index: None }));
        }
        let open = self.position + 1;
        let mut depth = 0;
        loop {
            match self.text.get(self.position) {
                None => return self.error("bad array subscript"),
                Some('[') => depth += 1,
                Some(']') => depth -= 1,
                _ => {}
            }
            self.position += 1;
            if depth == 0 {
                break;
            }
        }
        let index: String = self.text[open..self.position - 1].iter().collect();
        if self.skip {
            return Ok(Some(Place { name, index: None }));
        }
        let key = self.shell.key(&name, &index)?;
        Ok(Some(Place { name, index: Some(key) }))
    }

    fn load(&mut self, place: &Place) -> Result<i64, Flow> {
        if self.skip {
            return Ok(0);
        }
        match self.shell.read_place(place) {
            None if self.shell.state.options.nounset => {
                Err(self.shell.fatal(&format!("{}: unbound variable", place.name)))
            }
            None => Ok(0),
            // The value may itself be an expression.
            Some(text) => match text.parse() {
                Ok(value) if !text.starts_with(['0', '+']) || text == "0" => Ok(value),
                _ => self.shell.arith(&text),
            },
        }
    }

    fn store(&mut self, place: &Place, value: i64) -> Result<(), Flow> {
        if self.skip {
            return Ok(());
        }
        self.shell.write_place(place, &value.to_string(), false)
    }
}
