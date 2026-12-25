//! POSIX patterns, as `grep` and `vim` use them.

/// Writes a POSIX pattern, basic or extended, in the syntax of `regex`.
pub fn translate(pattern: &str, extended: bool) -> Result<String, String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut result = String::new();
    let mut at = 0;
    // Whether a new alternative starts here, where `*` is plain.
    let mut start = true;
    while let Some(&c) = chars.get(at) {
        at += 1;
        let mut escaped = false;
        let mut c = c;
        if c == '\\' {
            c = *chars.get(at).ok_or("the pattern ends with a backslash")?;
            at += 1;
            escaped = true;
        }
        let was_start = std::mem::replace(&mut start, false);
        // In a basic pattern these are special with a backslash, in an
        // extended one without.
        if "+?|(){}".contains(c) {
            if escaped == extended {
                result.push('\\');
                result.push(c);
                continue;
            }
            match c {
                '{' => match interval(&chars[at..], extended) {
                    Some((text, length)) if !was_start => {
                        result.push_str(&text);
                        at += length;
                    }
                    _ if extended => result.push_str(r"\{"),
                    _ => return Err(format!("{pattern}: a repetition is not valid")),
                },
                '}' => result.push_str(r"\}"),
                '(' | '|' => {
                    result.push(c);
                    start = true;
                }
                '+' | '?' if was_start => {
                    result.push('\\');
                    result.push(c);
                }
                _ => result.push(c),
            }
            continue;
        }
        if escaped {
            match c {
                'w' | 'W' | 's' | 'S' | 'b' | 'B' | '<' | '>' => {
                    result.push('\\');
                    result.push(c);
                }
                '`' => result.push_str(r"\A"),
                '\'' => result.push_str(r"\z"),
                '1'..='9' => {
                    return Err(format!("{pattern}: back-references such as \\{c} are not supported"));
                }
                _ => result.push_str(&regex::escape(&c.to_string())),
            }
            continue;
        }
        match c {
            '*' if was_start => result.push_str(r"\*"),
            '*' | '.' => result.push(c),
            '^' if extended || was_start => {
                result.push('^');
                start = true;
            }
            '$' if extended || matches!(chars[at..], [] | ['\\', ')' | '|', ..]) => result.push('$'),
            '[' => at += class(&chars[at..], &mut result).ok_or(format!("{pattern}: a `]` is missing"))?,
            _ => result.push_str(&regex::escape(&c.to_string())),
        }
    }
    Ok(result)
}

/// Reads `2,5}`, or `2,5\}` in a basic pattern.
fn interval(chars: &[char], extended: bool) -> Option<(String, usize)> {
    let end = chars.iter().position(|c| *c == '}')?;
    let inside: String = chars[..end].iter().collect();
    let inside = if extended { inside.as_str() } else { inside.strip_suffix('\\')? };
    let is_number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let (low, high) = inside.split_once(',').unwrap_or((inside, inside));
    if !is_number(low) || !is_number(high) || inside.is_empty() || inside == "," {
        return None;
    }
    let low = if low.is_empty() { "0" } else { low };
    let text = if inside.contains(',') { format!("{{{low},{high}}}") } else { format!("{{{low}}}") };
    Some((text, end + 1))
}

/// Copies a class such as `[^a-z[:digit:]]`. A backslash in it is plain.
fn class(chars: &[char], result: &mut String) -> Option<usize> {
    let mut at = 0;
    result.push('[');
    if chars.first() == Some(&'^') {
        result.push('^');
        at += 1;
    }
    let first = at;
    loop {
        let c = *chars.get(at)?;
        if c == ']' && at > first {
            result.push(']');
            return Some(at + 1);
        }
        if c == '[' && chars.get(at + 1) == Some(&':') {
            let length = chars[at + 2..].windows(2).position(|pair| pair == [':', ']'])?;
            result.extend(&chars[at..at + length + 4]);
            at += length + 4;
            continue;
        }
        let is_range = c == '-' && at > first && chars.get(at + 1).is_some_and(|next| *next != ']');
        if !c.is_alphanumeric()
            && !is_range
            && c.is_ascii()
            && !c.is_ascii_whitespace()
            && !c.is_ascii_control()
        {
            result.push('\\');
        }
        result.push(c);
        at += 1;
    }
}
