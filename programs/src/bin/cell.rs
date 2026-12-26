//! `cell list | msg cell text ... | broadcast text ...`

use std::io::{self, Read, Write};
use std::process::ExitCode;
use std::time::Duration;

use cellsh_cell::http::{Failure, Sent, send};
use cellsh_cell::{command, wait};
use serde_json::Value;

const PROGRAM: programs::Program = programs::Program {
    name: "cell",
    usage: "list               the cells in the network, and what they are there for
       cell msg CELL TEXT ...  ask another cell something and wait for its answer
       cell broadcast TEXT ... ask all others

CELL is a name or the start of an ID. The other cell needs somebody who answers,
such as `nucleus serve`, and the rules on both sides must allow it:

  cell.rules here           allow PUT cell://CELL/message
                              body text up to 4000
                              reply text up to 8000
  nucleus.rules over there  accept PUT THIS_CELL /message
                              body text up to 4000
                              reply text up to 8000
                              answer within 10 minutes
                              at most 20 per hour",
    letters: "+",
    names: &[],
    failure: 2,
};

/// So short that nobody notices who is looked at first.
const LOOK: Duration = Duration::from_millis(5);

/// The start of an ID that is long enough to mean one cell.
const LEAST_OF_ID: usize = 8;

struct Other {
    name: String,
    id: String,
    is_this: bool,
    purpose: String,
}

/// Asks cellsh who is in the network. The error was shown already.
fn others(what: &str) -> Result<Vec<Other>, ExitCode> {
    let failed = |failure: &dyn std::fmt::Display| {
        eprintln!("cell: {failure}");
        ExitCode::FAILURE
    };
    let mut asked = command::jobs(&["cell", what]).map_err(|failure| failed(&failure))?;
    let mut text = String::new();
    asked.read_to_string(&mut text).map_err(|error| failed(&error))?;
    if asked.status() != 0 {
        return Err(failed(&text.trim().trim_start_matches("cellsh: ")));
    }
    let read = |line: &str| {
        let mut parts = line.splitn(4, '\t').map(str::to_string);
        let (name, id) = (parts.next()?, parts.next()?);
        Some(Other { name, id, is_this: parts.next()? == "this", purpose: parts.next()? })
    };
    Ok(text.lines().filter_map(read).collect())
}

fn list(others: &[Other]) -> ExitCode {
    let width = others.iter().map(|other| other.name.chars().count()).max().unwrap_or(0);
    let mut out = io::stdout().lock();
    for Other { name, id, is_this, purpose } in others {
        let own = if *is_this { "(this cell) " } else { "" };
        let line = format!("{name:<width$}  {}  {own}{purpose}", &id[..id.len().min(12)]);
        if let Err(error) = writeln!(out, "{}", line.trim_end()) {
            return PROGRAM.cannot_write(&error);
        }
    }
    PROGRAM.end(out, 0)
}

fn ask(name: &str, text: &str) -> Result<Sent, String> {
    let headers = [("content-type".to_string(), "application/json".to_string())];
    let body = Value::from(text).to_string();
    send("PUT", &format!("cell://{name}/message"), &headers, body.as_bytes()).map_err(|failure| match failure
    {
        Failure::Stopped => "the rules of this cell do not allow a message there".to_string(),
        failure => failure.to_string(),
    })
}

/// What the other cell answers. The error says whether something was done.
fn answer(sent: Sent) -> Result<String, String> {
    const UNCLEAR: &str = "no answer. It is not known whether it did something";
    let mut answer = sent.answer().map_err(|_| UNCLEAR.to_string())?;
    let mut body = String::new();
    answer.body.read_to_string(&mut body).map_err(|_| UNCLEAR.to_string())?;
    let said = match serde_json::from_str(&body) {
        Ok(Value::String(text)) => text,
        Ok(Value::Null) => "[the rules do not let the answer through]".to_string(),
        _ => body.trim().to_string(),
    };
    match (answer.status, answer.header("reason")) {
        (200, _) => Ok(said),
        (403, None) => Err("it does not accept messages from here".to_string()),
        (_, Some("busy")) => Err("it is busy with another message, and did not get this one".to_string()),
        (_, Some("nobody there")) => Err("nobody there answers messages".to_string()),
        (_, Some("not there")) => Err("the cell cannot be reached".to_string()),
        (_, Some(reason)) => Err(reason.to_string()),
        (status, None) if said.is_empty() => Err(format!("it failed with {status}")),
        (_, None) => Err(said),
    }
}

fn message(others: &[Other], to: &str, text: &str) -> ExitCode {
    let is_meant = |other: &&Other| other.name == to || to.len() >= LEAST_OF_ID && other.id.starts_with(to);
    let found: Vec<&Other> = others.iter().filter(is_meant).collect();
    let [other] = found.as_slice() else {
        eprintln!("cell: there is no {to} in the network. `cell list` shows who is there");
        return ExitCode::FAILURE;
    };
    if other.is_this {
        eprintln!("cell: {to} is this cell");
        return ExitCode::FAILURE;
    }
    match ask(&other.name, text).and_then(answer) {
        Ok(said) => match writeln!(io::stdout(), "{said}") {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => PROGRAM.cannot_write(&error),
        },
        Err(error) => {
            eprintln!("cell: {}: {error}", other.name);
            ExitCode::FAILURE
        }
    }
}

/// Asks all at the same time, and shows each answer when it is there.
fn broadcast(others: &[Other], text: &str) -> ExitCode {
    let mut waiting = Vec::new();
    let mut count = 0;
    let mut show = |name: &str, went: Result<String, String>| {
        let shown = match went {
            Ok(said) => {
                count += 1;
                writeln!(io::stdout(), "{name}: {}", said.replace('\n', "\n  "))
            }
            Err(error) => writeln!(io::stderr(), "cell: {name}: {error}"),
        };
        // What nobody reads is no reason to forget the others.
        let _ = shown;
    };
    for other in others.iter().filter(|other| !other.is_this) {
        match ask(&other.name, text) {
            Ok(sent) => waiting.push((&other.name, sent)),
            Err(error) => show(&other.name, Err(error)),
        }
    }
    while !waiting.is_empty() {
        let mut still = Vec::new();
        for (name, sent) in waiting {
            if wait(Some(&sent), LOOK).other {
                show(name, answer(sent));
            } else {
                still.push((name, sent));
            }
        }
        waiting = still;
    }
    if count > 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    let words: Vec<&str> = args.rest.iter().map(String::as_str).collect();
    let what = match words.as_slice() {
        ["list"] | ["msg", _, _, ..] => "list",
        ["broadcast", _, ..] => "all",
        _ => {
            return PROGRAM
                .wrong("list, msg with a cell and a text, or broadcast with a text has to be given");
        }
    };
    let others = match others(what) {
        Ok(others) => others,
        Err(code) => return code,
    };
    match words.as_slice() {
        ["msg", to, text @ ..] => message(&others, to, &text.join(" ")),
        ["broadcast", text @ ..] => broadcast(&others, &text.join(" ")),
        _ => list(&others),
    }
}
