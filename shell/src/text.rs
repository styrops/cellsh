//! Escapes and quoting of text.

/// Reads one escape after a backslash at `position`, as in `$'...'`.
/// Returns false if it is not an escape and nothing was read.
pub fn escape(chars: &[char], position: &mut usize, out: &mut Vec<u8>) -> bool {
    let Some(&c) = chars.get(*position) else { return false };
    let number = |start: usize, radix: u32, most: usize| {
        let digits: String =
            chars[start.min(chars.len())..].iter().take(most).take_while(|c| c.is_digit(radix)).collect();
        u32::from_str_radix(&digits, radix).ok().map(|value| (value, start + digits.len()))
    };
    let push_char = |out: &mut Vec<u8>, value: u32| {
        let c = char::from_u32(value).unwrap_or(char::REPLACEMENT_CHARACTER);
        out.extend(c.to_string().bytes());
    };
    let simple = match c {
        'a' => 7,
        'b' => 8,
        'e' | 'E' => 27,
        'f' => 12,
        'n' => b'\n',
        'r' => b'\r',
        't' => b'\t',
        'v' => 11,
        '\\' => b'\\',
        '0'..='7' => {
            let Some((value, end)) = number(*position, 8, 3) else { return false };
            out.push(value as u8);
            *position = end;
            return true;
        }
        'x' => {
            let Some((value, end)) = number(*position + 1, 16, 2) else { return false };
            out.push(value as u8);
            *position = end;
            return true;
        }
        'u' | 'U' => {
            let most = if c == 'u' { 4 } else { 8 };
            let Some((value, end)) = number(*position + 1, 16, most) else { return false };
            push_char(out, value);
            *position = end;
            return true;
        }
        _ => return false,
    };
    out.push(simple);
    *position += 1;
    true
}

/// The inside of `$'...'`.
pub fn ansi_c(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut position = 0;
    while let Some(&c) = chars.get(position) {
        position += 1;
        if c != '\\' {
            out.extend(c.to_string().bytes());
        } else if !escape(&chars, &mut position, &mut out) {
            match chars.get(position) {
                Some(&c @ ('\'' | '"' | '?')) => {
                    out.push(c as u8);
                    position += 1;
                }
                Some('c') if position + 1 < chars.len() => {
                    out.push(chars[position + 1] as u8 & 0x1f);
                    position += 2;
                }
                _ => out.push(b'\\'),
            }
        }
    }
    // A zero byte ends the text, as in Bash.
    if let Some(end) = out.iter().position(|byte| *byte == 0) {
        out.truncate(end);
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn has_control(text: &str) -> bool {
    text.chars().any(char::is_control)
}

fn dollar_quote(text: &str) -> String {
    let mut out = String::from("$'");
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{b}' => out.push_str("\\v"),
            '\u{c}' => out.push_str("\\f"),
            '\u{1b}' => out.push_str("\\E"),
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03o}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// Always in quotes, as in `${name@Q}`.
pub fn quote(text: &str) -> String {
    if has_control(text) { dollar_quote(text) } else { format!("'{}'", text.replace('\'', "'\\''")) }
}

/// In quotes only when needed, as in `set -x`.
pub fn quote_if_needed(text: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "_-./:=@%+,#~".contains(c);
    if !text.is_empty() && text.chars().all(plain) && !text.starts_with(['~', '#']) {
        text.to_string()
    } else {
        quote(text)
    }
}

/// With backslashes, as in `printf %q`.
pub fn quote_backslash(text: &str) -> String {
    if text.is_empty() {
        return "''".to_string();
    }
    if has_control(text) {
        return dollar_quote(text);
    }
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        let special = " \"'\\$`&|;()<>*?[]{}!^,".contains(c) || (i == 0 && "~#".contains(c));
        if special {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// In double quotes, as in `declare -p`.
pub fn quote_double(text: &str) -> String {
    if has_control(text) {
        return dollar_quote(text);
    }
    let mut out = String::from("\"");
    for c in text.chars() {
        if "\"\\$`".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}
