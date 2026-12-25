//! JSON, read strictly. What two readers could understand in different ways
//! is refused, such as a field that is there twice.

use std::fmt;

use crate::number::Number;

const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(Number),
    Text(String),
    List(Vec<Json>),
    Fields(Vec<(String, Json)>),
}

impl Json {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut reader = Reader { text, at: 0 };
        let value = reader.value(0)?;
        reader.space();
        if reader.at < text.len() { Err(reader.wrong()) } else { Ok(value) }
    }

    /// The value of a field, if this has fields and one of that name.
    pub fn field(&self, name: &str) -> Option<&Json> {
        match self {
            Json::Fields(fields) => fields.iter().find(|(known, _)| known == name).map(|(_, value)| value),
            _ => None,
        }
    }
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn wrong(&self) -> String {
        format!("not valid JSON at character {}", self.text[..self.at].chars().count() + 1)
    }

    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    fn space(&mut self) {
        self.at = self.text.len() - self.rest().trim_start_matches([' ', '\t', '\r', '\n']).len();
    }

    fn takes(&mut self, word: &str) -> bool {
        let found = self.rest().starts_with(word);
        if found {
            self.at += word.len();
        }
        found
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > MAX_DEPTH {
            return Err("JSON that is nested too deeply".to_string());
        }
        self.space();
        for (word, value) in [("null", Json::Null), ("true", Json::Bool(true)), ("false", Json::Bool(false))]
        {
            if self.takes(word) {
                return Ok(value);
            }
        }
        match self.rest().bytes().next() {
            Some(b'"') => self.string().map(Json::Text),
            Some(b'[') => self.list(depth),
            Some(b'{') => self.fields(depth),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.wrong()),
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let rest = self.rest();
        let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && !"+-.".contains(c)).unwrap_or(rest.len());
        let text = &rest[..end];
        let number = Number::parse(text)
            .ok_or_else(|| format!("{} is not a number, or has too many digits", shorten(text)))?;
        self.at += end;
        Ok(Json::Number(number))
    }

    fn list(&mut self, depth: usize) -> Result<Json, String> {
        self.at += 1;
        let mut items = Vec::new();
        self.space();
        if self.takes("]") {
            return Ok(Json::List(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.space();
            if self.takes("]") {
                return Ok(Json::List(items));
            }
            if !self.takes(",") {
                return Err(self.wrong());
            }
        }
    }

    fn fields(&mut self, depth: usize) -> Result<Json, String> {
        self.at += 1;
        let mut fields: Vec<(String, Json)> = Vec::new();
        let mut names = std::collections::HashSet::new();
        self.space();
        if self.takes("}") {
            return Ok(Json::Fields(fields));
        }
        loop {
            self.space();
            if !self.rest().starts_with('"') {
                return Err(self.wrong());
            }
            let name = self.string()?;
            if !names.insert(name.clone()) {
                return Err(format!("the field {} is there twice", shorten(&name)));
            }
            self.space();
            if !self.takes(":") {
                return Err(self.wrong());
            }
            fields.push((name, self.value(depth + 1)?));
            self.space();
            if self.takes("}") {
                return Ok(Json::Fields(fields));
            }
            if !self.takes(",") {
                return Err(self.wrong());
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.at += 1;
        let mut string = String::new();
        loop {
            let Some(c) = self.rest().chars().next() else { return Err(self.wrong()) };
            self.at += c.len_utf8();
            match c {
                '"' => return Ok(string),
                '\\' => string.push(self.escaped()?),
                c if c < ' ' => return Err(self.wrong()),
                c => string.push(c),
            }
        }
    }

    fn escaped(&mut self) -> Result<char, String> {
        let Some(c) = self.rest().chars().next() else { return Err(self.wrong()) };
        self.at += c.len_utf8();
        Ok(match c {
            '"' | '\\' | '/' => c,
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => {
                let first = self.unit()?;
                let units = if (0xd800..0xdc00).contains(&first) && self.takes("\\u") {
                    vec![first, self.unit()?]
                } else {
                    vec![first]
                };
                // Half of a pair stands for no character.
                let mut read = char::decode_utf16(units);
                match (read.next(), read.next()) {
                    (Some(Ok(c)), None) => c,
                    _ => return Err(self.wrong()),
                }
            }
            _ => return Err(self.wrong()),
        })
    }

    fn unit(&mut self) -> Result<u16, String> {
        let digits =
            self.rest().get(..4).filter(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let unit =
            digits.and_then(|digits| u16::from_str_radix(digits, 16).ok()).ok_or_else(|| self.wrong())?;
        self.at += 4;
        Ok(unit)
    }
}

/// A text from outside, for a message: short, and with nothing that could
/// control a terminal.
pub fn shorten(text: &str) -> String {
    let mut short: String = text.chars().take(60).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    Json::Text(short).to_string()
}

impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Json::Null => f.write_str("null"),
            Json::Bool(value) => write!(f, "{value}"),
            Json::Number(number) => write!(f, "{number}"),
            Json::Text(text) => {
                f.write_str("\"")?;
                for c in text.chars() {
                    match c {
                        '"' => f.write_str("\\\"")?,
                        '\\' => f.write_str("\\\\")?,
                        '\n' => f.write_str("\\n")?,
                        c if c.is_control() => write!(f, "\\u{:04x}", c as u32)?,
                        c => write!(f, "{c}")?,
                    }
                }
                f.write_str("\"")
            }
            Json::List(items) => {
                f.write_str("[")?;
                for (number, item) in items.iter().enumerate() {
                    write!(f, "{}{item}", if number > 0 { "," } else { "" })?;
                }
                f.write_str("]")
            }
            Json::Fields(fields) => {
                f.write_str("{")?;
                for (number, (name, value)) in fields.iter().enumerate() {
                    let comma = if number > 0 { "," } else { "" };
                    write!(f, "{comma}{}:{value}", Json::Text(name.clone()))?;
                }
                f.write_str("}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_read_and_written() {
        for (text, written) in [
            (r#" { "a" : [ 1 , 2.50, -0 ] , "b":{} } "#, r#"{"a":[1,2.5,0],"b":{}}"#),
            (r#"{"\u0070ercent": 8e1}"#, r#"{"percent":80}"#),
            (r#""\ud83d\ude00\n\u0000""#, r#""😀\n\u0000""#),
            ("[]", "[]"),
            ("null", "null"),
        ] {
            assert_eq!(Json::parse(text).unwrap().to_string(), written, "{text}");
        }
    }

    #[test]
    fn what_could_be_read_in_two_ways_is_refused() {
        for text in [
            r#"{"a":1,"a":2}"#,
            r#"{"a":1,"\u0061":2}"#,
            r#"[{"x":{"a":1,"a":1}}]"#,
            "{a:1}",
            "[1,]",
            "[1 2]",
            "{\"a\":1,}",
            "'a'",
            "01",
            "1.0.0",
            "\"\n\"",
            r#""\ud83d""#,
            r#""\ude00""#,
            r#""\x41""#,
            "\"a",
            "",
            "nulll",
            "{} {}",
            "NaN",
            "/**/1",
            "12345678901234567890",
            r#""\ud83d\u0041""#,
            "\u{feff}1",
        ] {
            assert!(Json::parse(text).is_err(), "{text}");
        }
        assert!(Json::parse(&"[".repeat(1_000_000)).is_err());
    }
}
