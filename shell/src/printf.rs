//! The `printf` command.

use crate::exec::{Shell, Status};
use crate::text::{escape, quote_backslash};
use crate::variables::Place;

#[derive(Default)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    zero: bool,
    alternative: bool,
    width: usize,
    precision: Option<usize>,
}

impl Spec {
    fn pad(&self, text: &str, zeros: bool) -> String {
        let missing = self.width.saturating_sub(text.len());
        if self.left {
            format!("{text}{}", " ".repeat(missing))
        } else if zeros && self.zero {
            let sign = usize::from(text.starts_with(['-', '+', ' ']));
            let prefix = if text[sign..].starts_with("0x") || text[sign..].starts_with("0X") { 2 } else { 0 };
            let (start, rest) = text.split_at(sign + prefix);
            format!("{start}{}{rest}", "0".repeat(missing))
        } else {
            format!("{}{text}", " ".repeat(missing))
        }
    }

    /// Counts bytes, not characters, as Bash 5.2 does.
    fn pad_bytes(&self, bytes: &[u8]) -> Vec<u8> {
        let bytes = &bytes[..bytes.len().min(self.precision.unwrap_or(usize::MAX))];
        let blanks = vec![b' '; self.width.saturating_sub(bytes.len())];
        if self.left { [bytes, &blanks].concat() } else { [&blanks, bytes].concat() }
    }

    fn sign(&self, negative: bool) -> &'static str {
        match (negative, self.plus, self.space) {
            (true, _, _) => "-",
            (_, true, _) => "+",
            (_, _, true) => " ",
            _ => "",
        }
    }

    fn integer(&self, digits: String, negative: bool, prefix: &str) -> String {
        let least = self.precision.unwrap_or(1);
        let digits = if digits == "0" && least == 0 { String::new() } else { digits };
        let zeros = "0".repeat(least.saturating_sub(digits.len()));
        let text = format!("{}{prefix}{zeros}{digits}", self.sign(negative));
        self.pad(&text, self.precision.is_none())
    }
}

impl Shell {
    pub fn printf(&mut self, args: &[String]) -> Status {
        let mut args = args;
        let mut target = None;
        if let [flag, name, rest @ ..] = args
            && flag == "-v"
        {
            target = Some(name.clone());
            args = rest;
        }
        if args.first().is_some_and(|arg| arg == "--") {
            args = &args[1..];
        }
        let [format, values @ ..] = args else {
            self.report("printf: usage: printf [-v var] format [arguments]");
            return Ok(2);
        };
        let format: Vec<char> = format.chars().collect();
        let mut out = Vec::new();
        let mut status = 0;
        let mut rest = values;
        loop {
            let before = rest.len();
            let go_on = match self.format(&format, &mut rest, &mut out, &mut status) {
                Ok(go_on) => go_on,
                Err(message) => {
                    self.report(&format!("printf: {message}"));
                    status = 1;
                    false
                }
            };
            // The format repeats until all arguments are used.
            if !go_on || rest.is_empty() || rest.len() == before {
                break;
            }
        }
        let Some(target) = target else {
            let written = self.print(&out)?;
            return Ok(status.max(written));
        };
        let text = String::from_utf8_lossy(&out).into_owned();
        let place = match target.strip_suffix(']').and_then(|target| target.split_once('[')) {
            Some((name, index)) => {
                let name = self.resolve(name);
                let index = Some(self.key(&name, index)?);
                Place { name, index }
            }
            None if self.check_name(&target) => Place { name: target, index: None },
            None => return Ok(2),
        };
        self.write_place(&place, &text, false)?;
        Ok(status)
    }

    /// One pass over the format. False if `\c` ended all output.
    fn format(
        &mut self,
        format: &[char],
        values: &mut &[String],
        out: &mut Vec<u8>,
        status: &mut i32,
    ) -> Result<bool, String> {
        let mut position = 0;
        while let Some(&c) = format.get(position) {
            position += 1;
            if c == '\\' {
                if let Some(c @ ('"' | '\'' | '?')) = format.get(position) {
                    out.push(*c as u8);
                    position += 1;
                } else if !escape(format, &mut position, out) {
                    out.push(b'\\');
                }
                continue;
            }
            if c != '%' {
                out.extend(c.to_string().bytes());
                continue;
            }
            if format.get(position) == Some(&'%') {
                out.push(b'%');
                position += 1;
                continue;
            }

            let mut spec = Spec::default();
            while let Some(flag) = format.get(position) {
                match flag {
                    '-' => spec.left = true,
                    '+' => spec.plus = true,
                    ' ' => spec.space = true,
                    '0' => spec.zero = true,
                    '#' => spec.alternative = true,
                    _ => break,
                }
                position += 1;
            }
            let mut size = |shell: &mut Self, position: &mut usize| {
                if format.get(*position) == Some(&'*') {
                    *position += 1;
                    let value = next(values).unwrap_or_default();
                    return shell.integer(&value, status);
                }
                let mut size = 0i64;
                while let Some(digit) = format.get(*position).and_then(|c| c.to_digit(10)) {
                    size = size.saturating_mul(10).saturating_add(i64::from(digit));
                    *position += 1;
                }
                size
            };
            const MAX_SIZE: i64 = 1_000_000;
            let width = size(self, &mut position);
            spec.left |= width < 0;
            spec.width = width.abs().min(MAX_SIZE) as usize;
            if format.get(position) == Some(&'.') {
                position += 1;
                let precision = size(self, &mut position);
                spec.precision = (precision >= 0).then_some(precision.min(MAX_SIZE) as usize);
            }
            if format.get(position) == Some(&'(') {
                let end = format[position..].iter().position(|c| *c == ')');
                let Some(end) = end.filter(|end| format.get(position + end + 1) == Some(&'T')) else {
                    return Err("`(': invalid time format".to_string());
                };
                let time: String = format[position + 1..position + end].iter().collect();
                position += end + 2;
                let seconds = match next(values) {
                    Some(value) if value != "-1" && value != "-2" => self.integer(&value, status),
                    _ => self.host.now().as_secs() as i64,
                };
                out.extend(spec.pad(&time_text(&time, seconds)?, false).bytes());
                continue;
            }
            while matches!(format.get(position), Some('l' | 'h' | 'j' | 'z' | 'q'))
                && format.get(position + 1).is_some_and(char::is_ascii_alphabetic)
            {
                position += 1;
            }
            let Some(kind) = format.get(position) else {
                return Err("`%': missing format character".to_string());
            };
            position += 1;
            let value = next(values);
            let text = match kind {
                's' | 'b' | 'q' | 'Q' => {
                    let value = value.unwrap_or_default();
                    let mut ends = false;
                    let bytes = match kind {
                        'b' => {
                            let (bytes, stop) = unescape(&value);
                            ends = stop;
                            bytes
                        }
                        's' => value.into_bytes(),
                        _ => quote_backslash(&value).into_bytes(),
                    };
                    out.extend(spec.pad_bytes(&bytes));
                    if ends {
                        return Ok(false);
                    }
                    continue;
                }
                'c' => {
                    let value = value.unwrap_or_default();
                    spec.precision = Some(1);
                    out.extend(spec.pad_bytes(value.as_bytes()));
                    continue;
                }
                'd' | 'i' => {
                    let number = self.integer(&value.unwrap_or_default(), status);
                    spec.integer(number.unsigned_abs().to_string(), number < 0, "")
                }
                'u' | 'o' | 'x' | 'X' => {
                    let number = self.integer(&value.unwrap_or_default(), status) as u64;
                    spec.plus = false;
                    spec.space = false;
                    let marked = spec.alternative && number != 0;
                    match kind {
                        'u' => spec.integer(number.to_string(), false, ""),
                        'o' => spec.integer(format!("{number:o}"), false, if marked { "0" } else { "" }),
                        'x' => spec.integer(format!("{number:x}"), false, if marked { "0x" } else { "" }),
                        _ => spec.integer(format!("{number:X}"), false, if marked { "0X" } else { "" }),
                    }
                }
                'f' | 'F' | 'e' | 'E' | 'g' | 'G' => {
                    let value = value.unwrap_or_default();
                    let number = match value.trim() {
                        "" => 0.0,
                        text => match text.parse::<f64>() {
                            Ok(number) => number,
                            Err(_) => self.integer(text, status) as f64,
                        },
                    };
                    let digits = float(number.abs(), *kind, spec.precision.unwrap_or(6), spec.alternative);
                    let text = format!("{}{digits}", spec.sign(number.is_sign_negative()));
                    spec.pad(&text, number.is_finite())
                }
                _ => return Err(format!("`{kind}': invalid format character")),
            };
            out.extend(text.bytes());
        }
        Ok(true)
    }

    fn integer(&mut self, text: &str, status: &mut i32) -> i64 {
        let text = text.trim_start();
        if let Some(c) = text.strip_prefix(['\'', '"']) {
            return c.chars().next().map_or(0, |c| c as i64);
        }
        let (negative, digits) = match text.strip_prefix('-') {
            Some(digits) => (true, digits),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        let (radix, digits) = if let Some(digits) = digits.strip_prefix("0x").or(digits.strip_prefix("0X")) {
            (16, digits)
        } else if digits.len() > 1 && digits.starts_with('0') {
            (8, &digits[1..])
        } else {
            (10, digits)
        };
        let end = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
        if end < digits.len() || (digits.is_empty() && !text.is_empty()) {
            self.report(&format!("printf: {text}: invalid number"));
            *status = 1;
        }
        let number =
            if end == 0 { 0 } else { u64::from_str_radix(&digits[..end], radix).unwrap_or(u64::MAX) };
        if negative { (number as i64).wrapping_neg() } else { number as i64 }
    }
}

fn next(values: &mut &[String]) -> Option<String> {
    let (first, rest) = values.split_first()?;
    *values = rest;
    Some(first.clone())
}

/// For `%b`. The second value tells whether `\c` ended all output.
fn unescape(text: &str) -> (Vec<u8>, bool) {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut position = 0;
    while let Some(&c) = chars.get(position) {
        position += 1;
        if c != '\\' {
            out.extend(c.to_string().bytes());
        } else if chars.get(position) == Some(&'c') {
            return (out, true);
        } else {
            // Here octal numbers may have an extra zero, as in `\0101`.
            let octal =
                chars.get(position) == Some(&'0') && chars.get(position + 1).is_some_and(|c| c.is_digit(8));
            position += usize::from(octal);
            if !escape(&chars, &mut position, &mut out) {
                out.push(b'\\');
            }
        }
    }
    (out, false)
}

fn float(number: f64, kind: char, precision: usize, alternative: bool) -> String {
    let upper = kind.is_uppercase();
    // The most that Rust can format.
    let precision = precision.min(usize::from(u16::MAX));
    let exponent = |precision: usize| {
        let text = format!("{number:.precision$e}");
        let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
        let (sign, power) = match power.strip_prefix('-') {
            Some(power) => ('-', power),
            None => ('+', power),
        };
        (digits.to_string(), format!("e{sign}{power:0>2}"))
    };
    let text = if number.is_nan() {
        "nan".to_string()
    } else if number.is_infinite() {
        "inf".to_string()
    } else {
        match kind.to_ascii_lowercase() {
            'f' => format!("{number:.precision$}"),
            'e' => {
                let (digits, power) = exponent(precision);
                digits + &power
            }
            _ => {
                let precision = precision.max(1);
                let (digits, power) = exponent(precision - 1);
                let value: i64 = power[1..].parse().unwrap_or(0);
                let trim = |text: String| {
                    if alternative || !text.contains('.') {
                        text
                    } else {
                        text.trim_end_matches('0').trim_end_matches('.').to_string()
                    }
                };
                if value < -4 || value >= precision as i64 {
                    trim(digits) + &power
                } else {
                    let decimals = (precision as i64 - 1 - value) as usize;
                    trim(format!("{number:.decimals$}"))
                }
            }
        }
    };
    if upper { text.to_uppercase() } else { text }
}

/// For `%(...)T` and `date`, always in universal time.
pub fn time_text(format: &str, seconds: i64) -> Result<String, String> {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let days = seconds.div_euclid(86400);
    let time = seconds.rem_euclid(86400);
    let (hour, minute, second) = (time / 3600, time / 60 % 60, time % 60);
    // Days are counted from March, so that a leap day comes last.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let weekday = DAYS[(days + 4).rem_euclid(7) as usize];
    let month_name = MONTHS[month as usize - 1];

    let format = if format.is_empty() { "%H:%M:%S" } else { format };
    let mut out = String::new();
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        // `%-d` is a number without anything in front of it.
        let is_bare = chars.clone().next() == Some('-');
        if is_bare {
            chars.next();
        }
        let Some(kind) = chars.next() else { return Err("`%': invalid time format".to_string()) };
        let text = match kind {
            'Y' => year.to_string(),
            'y' => format!("{:02}", year.rem_euclid(100)),
            'm' => format!("{month:02}"),
            'd' => format!("{day:02}"),
            'e' => format!("{day:2}"),
            'H' => format!("{hour:02}"),
            'I' => format!("{:02}", (hour + 11) % 12 + 1),
            'M' => format!("{minute:02}"),
            'S' => format!("{second:02}"),
            'p' => if hour < 12 { "AM" } else { "PM" }.to_string(),
            'F' => format!("{year}-{month:02}-{day:02}"),
            'T' => format!("{hour:02}:{minute:02}:{second:02}"),
            'R' => format!("{hour:02}:{minute:02}"),
            'a' => weekday[..3].to_string(),
            'A' => weekday.to_string(),
            'b' | 'h' => month_name[..3].to_string(),
            'B' => month_name.to_string(),
            's' => seconds.to_string(),
            'z' => "+0000".to_string(),
            'Z' => "UTC".to_string(),
            'n' => "\n".to_string(),
            't' => "\t".to_string(),
            '%' => "%".to_string(),
            other => return Err(format!("`%{other}': this time format is not supported yet")),
        };
        let bare = text.trim_start_matches(['0', ' ']);
        out.push_str(match bare {
            _ if !is_bare || !"demyHIMS".contains(kind) => &text,
            "" => "0",
            bare => bare,
        });
    }
    Ok(out)
}
