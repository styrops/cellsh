//! Exact decimal numbers. At most 15 digits, so that a device which reads one
//! as floating point gets the same number, and never one past a limit.

use std::fmt;

const DECIMALS: i32 = 15;
const DIGITS: usize = 15;
const ONE: i128 = 10i128.pow(DECIMALS as u32);

/// Counted in units of 10^-15.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Number(i128);

impl Number {
    /// Reads a number as JSON writes it. `None` if it is not one, is too
    /// large or has too many digits.
    pub fn parse(text: &str) -> Option<Self> {
        let (number, power) = match text.split_once(['e', 'E']) {
            Some((number, power)) => {
                let digits = power.strip_prefix(['+', '-']).unwrap_or(power);
                if !is_digits(digits) || digits.len() > 4 {
                    return None;
                }
                (number, power.parse::<i32>().ok()?)
            }
            None => (text, 0),
        };
        Number::read(number, power)
    }

    /// The same without `e`, as numbers are written in addresses and forms.
    pub fn parse_plain(text: &str) -> Option<Self> {
        Number::read(text, 0)
    }

    fn read(text: &str, power: i32) -> Option<Self> {
        let unsigned = text.strip_prefix('-').unwrap_or(text);
        let (whole, part) = match unsigned.split_once('.') {
            Some((whole, part)) if is_digits(part) => (whole, part),
            Some(_) => return None,
            None => (unsigned, ""),
        };
        if !is_digits(whole) || whole.len() > 1 && whole.starts_with('0') {
            return None;
        }
        let all = format!("{whole}{part}");
        let digits = all.trim_start_matches('0').trim_end_matches('0');
        if digits.is_empty() {
            return Some(Number(0));
        }
        let zeros = all.len() - all.trim_end_matches('0').len();
        let power = i64::from(power) - part.len() as i64 + zeros as i64;
        let fits = digits.len() <= DIGITS
            && power >= -i64::from(DECIMALS)
            && digits.len() as i64 + power <= DIGITS as i64;
        if !fits {
            return None;
        }
        let units = digits.parse::<i128>().ok()? * 10i128.pow((power + i64::from(DECIMALS)) as u32);
        Some(Number(if text.starts_with('-') { -units } else { units }))
    }

    pub fn is_whole(self) -> bool {
        self.0 % ONE == 0
    }

    /// Whether it could have been read.
    fn is_exact(self) -> bool {
        Number::parse(&self.to_string()) == Some(self)
    }

    /// The closest number above it that is easy to read, and below `end`.
    pub(crate) fn just_above(self, end: impl Fn(Number) -> bool) -> Option<Self> {
        self.beside(1, end)
    }

    pub(crate) fn just_below(self, end: impl Fn(Number) -> bool) -> Option<Self> {
        self.beside(-1, end)
    }

    fn beside(self, sign: i128, fits: impl Fn(Number) -> bool) -> Option<Self> {
        let mut step = ONE;
        while step > 0 {
            let near = Number(self.0 + sign * step);
            if fits(near) && near.is_exact() {
                return Some(near);
            }
            step /= 10;
        }
        None
    }

    pub(crate) fn round_up(self) -> Self {
        Number(-(-self.0).div_euclid(ONE) * ONE)
    }

    pub(crate) fn next_whole(self) -> Self {
        Number((self.0.div_euclid(ONE) + 1) * ONE)
    }

    pub(crate) fn round_down(self) -> Self {
        Number(self.0.div_euclid(ONE) * ONE)
    }

    pub(crate) fn previous_whole(self) -> Self {
        Number((-(-self.0).div_euclid(ONE) - 1) * ONE)
    }
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

impl From<i32> for Number {
    fn from(number: i32) -> Self {
        Number(i128::from(number) * ONE)
    }
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let units = self.0.unsigned_abs();
        let one = ONE.unsigned_abs();
        let sign = if self.0 < 0 { "-" } else { "" };
        write!(f, "{sign}{}", units / one)?;
        let part = format!("{:015}", units % one);
        match part.trim_end_matches('0') {
            "" => Ok(()),
            part => write!(f, ".{part}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_exact() {
        for (text, written) in [
            ("80", "80"),
            ("8e1", "80"),
            ("8.0E+1", "80"),
            ("-0", "0"),
            ("0.10", "0.1"),
            ("-1.5e-3", "-0.0015"),
            ("999999999999999", "999999999999999"),
            ("100000000000000", "100000000000000"),
            ("0.000000000000001", "0.000000000000001"),
        ] {
            assert_eq!(Number::parse(text).unwrap().to_string(), written, "{text}");
        }
        assert!(Number::parse("80.0000000000001") > Number::parse("80"));
        for text in [
            "",
            "-",
            "+1",
            "01",
            "1.",
            ".5",
            "1e",
            "1e+",
            "0x10",
            "1 ",
            "NaN",
            "1e99999",
            "1e15",
            "80.00000000000000000001",
            "1234567890123456",
            "٣",
        ] {
            assert_eq!(Number::parse(text), None, "{text}");
        }
        assert_eq!(Number::parse_plain("8e1"), None);
    }

    #[test]
    fn whole_numbers_are_found() {
        let number = |text| Number::parse(text).unwrap();
        for (text, up, next, down, previous) in
            [("1.5", 2, 2, 1, 1), ("-1.5", -1, -1, -2, -2), ("2", 2, 3, 2, 1), ("-2", -2, -1, -2, -3)]
        {
            assert_eq!(number(text).round_up(), up.into(), "{text}");
            assert_eq!(number(text).next_whole(), next.into(), "{text}");
            assert_eq!(number(text).round_down(), down.into(), "{text}");
            assert_eq!(number(text).previous_whole(), previous.into(), "{text}");
        }
    }
}
