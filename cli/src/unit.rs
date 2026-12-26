//! Reads the file of a service, which looks like one for systemd. What this
//! does not know is an error, so nobody relies on a setting that does nothing.

use std::time::Duration;

use crate::repository::Result;

/// Without `RestartSec`.
const RESTART_WAIT: Duration = Duration::from_secs(1);

/// What is there as soon as a cell runs.
const ALWAYS_THERE: [&str; 2] = ["network.target", "network-online.target"];

/// What `WantedBy` can say. Both mean: with the computer.
const TARGETS: [&str; 2] = ["multi-user.target", "default.target"];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Restart {
    #[default]
    No,
    OnFailure,
    OnSuccess,
    Always,
}

impl Restart {
    pub fn is_after(self, went_well: bool) -> bool {
        match self {
            Restart::No => false,
            Restart::OnFailure => !went_well,
            Restart::OnSuccess => went_well,
            Restart::Always => true,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Unit {
    pub description: String,
    /// A line for the shell.
    pub command: String,
    pub restart: Restart,
    pub wait: Duration,
    pub environment: Vec<(String, String)>,
    pub folder: String,
    /// Whether it can start with the computer.
    pub is_wanted: bool,
}

/// A time such as `10`, `500ms` or `1min 30s`.
fn time(text: &str) -> Option<Duration> {
    let mut total = Duration::ZERO;
    let mut rest = text.trim();
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let number: u64 = rest[..digits].parse().ok()?;
        rest = rest[digits..].trim_start();
        let letters = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
        let part = match &rest[..letters] {
            "ms" | "msec" => Duration::from_millis(number),
            unit => {
                let seconds = match unit {
                    "" | "s" | "sec" | "second" | "seconds" => 1,
                    "m" | "min" | "minute" | "minutes" => 60,
                    "h" | "hr" | "hour" | "hours" => 60 * 60,
                    "d" | "day" | "days" => 24 * 60 * 60,
                    _ => return None,
                };
                Duration::from_secs(number.checked_mul(seconds)?)
            }
        };
        total = total.checked_add(part)?;
        rest = rest[letters..].trim_start();
    }
    Some(total)
}

/// Words, where quotes keep spaces together.
fn words(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            _ if quote == Some(c) => quote = None,
            '\\' if quote != Some('\'') => word.get_or_insert_default().push(chars.next()?),
            _ if quote.is_some() => word.get_or_insert_default().push(c),
            '"' | '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            _ if c.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

/// `%` has a meaning in these files. `%%` is the sign itself.
fn percent(text: &str) -> Result<String> {
    let mut parts = text.split("%%");
    if parts.any(|part| part.contains('%')) {
        return Err("names such as %n are not supported. Write %% for the sign itself".to_string());
    }
    Ok(text.replace("%%", "%"))
}

fn variable(word: String) -> Result<(String, String)> {
    let (name, value) = word.split_once('=').unwrap_or_default();
    let is_name = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if is_name {
        Ok((name.to_string(), value.to_string()))
    } else {
        Err(format!("{word:?} is not NAME=VALUE"))
    }
}

pub fn parse(text: &str) -> Result<Unit> {
    let mut unit = Unit {
        description: String::new(),
        command: String::new(),
        restart: Restart::No,
        wait: RESTART_WAIT,
        environment: Vec::new(),
        folder: "/".to_string(),
        is_wanted: false,
    };
    let mut section = String::new();
    let mut lines = text.lines().enumerate();
    while let Some((number, line)) = lines.next() {
        let mut line = line.trim().to_string();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        while let Some(start) = line.strip_suffix('\\') {
            let next = lines.next().map_or("", |(_, next)| next.trim());
            line = format!("{} {next}", start.trim_end());
        }
        let wrong = |what: String| format!("line {}: {what}", number + 1);
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            if !matches!(name, "Unit" | "Service" | "Install") {
                return Err(wrong(format!("there is no section [{name}] here")));
            }
            section = name.to_string();
            continue;
        }
        let (name, value) =
            line.split_once('=').ok_or_else(|| wrong(format!("{line:?} is not NAME=VALUE")))?;
        let (name, value) = (name.trim(), value.trim());
        let only = |known: &[&str]| {
            if value.split_whitespace().all(|word| known.contains(&word)) {
                Ok(())
            } else {
                Err(format!("{name} can only be {} here", known.join(" or ")))
            }
        };
        let mut set = || {
            if value.is_empty() && name != "Environment" {
                return Err(format!("{name} has no value"));
            }
            match (section.as_str(), name) {
                ("Unit", "Description") => unit.description = value.to_string(),
                ("Unit", "Documentation") => {}
                // These wait for nothing, since it is there already.
                ("Unit", "After" | "Wants") => only(&ALWAYS_THERE)?,
                ("Service", "Type") => only(&["simple", "exec"])?,
                ("Service", "StandardOutput" | "StandardError") => only(&["journal"])?,
                ("Service", "ExecStart") if !unit.command.is_empty() => {
                    return Err("there can be one ExecStart only".to_string());
                }
                ("Service", "ExecStart") if value.starts_with(['-', '@', ':', '+', '!', '|']) => {
                    return Err("signs in front of the command are not supported".to_string());
                }
                ("Service", "ExecStart") => unit.command = percent(value)?,
                ("Service", "Restart") => {
                    unit.restart = match value {
                        "no" => Restart::No,
                        "on-failure" => Restart::OnFailure,
                        "on-success" => Restart::OnSuccess,
                        "always" => Restart::Always,
                        _ => return Err("Restart is no, on-failure, on-success or always".to_string()),
                    }
                }
                ("Service", "RestartSec") => {
                    unit.wait = time(value).ok_or(format!("{value:?} is not a time such as 10 or 5min"))?;
                }
                ("Service", "WorkingDirectory") if value.starts_with('/') => {
                    unit.folder = percent(value)?;
                }
                ("Service", "WorkingDirectory") => {
                    return Err("WorkingDirectory has to start with /".to_string());
                }
                // Nothing takes back what was said before.
                ("Service", "Environment") if value.is_empty() => unit.environment.clear(),
                ("Service", "Environment") => {
                    let words = words(&percent(value)?).ok_or("a quote has no end")?;
                    for word in words {
                        unit.environment.push(variable(word)?);
                    }
                }
                ("Install", "WantedBy") => {
                    only(&TARGETS)?;
                    unit.is_wanted = true;
                }
                ("", _) => return Err("a section such as [Service] has to come first".to_string()),
                _ => return Err(format!("{name} is not supported in [{section}]")),
            }
            Ok(())
        };
        set().map_err(wrong)?;
    }
    if unit.command.is_empty() {
        return Err("there is no ExecStart in [Service]".to_string());
    }
    Ok(unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_is_usual() {
        let unit = parse(
            "# Sends\n[Unit]\nDescription=Send measurements\nAfter=network-online.target\n\n[Service]\n\
             Type=simple\nExecStart=/send.sh \\\n  --all 100%%\nRestart = on-failure\nRestartSec=1min 30s\n\
             Environment=\"A=b c\" D=e\nEnvironment=F=\nWorkingDirectory=/data\n[Install]\n\
             WantedBy=multi-user.target\n",
        )
        .unwrap();
        assert_eq!(unit.description, "Send measurements");
        assert_eq!(unit.command, "/send.sh --all 100%");
        assert_eq!((unit.restart, unit.wait), (Restart::OnFailure, Duration::from_secs(90)));
        let environment = [("A", "b c"), ("D", "e"), ("F", "")];
        assert_eq!(unit.environment, environment.map(|(a, b)| (a.to_string(), b.to_string())));
        assert_eq!(unit.folder, "/data");
        assert!(unit.is_wanted);

        let least = parse("[Service]\nExecStart=/a\n").unwrap();
        assert_eq!((least.restart, least.wait), (Restart::No, RESTART_WAIT));
        assert!(!least.is_wanted && least.folder == "/");
    }

    #[test]
    fn says_what_it_does_not_know() {
        for (text, reason) in [
            ("", "no ExecStart"),
            ("ExecStart=/a", "line 1: a section"),
            ("[Timer]", "no section [Timer]"),
            ("[Service]\nExecStart=/a\nUser=root", "line 3: User is not supported in [Service]"),
            ("[Service]\nExecStart=/a\nMemoryMax=1G", "MemoryMax is not supported"),
            ("[Service]\nExecStart=/a\nExecStart=/b", "one ExecStart"),
            ("[Service]\nExecStart=-/a", "signs in front"),
            ("[Service]\nExecStart=/a %n", "%%"),
            ("[Service]\nExecStart=", "has no value"),
            ("[Service]\nType=oneshot", "simple or exec"),
            ("[Service]\nRestart=sometimes", "on-failure"),
            ("[Service]\nRestartSec=soon", "not a time"),
            ("[Service]\nRestartSec=99999999999999999999", "not a time"),
            ("[Service]\nEnvironment=\"A=b", "quote"),
            ("[Service]\nEnvironment=1=b", "NAME=VALUE"),
            ("[Service]\nWorkingDirectory=data", "start with /"),
            ("[Unit]\nRequires=other.service", "not supported"),
            ("[Unit]\nAfter=other.service", "network.target"),
            ("[Install]\nWantedBy=other.target", "multi-user.target"),
            ("[Service]\nwhat", "NAME=VALUE"),
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains(reason), "{text:?}: {error}");
        }
    }

    #[test]
    fn reads_times() {
        let times = [("10", 10_000), ("500ms", 500), ("2 min", 120_000), ("1h 1s", 3_601_000), ("0", 0)];
        for (text, milliseconds) in times {
            assert_eq!(time(text), Some(Duration::from_millis(milliseconds)), "{text}");
        }
        for text in ["", "x", "-1", "1.5", "1 week"] {
            assert_eq!(time(text), None, "{text}");
        }
    }
}
