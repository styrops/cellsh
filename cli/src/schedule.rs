//! When a cell runs something by itself. The lines are those of cron:
//! minute, hour, day of the month, month, day of the week, and a command.
//! `at most 5 minutes` below a line ends the command after that time.

use std::time::Duration;

use jiff::{ToSpan, ZonedDateTime};

use crate::repository::Result;

/// For a command without a time of its own.
const USUAL_LIMIT: Duration = Duration::from_secs(60 * 60);

/// Within this many days everything happens that ever does: 29 February is
/// away for eight years around 2100.
const DAYS: i64 = 366 * 8 + 2;

const MONTHS: [&str; 12] =
    ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const WEEK: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

const SHORT: [(&str, &str); 5] = [
    ("@hourly", "0 * * * *"),
    ("@daily", "0 0 * * *"),
    ("@weekly", "0 0 * * 0"),
    ("@monthly", "0 0 1 * *"),
    ("@yearly", "0 0 1 1 *"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    /// The time as it was written.
    pub when: String,
    pub command: String,
    pub limit: Duration,
    times: Times,
}

/// A bit for each number that counts.
#[derive(Clone, Debug, PartialEq)]
struct Times {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    week: u64,
    /// If both kinds of day are given, one of them is enough, as in cron.
    either_day: bool,
}

fn has(bits: u64, number: i8) -> bool {
    bits & (1 << number) != 0
}

/// One of the five parts, such as `*/10`, `1-5` or `mon,thu`.
fn part(text: &str, what: &str, (low, high): (u32, u32), names: &[&str]) -> Result<u64> {
    let wrong = || format!("\"{text}\" is not {what}, which is {low} to {high}");
    let number = |text: &str| {
        let name = names.iter().position(|name| name.eq_ignore_ascii_case(text));
        let number = match name {
            Some(place) => place as u32 + if names.len() == MONTHS.len() { 1 } else { 0 },
            None if text.bytes().all(|byte| byte.is_ascii_digit()) => text.parse().map_err(|_| wrong())?,
            None => return Err(wrong()),
        };
        if (low..=high).contains(&number) { Ok(number) } else { Err(wrong()) }
    };
    let mut bits = 0;
    for item in text.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => {
                let step: u32 =
                    step.parse().ok().filter(|step| (1..=high).contains(step)).ok_or_else(wrong)?;
                (range, Some(step))
            }
            None => (item, None),
        };
        let (first, last) = match range.split_once('-') {
            _ if range == "*" => (low, high),
            Some((first, last)) => (number(first)?, number(last)?),
            None if step.is_some() => (number(range)?, high),
            None => (number(range)?, number(range)?),
        };
        if first > last {
            return Err(wrong());
        }
        (first..=last).step_by(step.unwrap_or(1) as usize).for_each(|number| bits |= 1 << number);
    }
    Ok(bits)
}

impl Times {
    fn parse(when: &str) -> Result<Self> {
        let parts: Vec<&str> = when.split_whitespace().collect();
        let [minutes, hours, days, months, week] = parts.as_slice() else {
            return Err("write five parts and a command, such as: */10 * * * * /check.sh".to_string());
        };
        let mut on = part(week, "a day of the week", (0, 7), &WEEK)?;
        // Sunday is both 0 and 7.
        on |= on >> 7 & 1;
        Ok(Times {
            minutes: part(minutes, "a minute", (0, 59), &[])?,
            hours: part(hours, "an hour", (0, 23), &[])?,
            days: part(days, "a day of the month", (1, 31), &[])?,
            months: part(months, "a month", (1, 12), &MONTHS)?,
            week: on,
            either_day: !days.starts_with('*') && !week.starts_with('*'),
        })
    }
}

impl Job {
    /// The first time after this one. An hour that is there twice, when the
    /// clocks are set back, only counts once, and one that is left out does
    /// not count.
    pub fn next(&self, after: &ZonedDateTime) -> Option<ZonedDateTime> {
        let times = &self.times;
        for days in 0..DAYS {
            let date = after.date().checked_add(days.days()).ok()?;
            let day = has(times.days, date.day());
            let week = has(times.week, date.weekday().to_sunday_zero_offset());
            let is_day = if times.either_day { day || week } else { day && week };
            if !is_day || !has(times.months, date.month()) {
                continue;
            }
            for hour in (0..24).filter(|hour| has(times.hours, *hour)) {
                for minute in (0..60).filter(|minute| has(times.minutes, *minute)) {
                    let time = date.at(hour, minute, 0, 0);
                    let found = time.to_zoned_datetime(after.time_zone().clone()).ok()?;
                    if found.datetime() == time && found > *after {
                        return Some(found);
                    }
                }
            }
        }
        None
    }

    /// Whether it runs in the minute that begins now.
    pub fn is_now(&self, minute: &ZonedDateTime) -> bool {
        minute.checked_sub(1.second()).is_ok_and(|before| self.next(&before).as_ref() == Some(minute))
    }
}

fn limit(text: &str) -> Option<Duration> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let ["at", "most", number, unit] = words.as_slice() else { return None };
    let seconds: u64 = match *unit {
        "second" | "seconds" => 1,
        "minute" | "minutes" => 60,
        "hour" | "hours" => 60 * 60,
        _ => return None,
    };
    let number: u64 = number.parse().ok().filter(|number| (1..=100_000).contains(number))?;
    Some(Duration::from_secs(number * seconds))
}

/// Reads a schedule. The error is for a person, with the line.
pub fn parse(text: &str) -> Result<Vec<Job>> {
    let mut jobs: Vec<Job> = Vec::new();
    let mut has_limit = false;
    for (number, line) in text.lines().enumerate() {
        let wrong = |error: String| format!("schedule, line {}: {error}", number + 1);
        let start = line.trim();
        if start.is_empty() || start.starts_with('#') {
            continue;
        }
        if line.starts_with([' ', '\t']) && start.starts_with("at most") {
            let limit = limit(start).ok_or_else(|| wrong("write it as: at most 5 minutes".to_string()))?;
            match jobs.last_mut() {
                Some(job) if !has_limit => job.limit = limit,
                _ => return Err(wrong("this line belongs to nothing".to_string())),
            }
            has_limit = true;
            continue;
        }
        let count = if start.starts_with('@') { 1 } else { 5 };
        let mut rest = start;
        for _ in 0..count {
            rest = rest.trim_start().split_once([' ', '\t']).map_or("", |(_, rest)| rest);
        }
        let when = start[..start.len() - rest.len()].trim_end().to_string();
        let command = rest.trim().to_string();
        let times = match SHORT.iter().find(|(name, _)| *name == when) {
            Some((_, times)) => times,
            None if when.starts_with('@') => {
                return Err(wrong(format!("\"{when}\" is not known. There is @hourly, @daily and @weekly")));
            }
            None => when.as_str(),
        };
        let times = Times::parse(times).map_err(wrong)?;
        if command.is_empty() {
            return Err(wrong("the command is missing".to_string()));
        }
        jobs.push(Job { when, command, limit: USUAL_LIMIT, times });
        has_limit = false;
    }
    Ok(jobs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(line: &str, after: &str, count: usize) -> Vec<String> {
        let jobs = parse(&format!("{line} x")).unwrap();
        let mut time: ZonedDateTime = after.parse().unwrap();
        let mut found = Vec::new();
        while found.len() < count
            && let Some(next) = jobs[0].next(&time)
        {
            found.push(next.strftime("%Y-%m-%d %H:%M %z").to_string());
            time = next;
        }
        found
    }

    #[test]
    fn times_are_those_of_cron() {
        let friday = "2026-12-25T15:07:30+01:00[Europe/Stockholm]";
        let is = |line: &str, expected: &[&str]| {
            assert_eq!(next(line, friday, expected.len()), expected, "{line}");
        };
        is("*/10 * * * *", &["2026-12-25 15:10 +0100", "2026-12-25 15:20 +0100"]);
        is("5-50/20 15 * * *", &["2026-12-25 15:25 +0100", "2026-12-25 15:45 +0100"]);
        is("0 6 * * mon", &["2026-12-28 06:00 +0100", "2027-01-04 06:00 +0100"]);
        is("0 6 * * 7", &["2026-12-27 06:00 +0100"]);
        is("0 0 1 jan,Mar *", &["2027-01-01 00:00 +0100", "2027-03-01 00:00 +0100"]);
        // One kind of day is enough if both are there.
        is("0 0 28 * sat", &["2026-12-26 00:00 +0100", "2026-12-28 00:00 +0100"]);
        is("@daily", &["2026-12-26 00:00 +0100"]);
        is("0 0 29 2 *", &["2028-02-29 00:00 +0100"]);
        assert!(next("0 0 31 2 *", friday, 1).is_empty());
    }

    #[test]
    fn changed_clocks_repeat_nothing() {
        let spring = "2026-03-29T01:00:00+01:00[Europe/Stockholm]";
        assert_eq!(next("30 2 * * *", spring, 1), ["2026-03-30 02:30 +0200"]);
        let autumn = "2026-10-25T01:00:00+02:00[Europe/Stockholm]";
        assert_eq!(next("30 2 * * *", autumn, 2), ["2026-10-25 02:30 +0200", "2026-10-26 02:30 +0100"]);
        let second: ZonedDateTime = "2026-10-25T02:30:00+01:00[Europe/Stockholm]".parse().unwrap();
        let job = &parse("30 2 * * * x").unwrap()[0];
        assert!(!job.is_now(&second));
        let first: ZonedDateTime = "2026-10-25T02:30:00+02:00[Europe/Stockholm]".parse().unwrap();
        assert!(job.is_now(&first));
    }

    #[test]
    fn commands_and_limits() {
        let jobs =
            parse("# all\n*/5 *  * * *\techo  a   b # c\n  at most 5 minutes\n\n@hourly ls\n").unwrap();
        assert_eq!((jobs[0].when.as_str(), jobs[0].command.as_str()), ("*/5 *  * * *", "echo  a   b # c"));
        assert_eq!(jobs[0].limit, Duration::from_secs(300));
        assert_eq!((jobs[1].when.as_str(), jobs[1].command.as_str()), ("@hourly", "ls"));
        assert_eq!(jobs[1].limit, USUAL_LIMIT);
    }

    #[test]
    fn mistakes_have_a_line() {
        for (text, error) in [
            ("60 * * * * x", "line 1: \"60\" is not a minute, which is 0 to 59"),
            ("* * 0 * * x", "is not a day of the month"),
            ("* * * * fri-mon x", "is not a day of the week"),
            ("*/0 * * * * x", "is not a minute"),
            ("+5 * * * * x", "is not a minute"),
            ("* * * *", "write five parts"),
            ("MAILTO=me", "write five parts"),
            ("\n* * * * *", "line 2: the command is missing"),
            ("@reboot x", "\"@reboot\" is not known"),
            ("  at most 5 minutes", "belongs to nothing"),
            ("@daily x\n  at most 5 days", "write it as"),
            ("@daily x\n  at most 1 hour\n  at most 1 hour", "line 3: this line belongs to nothing"),
        ] {
            let found = parse(text).unwrap_err();
            assert!(found.contains(error), "{text:?}: {found}");
        }
    }
}
