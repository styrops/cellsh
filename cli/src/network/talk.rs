//! What two cells say to each other in an encrypted connection, and the side
//! that asks. A message and a stream are the same: one who asks, and an
//! answer that may go on.

use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;

use cellsh_membrane::Json;
use cellsh_network::{Channel, Member, connect};

use super::members::{Directory, View};
use crate::internet::{Head, Reply};
use crate::membrane::{number, text, text_of};
use crate::repository::Result;
use crate::session;

/// Whoever is busy says so in this time. After three times as much the
/// connection is taken for lost.
pub const SIGN_OF_LIFE: Duration = Duration::from_secs(5);
pub const PATIENCE: Duration = Duration::from_secs(15);

/// The answers that cellsh itself gives, as in HTTP.
pub const DONE: u16 = 200;
pub const KEPT: u16 = 202;
pub const STOPPED: u16 = 403;
pub const NOTHING: u16 = 404;
pub const OTHER: u16 = 409;
pub const FAILED: u16 = 500;
pub const NOT_NOW: u16 = 503;

pub struct Ask {
    pub method: String,
    /// The box, or empty to only find out whether the cell is there.
    pub place: String,
    pub follow: bool,
    /// The last record of a stream that goes on.
    pub after: u64,
    /// Tells a command from the same one that is sent again.
    pub number: Option<String>,
    /// The IDs of the cells that led to this, without the one that asks.
    pub chain: Vec<String>,
    pub body: Option<Json>,
}

pub enum Said {
    /// The whole answer, or the start of a stream.
    Answer(Outcome),
    /// Something new in a stream, with its number.
    Record(u64, Json),
    /// It takes longer, and nothing is wrong.
    Still,
    /// The connection is old. The stream goes on in another one.
    Again,
    /// The stream is over, since it is not allowed any more.
    Over,
}

/// How something went.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Answer {
        status: u16,
        /// In a word, if cellsh says it.
        reason: String,
        /// Seconds since the content was new.
        age: Option<u64>,
        body: Option<Json>,
    },
    /// It may or may not have been done.
    Unknown,
}

impl Outcome {
    pub fn new(status: u16, reason: &str) -> Self {
        Outcome::Answer { status, reason: reason.to_string(), age: None, body: None }
    }

    pub fn body(status: u16, body: Option<Json>) -> Self {
        Outcome::Answer { status, reason: String::new(), age: None, body }
    }

    pub fn to_json(&self) -> Json {
        let Outcome::Answer { status, reason, age, body } = self else {
            return written(vec![("what", text("unknown"))]);
        };
        let mut fields = vec![("what", text("answer")), ("status", number((*status).into()))];
        if !reason.is_empty() {
            fields.push(("reason", text(reason)));
        }
        fields.extend(age.map(|age| ("age", number(age))));
        fields.extend(body.clone().map(|body| ("body", body)));
        written(fields)
    }

    pub fn from_json(json: &Json) -> Option<Self> {
        match text_of(json, "what")? {
            "unknown" => Some(Outcome::Unknown),
            "answer" => Some(Outcome::Answer {
                status: u16::try_from(count(json, "status")?)
                    .ok()
                    .filter(|status| (200..600).contains(status))?,
                reason: text_of(json, "reason")
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control())
                    .collect(),
                age: count(json, "age"),
                body: json.field("body").cloned(),
            }),
            _ => None,
        }
    }
}

pub fn written(fields: Vec<(&str, Json)>) -> Json {
    Json::Fields(fields.into_iter().map(|(name, value)| (name.to_string(), value)).collect())
}

pub fn count(json: &Json, name: &str) -> Option<u64> {
    json.field(name)?.to_string().parse().ok()
}

pub fn list_of(json: &Json, name: &str) -> Option<Vec<String>> {
    let Some(Json::List(items)) = json.field(name) else { return None };
    let text = |item: &Json| match item {
        Json::Text(text) => Some(text.clone()),
        _ => None,
    };
    items.iter().map(text).collect()
}

pub fn texts(items: &[String]) -> Json {
    Json::List(items.iter().map(text).collect())
}

impl Ask {
    pub fn to_json(&self) -> Json {
        let mut fields =
            vec![("method", text(&self.method)), ("place", text(&self.place)), ("chain", texts(&self.chain))];
        if self.follow {
            fields.push(("after", number(self.after)));
        }
        fields.extend(self.number.as_ref().map(|number| ("number", text(number))));
        fields.extend(self.body.clone().map(|body| ("body", body)));
        written(fields)
    }

    pub fn from_json(json: &Json) -> Option<Self> {
        Some(Ask {
            method: text_of(json, "method")?.to_string(),
            place: text_of(json, "place")?.to_string(),
            follow: json.field("after").is_some(),
            after: count(json, "after").unwrap_or(0),
            number: text_of(json, "number").map(str::to_string),
            chain: list_of(json, "chain")?,
            body: json.field("body").cloned(),
        })
    }
}

impl Said {
    pub fn to_json(&self) -> Json {
        match self {
            Said::Answer(outcome) => outcome.to_json(),
            Said::Record(count, body) => {
                written(vec![("what", text("record")), ("number", number(*count)), ("body", body.clone())])
            }
            Said::Still => written(vec![("what", text("still"))]),
            Said::Again => written(vec![("what", text("again"))]),
            Said::Over => written(vec![("what", text("over"))]),
        }
    }

    fn from_json(json: &Json) -> Option<Self> {
        match text_of(json, "what")? {
            "record" => Some(Said::Record(count(json, "number")?, json.field("body")?.clone())),
            "still" => Some(Said::Still),
            "again" => Some(Said::Again),
            "over" => Some(Said::Over),
            _ => Outcome::from_json(json).map(Said::Answer),
        }
    }
}

pub type Connection = Channel<UnixStream>;

pub fn hear(connection: &mut Connection) -> Result<Said> {
    let said = Json::parse(&connection.receive()?)?;
    Said::from_json(&said).ok_or_else(|| "the other cell says something unknown".to_string())
}

/// Where a cell can be reached. Only the same person can open that folder, and
/// the connection is encrypted anyway.
pub fn socket(id: &str) -> Result<PathBuf> {
    let start = id.get(..24).ok_or("the ID of a cell is not valid")?;
    Ok(session::sockets()?.join(format!("cell-{start}")))
}

fn reach(view: &View, to: &Member) -> Result<Connection> {
    if to.suite != view.own.suite {
        return Err("the other cell has keys of another kind".to_string());
    }
    let failed = |error: std::io::Error| format!("{} cannot be reached: {error}", to.name);
    let stream = UnixStream::connect(socket(&to.id)?).map_err(failed)?;
    stream.set_read_timeout(Some(PATIENCE)).map_err(failed)?;
    stream.set_write_timeout(Some(PATIENCE)).map_err(failed)?;
    connect(stream, to.suite, &view.own.exchange, &to.exchange_key(), &view.own.purpose(&to.id))
}

fn line(json: &Json) -> Vec<u8> {
    format!("{json}\n").into_bytes()
}

type HeadTo = SyncSender<Result<Head>>;
type PartTo = SyncSender<Result<Vec<u8>>>;

/// Asks, and passes on what comes. An error before `is_told` is for the head,
/// and later for the body.
fn talk(
    directory: &Directory,
    to: &str,
    ask: &mut Ask,
    (head, parts): (&HeadTo, &PartTo),
    is_told: &mut bool,
) -> Result<()> {
    let not_reached = |reason: &str| {
        let head = Head { status: NOT_NOW, headers: vec![("reason".to_string(), reason.to_string())] };
        Ok(head)
    };
    loop {
        let found = directory.view().and_then(|view| {
            let member = view.list.named(to).ok_or_else(|| format!("there is no {to} in the network"))?;
            reach(&view, member)
        });
        let mut connection = match found {
            Ok(connection) => connection,
            Err(error) if *is_told => return Err(error),
            // Nothing was asked, so it is certain that nothing was done.
            Err(_) => return head.send(not_reached("not there")).map_err(|_| String::new()),
        };
        connection.send(&ask.to_json().to_string())?;
        loop {
            // Whoever does not listen any more ends this.
            let over = |_| String::new();
            match hear(&mut connection)? {
                Said::Still if *is_told => parts.send(Ok(Vec::new())).map_err(over)?,
                Said::Still => {}
                Said::Again if ask.follow && *is_told => break,
                Said::Record(number, body) if ask.follow && *is_told && number > ask.after => {
                    ask.after = number;
                    parts.send(Ok(line(&body))).map_err(over)?;
                }
                Said::Answer(Outcome::Answer { status, reason, age, body }) if !*is_told => {
                    let mut headers = vec![("content-type".to_string(), "application/json".to_string())];
                    headers.extend((!reason.is_empty()).then(|| ("reason".to_string(), reason)));
                    headers.extend(age.map(|age| ("age".to_string(), age.to_string())));
                    head.send(Ok(Head { status, headers })).map_err(|_| String::new())?;
                    *is_told = true;
                    if let Some(body) = body {
                        parts.send(Ok(line(&body))).map_err(over)?;
                    }
                    if !ask.follow || status != DONE {
                        return Ok(());
                    }
                }
                // The first of a new connection. The program knows it already.
                Said::Answer(Outcome::Answer { status: DONE, .. }) if ask.follow => {}
                Said::Answer(Outcome::Unknown) => {
                    return Err("it is not known whether it was done".to_string());
                }
                Said::Over => return Err("the other cell does not allow it any more".to_string()),
                _ => return Err("the other cell says something that does not belong here".to_string()),
            }
        }
    }
}

/// Sends something that the rules allow to another cell, and does not wait.
pub fn send(directory: &Arc<Directory>, to: &str, mut ask: Ask) -> Result<Reply> {
    let view = directory.view()?;
    super::start()?;
    if view.list.named(to).is_none() {
        return Err(format!("there is no cell {to} in the network {}", view.own.network));
    }
    let (head_to, head) = sync_channel(1);
    let (part_to, body) = sync_channel(4);
    let (directory, to) = (Arc::clone(directory), to.to_string());
    std::thread::Builder::new()
        .spawn(move || {
            let mut is_told = false;
            if let Err(error) = talk(&directory, &to, &mut ask, (&head_to, &part_to), &mut is_told) {
                // Nobody may be there to hear it.
                let _ =
                    if is_told { part_to.send(Err(error)).is_ok() } else { head_to.send(Err(error)).is_ok() };
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(Reply { head, body })
}

pub fn number_of(status: u16) -> Json {
    number(status.into())
}
