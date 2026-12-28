//! Answers for the cells of this computer that are in a network. One process
//! in the background does it. It holds the keys, checks what comes in with
//! the rules of the cell, keeps what waits, and starts commands. The programs
//! in a cell reach it through their session.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use cellsh_bank::hex;
use cellsh_membrane::{Accept, Body, Json, Keep, NUMBER, Request, Rule, Run, Scheme, Url, receive};
use cellsh_network::{MAX_RECORD, Member, accept};
use sha2::{Digest, Sha256};

use super::boxes::{Before, Boxes, Item, Line, expire, put};
use super::members::{Directory, Membership, at};
use super::talk::{
    Ask, Connection, DONE, FAILED, KEPT, NOT_NOW, NOTHING, OTHER, Outcome, PATIENCE, SIGN_OF_LIFE, STOPPED,
    Said, count, socket, texts, written,
};
use super::{CHAIN, WITH, control};
use crate::cells;
use crate::membrane::{Current, Log, entry, log_folder, milliseconds, number, text, text_of};
use crate::repository::Result;
use crate::started::{DEPTH, itself};
use crate::up;

/// How many cells can take part in something that leads to something else.
const MAX_CHAIN: usize = 3;

/// How long a program may be away between two commands.
const GRACE: Duration = Duration::from_secs(2);

/// How often to look for what nobody tells: a rule or a list that changed, or
/// a program that ended.
const LOOK: Duration = Duration::from_millis(200);

/// After this a stream gets new keys.
const OLD: Duration = Duration::from_hours(1);

/// How many connections a cell has at the same time.
const MAX_CONNECTIONS: usize = 200;

/// How much of what a command says of its errors is in the log.
const MAX_ERRORS: u64 = 1000;

/// A cell that this answers for.
struct Served {
    name: String,
    id: String,
    directory: Directory,
    rules: Current,
    boxes: Mutex<Boxes>,
    /// Something in the boxes is new.
    changed: Condvar,
    log: Log,
    /// Tells what arrived apart, together with the time.
    count: AtomicU64,
    connections: AtomicUsize,
    is_gone: AtomicBool,
}

/// How a command went, and what it wrote as its errors.
struct Went {
    outcome: Outcome,
    errors: String,
}

fn stop(child: &mut Child) {
    let group = rustix::process::Pid::from_child(child);
    for signal in [rustix::process::Signal::TERM, rustix::process::Signal::KILL] {
        // It may have ended by itself.
        let _ = rustix::process::kill_process_group(group, signal);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Reads up to `most` bytes, and the rest without keeping it.
fn reader(mut from: impl Read + Send + 'static, most: u64) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let _ = from.by_ref().take(most).read_to_end(&mut kept);
        let _ = std::io::copy(&mut from, &mut std::io::sink());
        kept
    })
}

/// Runs a command in a cell, for something that came from another one. The
/// content is only its input, and never part of the command.
fn run(cell: &str, run: &Run, item: &Item, seconds: u64, alive: &mut dyn FnMut()) -> Went {
    let failed = |error: std::io::Error| Went {
        outcome: Outcome::new(NOT_NOW, "not started"),
        errors: format!("it cannot be started: {error}"),
    };
    let mut command = match itself() {
        Ok(command) => command,
        Err(error) => return failed(error),
    };
    command
        .args([cell, "-c", &run.line, "cellsh", &item.from])
        .env(DEPTH, "1")
        .env(WITH, run.with.join(","))
        .env(CHAIN, item.chain.join(","))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return failed(error),
    };
    let input = item.body.as_ref().map_or(String::new(), |body| format!("{body}\n"));
    if let Some(mut to) = child.stdin.take() {
        // It may end before it read everything.
        std::thread::spawn(move || drop(to.write_all(input.as_bytes())));
    }
    let output = child.stdout.take().map(|from| reader(from, MAX_RECORD as u64 + 1));
    let errors = child.stderr.take().map(|from| reader(from, MAX_ERRORS));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if start.elapsed() < Duration::from_secs(seconds) => {
                alive();
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                stop(&mut child);
                break None;
            }
        }
    };
    let of = |thread: Option<std::thread::JoinHandle<Vec<u8>>>| {
        let bytes = thread.and_then(|thread| thread.join().ok()).unwrap_or_default();
        String::from_utf8_lossy(&bytes).trim().to_string()
    };
    let (output, mut errors) = (of(output), of(errors));
    let Some(status) = status else {
        return Went { outcome: Outcome::Unknown, errors: format!("it was ended after {seconds} seconds") };
    };
    let body = (!output.is_empty()).then(|| {
        Json::parse(&output).unwrap_or_else(|_| {
            errors = format!("what it wrote is not JSON. {errors}");
            Json::Null
        })
    });
    if status != 0 {
        errors = format!("exit code {status}. {errors}");
    }
    Went { outcome: Outcome::body(if status == 0 { DONE } else { FAILED }, body), errors }
}

/// What a rule says nothing of does not leave. Something stands in its place,
/// so the other side sees that there is a gap.
fn checked(rule: &Rule, outcome: Outcome) -> (Outcome, Option<String>) {
    match outcome {
        Outcome::Answer { status, reason, age, body: Some(body) } => match rule.fits_reply(&body) {
            Ok(()) => (Outcome::Answer { status, reason, age, body: Some(body) }, None),
            Err(why) => (Outcome::Answer { status, reason, age, body: Some(Json::Null) }, Some(why)),
        },
        outcome => (outcome, None),
    }
}

fn is_closed(stream: &UnixStream) -> bool {
    use rustix::event::{PollFd, PollFlags, poll};
    // macOS has no RDHUP. Its HUP already says that the other side writes no more.
    #[cfg(target_os = "macos")]
    let hangup = PollFlags::HUP;
    #[cfg(not(target_os = "macos"))]
    let hangup = PollFlags::RDHUP;
    let mut polled = [PollFd::new(stream, hangup | PollFlags::IN)];
    let now = rustix::event::Timespec { tv_sec: 0, tv_nsec: 0 };
    let ended = hangup | PollFlags::HUP | PollFlags::ERR;
    poll(&mut polled, Some(&now)).is_err() || polled[0].revents().intersects(ended)
}

impl Served {
    fn new(name: &str, cell: &std::path::Path, id: String) -> Result<Self> {
        Ok(Served {
            name: name.to_string(),
            id,
            directory: Directory::new(cell),
            rules: Current::new(cell),
            boxes: Mutex::new(Boxes::load(cell)?),
            changed: Condvar::new(),
            log: Log { folder: log_folder(cell) },
            count: AtomicU64::new(0),
            connections: AtomicUsize::new(0),
            is_gone: AtomicBool::new(false),
        })
    }

    fn boxes(&self) -> MutexGuard<'_, Boxes> {
        self.boxes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, boxes: MutexGuard<'a, Boxes>) -> MutexGuard<'a, Boxes> {
        self.changed.wait_timeout(boxes, LOOK).unwrap_or_else(PoisonError::into_inner).0
    }

    fn is_gone(&self) -> bool {
        self.is_gone.load(Ordering::Relaxed)
    }

    /// Writes to the log. What cannot be written is not done.
    fn note(&self, entry: &Json) -> bool {
        let written = self.log.add(milliseconds(), entry);
        written.inspect_err(|error| eprintln!("cellsh: {}: {error}", self.name)).is_ok()
    }

    fn new_id(&self, now: u64) -> String {
        format!("{now}-net-{}", self.count.fetch_add(1, Ordering::Relaxed))
    }

    /// Takes one connection from another cell.
    fn serve(self: &Arc<Self>, stream: UnixStream) -> Result<()> {
        let failed = |error: std::io::Error| error.to_string();
        stream.set_read_timeout(Some(PATIENCE)).map_err(failed)?;
        stream.set_write_timeout(Some(PATIENCE)).map_err(failed)?;
        let view = self.directory.view()?;
        let own = &view.own;
        let (mut connection, member) =
            accept(stream, own.suite, &own.exchange, &own.purpose(&own.id), |key| {
                view.list.with_exchange_key(key).cloned()
            })?;
        let asked = Json::parse(&connection.receive()?)?;
        let ask = Ask::from_json(&asked).ok_or("a request that is not understood")?;
        if ask.place.is_empty() && ask.method == "GET" {
            // Only tells that this cell is there, which the list says too.
            return connection.send(&Said::Answer(Outcome::new(DONE, "")).to_json().to_string());
        }
        self.answer(&mut connection, &member, ask)
    }

    fn answer(self: &Arc<Self>, connection: &mut Connection, member: &Member, ask: Ask) -> Result<()> {
        let now = milliseconds();
        let query = if ask.follow { vec![("follow".to_string(), String::new())] } else { Vec::new() };
        let request = Request {
            method: ask.method.clone(),
            url: Url {
                scheme: Scheme::Cell,
                host: member.name.clone(),
                port: 0,
                path: vec![ask.place.clone()],
                query,
            },
            headers: ask.number.iter().map(|number| (NUMBER.to_string(), number.clone())).collect(),
            content_type: ask.body.as_ref().map_or("", |_| "application/json").to_string(),
            body: ask.body.clone().map_or(Body::Empty, Body::Json),
        };
        let id = self.new_id(now);
        let line: String = format!("{} /{}", ask.method, ask.place).chars().take(200).collect();
        let about =
            |what: &str| entry(now, &id, what, &format!("cell {}", member.name), &line, Some(&request));
        let answered = |more: Vec<(&str, Json)>| {
            let now = milliseconds();
            let mut fields = vec![
                ("time", text(cellsh_bank::date(now / 1000))),
                ("id", text(&id)),
                ("what", text("answer")),
            ];
            fields.extend(more);
            self.note(&written(fields));
        };
        let mut chain = ask.chain.clone();
        chain.push(member.id.clone());
        // Cells could set each other to work for ever.
        let goes_round = if chain.contains(&self.id) {
            Some("it goes back to a cell that led to it")
        } else if chain.len() > MAX_CHAIN {
            Some("too many cells led to it")
        } else {
            None
        };
        let mut told = "";
        let decided = self.rules.rules().and_then(|(_, rules)| {
            let mut boxes = self.boxes();
            let accept = receive(&rules, &request, &boxes.counters, now)?;
            if let Some(why) = goes_round.filter(|_| accept.leads_on()) {
                told = why;
                return Err(why.to_string());
            }
            boxes.counters.count(&accept.rule, now);
            let at = rules.accepts.iter().position(|other| std::ptr::eq(other, accept));
            Ok((Arc::clone(&rules), at.unwrap_or_default()))
        });
        let (rules, at) = match decided {
            Ok(decided) => decided,
            Err(reason) => {
                let mut stopped = about("stopped");
                if let Json::Fields(fields) = &mut stopped {
                    fields.push(("reason".to_string(), text(reason)));
                }
                self.note(&stopped);
                // Otherwise the other side learns only that it is not allowed.
                let outcome = Outcome::new(STOPPED, told);
                return connection.send(&Said::Answer(outcome).to_json().to_string());
            }
        };
        let accept = &rules.accepts[at];
        if !self.note(&about("arrived")) {
            return connection.send(&Said::Answer(Outcome::new(NOT_NOW, "failed")).to_json().to_string());
        }
        if ask.follow {
            let (count, gaps, error) = self.stream(connection, &request, accept, ask.after);
            let mut more = vec![("status", number(DONE.into())), ("records", number(count))];
            if let Some((count, why)) = gaps {
                more.extend([("gaps", number(count)), ("stopped", text(why))]);
            }
            more.extend(error.map(|error| ("error", text(error))));
            answered(more);
            return Ok(());
        }
        let item = Item { from: member.name.clone(), at: now, chain, body: ask.body, again: false };
        let mut last = Instant::now();
        let mut alive = || {
            if last.elapsed() > SIGN_OF_LIFE {
                last = Instant::now();
                // What was started goes on, also if nobody waits for it.
                let _ = connection.send(&Said::Still.to_json().to_string());
            }
        };
        let went = self.act(accept, item, ask.number.as_deref(), &mut alive);
        let (outcome, stopped) = checked(&accept.rule, went.outcome);
        let mut more = match &outcome {
            Outcome::Unknown => vec![("error", text("it is not known how it went"))],
            Outcome::Answer { status, body, .. } => vec![
                ("status", number((*status).into())),
                ("size", number(body.as_ref().map_or(0, |body| body.to_string().len() as u64))),
            ],
        };
        if let Outcome::Answer { reason, .. } = &outcome
            && !reason.is_empty()
        {
            more.push(("reason", text(reason)));
        }
        more.extend(stopped.map(|why| ("stopped", text(why))));
        if !went.errors.is_empty() {
            more.push(("errors", text(went.errors)));
        }
        answered(more);
        let said = Said::Answer(outcome).to_json().to_string();
        // Its size is counted with what is around it.
        if said.len() > MAX_RECORD {
            return connection.send(&Said::Answer(Outcome::new(FAILED, "too long")).to_json().to_string());
        }
        connection.send(&said)
    }

    /// Does what came in, or puts it in its box.
    fn act(
        self: &Arc<Self>,
        accept: &Accept,
        item: Item,
        given: Option<&str>,
        alive: &mut dyn FnMut(),
    ) -> Went {
        let say = |outcome| Went { outcome, errors: String::new() };
        if accept.is_state() {
            return say(self.state(accept));
        }
        let place = &accept.place;
        let from = item.from.clone();
        if let Some(given) = given {
            let sum = hex(&Sha256::digest(item.body.as_ref().map_or(String::new(), Json::to_string)));
            let mut boxes = self.boxes();
            match boxes.before(&from, place, given, &sum) {
                Before::Differs => return say(Outcome::new(OTHER, "same number")),
                Before::Same(outcome) => return say(outcome.unwrap_or(Outcome::Unknown)),
                Before::New => {}
            }
            // On disk before it starts, so it never happens twice.
            if let Err(errors) = boxes.starts(&from, place, given, &sum) {
                return Went { outcome: Outcome::new(NOT_NOW, "failed"), errors };
            }
        }
        let mut went = match (&accept.run, accept.keep) {
            (Some(command), Keep::Nothing) => self.start(accept, command, &item, alive),
            (None, Keep::Nothing) => say(self.hand_over(accept, item, alive)),
            (_, keep) => self.keep(accept, keep, item),
        };
        if let Some(given) = given
            && went.outcome != Outcome::Unknown
            && let Err(error) = self.boxes().ends(&from, given, &went.outcome)
        {
            went.errors = format!("{error}. {}", went.errors);
        }
        went
    }

    /// What a program said last.
    fn state(&self, accept: &Accept) -> Outcome {
        let Some(state) = self.boxes().states.get(&accept.place).cloned() else {
            return Outcome::new(NOTHING, "nothing yet");
        };
        let age = milliseconds().saturating_sub(state.at) / 1000;
        if accept.valid.is_some_and(|valid| age >= valid) {
            return Outcome::new(NOT_NOW, "too old");
        }
        Outcome::Answer { status: DONE, reason: String::new(), age: Some(age), body: Some(state.value) }
    }

    /// Starts a command, if none is at work in the same place.
    fn start(&self, accept: &Accept, command: &Run, item: &Item, alive: &mut dyn FnMut()) -> Went {
        // A GET has a place of its own, next to what changes something.
        let place = format!("{} {}", accept.rule.methods[0] == "GET", accept.place);
        {
            let mut boxes = self.boxes();
            let line = boxes.line(&place);
            if line.busy {
                return Went { outcome: Outcome::new(NOT_NOW, "busy"), errors: String::new() };
            }
            line.busy = true;
        }
        let went = run(&self.name, command, item, accept.seconds, alive);
        self.boxes().line(&place).busy = false;
        went
    }

    /// Gives a command to a program that is there, and waits for its answer.
    fn hand_over(&self, accept: &Accept, item: Item, alive: &mut dyn FnMut()) -> Outcome {
        let (start, longest) = (Instant::now(), Duration::from_secs(accept.seconds));
        let mut boxes = self.boxes();
        let line = boxes.line(&accept.place);
        if line.busy || line.offer.is_some() {
            return Outcome::new(NOT_NOW, "busy");
        }
        (line.offer, line.outcome) = (Some(item), None);
        self.changed.notify_all();
        loop {
            let line = boxes.line(&accept.place);
            if let Some(outcome) = line.outcome.take() {
                return outcome;
            }
            let is_late = start.elapsed() >= longest;
            if line.offer.is_some() && (is_late || line.takers == 0 && start.elapsed() > GRACE) {
                line.offer = None;
                return Outcome::new(NOT_NOW, "nobody there");
            }
            if is_late {
                return Outcome::Unknown;
            }
            boxes = self.wait(boxes);
            drop(boxes);
            alive();
            boxes = self.boxes();
        }
    }

    /// Puts something in its box. It is only said to be there when it is on
    /// disk.
    fn keep(self: &Arc<Self>, accept: &Accept, keep: Keep, item: Item) -> Went {
        let mut boxes = self.boxes();
        let line = boxes.line(&accept.place);
        let old = expire(line, accept.valid, milliseconds());
        if !put(line, keep, item) {
            return Went { outcome: Outcome::new(NOT_NOW, "full"), errors: String::new() };
        }
        if let Err(errors) = boxes.save() {
            boxes.line(&accept.place).waiting.pop_back();
            return Went { outcome: Outcome::new(NOT_NOW, "failed"), errors };
        }
        self.changed.notify_all();
        drop(boxes);
        if accept.run.is_some() {
            self.work_on(&accept.place);
        }
        let errors = if old > 0 { format!("{old} were too old and are gone") } else { String::new() };
        Went { outcome: Outcome::new(KEPT, ""), errors }
    }

    fn work_on(self: &Arc<Self>, place: &str) {
        let (served, place) = (Arc::clone(self), place.to_string());
        std::thread::spawn(move || while served.work(&place) {});
    }

    /// Runs the command for the first thing that waits. False if there is
    /// nothing to do.
    fn work(&self, place: &str) -> bool {
        let Ok((_, rules)) = self.rules.rules() else { return false };
        let found = rules.accepts.iter().find(|accept| accept.place == place && accept.keep != Keep::Nothing);
        let Some((accept, command)) = found.and_then(|accept| Some((accept, accept.run.as_ref()?))) else {
            return false;
        };
        let item = {
            let mut boxes = self.boxes();
            let line = boxes.line(place);
            expire(line, accept.valid, milliseconds());
            if line.busy || line.stopped || self.is_gone() {
                return false;
            }
            let Some(first) = line.waiting.front_mut() else { return false };
            let item = first.clone();
            first.again = true;
            if item.again {
                if accept.keep == Keep::Latest {
                    line.waiting.pop_front();
                } else {
                    line.stopped = true;
                }
                drop(boxes);
                self.worked(
                    &command.line,
                    place,
                    &item,
                    "cellsh ended while it ran, so it is not known how it went",
                );
                return accept.keep == Keep::Latest;
            }
            line.busy = true;
            if let Err(error) = boxes.save() {
                eprintln!("cellsh: {}: {error}", self.name);
                boxes.line(place).busy = false;
                boxes.line(place).stopped = true;
                return false;
            }
            item
        };
        let went = run(&self.name, command, &item, accept.seconds, &mut || {});
        let is_done = matches!(went.outcome, Outcome::Answer { status: DONE, .. });
        self.finish(place, accept.keep, is_done, !is_done);
        self.worked(&command.line, place, &item, if is_done { "done" } else { &went.errors });
        // The newest does not depend on the one before.
        is_done || accept.keep == Keep::Latest
    }

    /// The first thing that waits is over, or stays there.
    fn finish(&self, place: &str, keep: Keep, is_done: bool, stops: bool) {
        let mut boxes = self.boxes();
        let line = boxes.line(place);
        line.busy = false;
        if is_done || keep == Keep::Latest {
            line.waiting.pop_front();
        } else {
            line.stopped = stops;
        }
        if let Err(error) = boxes.save() {
            eprintln!("cellsh: {}: {error}", self.name);
        }
        self.changed.notify_all();
    }

    /// Writes down what became of something that waited.
    fn worked(&self, who: &str, place: &str, item: &Item, how: &str) {
        let now = milliseconds();
        let line = format!("/{place} from {}", item.from);
        let mut entry = entry(now, &self.new_id(now), "worked", who, &line, None);
        if let Json::Fields(fields) = &mut entry {
            fields.push(("reason".to_string(), text(how)));
        }
        self.note(&entry);
    }

    /// Sends what a program says of a state, each time it is new. Gives how
    /// many records that were, how many were left out and why, and what ended
    /// it.
    fn stream(
        &self,
        connection: &mut Connection,
        request: &Request,
        accept: &Accept,
        mut after: u64,
    ) -> (u64, Option<(u64, String)>, Option<String>) {
        let (start, mut last) = (Instant::now(), Instant::now());
        let (mut count, mut gaps) = (0, None::<(u64, String)>);
        let mut send = |said: Said| connection.send(&said.to_json().to_string());
        if let Err(error) = send(Said::Answer(Outcome::new(DONE, ""))) {
            return (0, None, Some(error));
        }
        loop {
            // Everything can have changed since the last record.
            let known = self.directory.view().map(|view| view.list.named(&request.url.host).is_some());
            let now = milliseconds();
            let allowed = self.rules.rules().ok().filter(|_| known == Ok(true) && !self.is_gone());
            let rules = allowed.map(|(_, rules)| rules);
            let is_allowed =
                rules.as_ref().is_some_and(|rules| receive(rules, request, &Default::default(), now).is_ok());
            let Some(rules) = rules.filter(|_| is_allowed) else {
                let _ = send(Said::Over);
                return (count, gaps, Some("it is not allowed any more".to_string()));
            };
            let mut boxes = self.boxes();
            let state = boxes.states.get(&accept.place).cloned().filter(|state| state.number > after);
            let is_new = |valid: Option<u64>, at: u64| valid.is_none_or(|valid| now < at + valid * 1000);
            // Too many at once are not sent later. Only the newest counts. The
            // first one was counted when the request came.
            let found = state.and_then(|state| {
                let rule = match count {
                    0 => receive(&rules, request, &Default::default(), now).ok()?,
                    _ => {
                        let rule = receive(&rules, request, &boxes.counters, now).ok()?;
                        boxes.counters.count(&rule.rule, now);
                        rule
                    }
                };
                after = state.number;
                is_new(rule.valid, state.at).then_some((state, rule))
            });
            let sent = match found {
                Some((state, rule)) => {
                    drop(boxes);
                    let body = match rule.rule.fits_reply(&state.value) {
                        Ok(()) => state.value,
                        Err(why) => {
                            gaps = Some((gaps.map_or(0, |(count, _)| count) + 1, why));
                            Json::Null
                        }
                    };
                    (count, last) = (count + 1, Instant::now());
                    send(Said::Record(state.number, body))
                }
                None if start.elapsed() > OLD => {
                    drop(boxes);
                    return (count, gaps, send(Said::Again).err());
                }
                None if last.elapsed() > SIGN_OF_LIFE => {
                    drop(boxes);
                    last = Instant::now();
                    send(Said::Still)
                }
                None => {
                    drop(self.wait(boxes));
                    Ok(())
                }
            };
            if sent.is_err() {
                // This is how streams end: the program has enough.
                return (count, gaps, None);
            }
        }
    }

    /// What a program may do with a box, by the rules for that program.
    fn of_program(&self, program: &str, place: &str, is_state: bool) -> Result<(Keep, Option<u64>)> {
        let (_, rules) = self.rules.rules()?;
        let accept = rules.accepts.iter().find(|accept| {
            accept.rule.file == program && accept.place == place && accept.is_state() == is_state
        });
        match accept {
            Some(accept) => Ok((accept.keep, accept.valid)),
            None => Err(format!("{program}.rules accepts nothing for /{place} that this could be for")),
        }
    }

    /// Gives a program the next thing for it, and hears how it went.
    fn take(&self, program: &str, place: &str, stream: &UnixStream) -> Result<()> {
        self.of_program(program, place, false)?;
        let mut to = stream;
        // So the program knows that it may wait.
        if to.write_all(b"true\n").is_err() {
            return Ok(());
        }
        self.boxes().line(place).takers += 1;
        let taken = self.next(program, place, stream);
        self.boxes().line(place).takers -= 1;
        let Some((item, keep)) = taken? else { return Ok(()) };
        let mut fields = vec![
            ("from", text(&item.from)),
            ("again", Json::Bool(item.again)),
            ("chain", texts(&item.chain)),
        ];
        fields.extend(item.body.clone().map(|body| ("body", body)));
        let mut answer = String::new();
        let talked = to.write_all(format!("{}\n", written(fields)).as_bytes()).is_ok()
            && BufReader::new(stream).take(4 * MAX_RECORD as u64).read_line(&mut answer).is_ok();
        let answer = Some(answer).filter(|answer| talked && answer.ends_with('\n'));
        let answer = answer.and_then(|answer| Json::parse(&answer).ok());
        let status = answer.as_ref().and_then(|answer| u16::try_from(count(answer, "status")?).ok());
        if keep == Keep::Nothing {
            let mut boxes = self.boxes();
            let line = boxes.line(place);
            line.busy = false;
            line.outcome = Some(match status {
                Some(status) => {
                    Outcome::body(status, answer.and_then(|answer| answer.field("body").cloned()))
                }
                None => Outcome::Unknown,
            });
            self.changed.notify_all();
            return Ok(());
        }
        let is_done = status.is_some_and(|status| status < 300);
        self.finish(place, keep, is_done, status.is_some());
        let how = match status {
            Some(status) => format!("answered {status}"),
            None => "it ended without an answer, and gets it again".to_string(),
        };
        self.worked(program, place, &item, &how);
        Ok(())
    }

    /// Waits for something. `None` if the program is gone.
    fn next(&self, program: &str, place: &str, stream: &UnixStream) -> Result<Option<(Item, Keep)>> {
        let mut boxes = self.boxes();
        loop {
            if is_closed(stream) || self.is_gone() {
                return Ok(None);
            }
            // The rules may be others than when it began to wait.
            let (keep, valid) = self.of_program(program, place, false)?;
            let line = boxes.line(place);
            expire(line, valid, milliseconds());
            if !line.busy {
                if keep == Keep::Nothing {
                    if let Some(item) = line.offer.take() {
                        line.busy = true;
                        return Ok(Some((item, keep)));
                    }
                } else if !line.stopped
                    && let Some(first) = line.waiting.front_mut()
                {
                    let item = first.clone();
                    first.again = true;
                    line.busy = true;
                    if let Err(error) = boxes.save() {
                        boxes.line(place).busy = false;
                        return Err(error);
                    }
                    return Ok(Some((item, keep)));
                }
            }
            boxes = self.wait(boxes);
        }
    }

    /// What waits, for a person.
    fn show(&self) -> String {
        let now = milliseconds();
        let ago = |at: u64| format!("{} s ago", now.saturating_sub(at) / 1000);
        let boxes = self.boxes();
        let mut lines = Vec::new();
        for (place, state) in &boxes.states {
            lines.push(format!("/{place}  {}  {}", ago(state.at), state.value));
        }
        for (place, line) in &boxes.lines {
            for (at, item) in line.waiting.iter().enumerate() {
                let how = match at {
                    0 if line.busy => "  at work",
                    0 if line.stopped => "  failed, and stops the others",
                    _ => "",
                };
                let body = item.body.as_ref().map_or(String::new(), |body| format!("  {body}"));
                lines.push(format!("/{place}  {}  from {}{body}{how}", ago(item.at), item.from));
            }
        }
        lines.join("\n")
    }

    /// Takes the first thing out of a box, so the others go on.
    fn drop_first(self: &Arc<Self>, place: &str) -> Result<()> {
        let mut boxes = self.boxes();
        let line = boxes.line(place);
        if line.busy {
            return Err(format!("somebody works on the first one in /{place}"));
        }
        if line.waiting.pop_front().is_none() {
            return Err(format!("nothing waits in /{place}"));
        }
        line.stopped = false;
        boxes.save()?;
        self.changed.notify_all();
        drop(boxes);
        self.work_on(place);
        Ok(())
    }
}

type All = Mutex<BTreeMap<String, Arc<Served>>>;

/// Does something for a session or a person on this computer.
fn control_one(all: &All, stream: &UnixStream) -> Result<Json> {
    let mut asked = String::new();
    BufReader::new(stream)
        .take(4 * MAX_RECORD as u64)
        .read_line(&mut asked)
        .map_err(|error| error.to_string())?;
    let asked = Json::parse(&asked)?;
    let get = |name| text_of(&asked, name).unwrap_or_default();
    if get("what") == "stop" {
        std::process::exit(0);
    }
    let served = all.lock().unwrap_or_else(PoisonError::into_inner).get(get("cell")).cloned();
    let served = served.ok_or("this cell is in no network")?;
    let (program, place) = (get("program"), get("place"));
    match get("what") {
        "tell" => {
            served.of_program(program, place, true)?;
            let value = asked.field("value").cloned().ok_or("there is no value")?;
            served.boxes().tell(place, value, milliseconds());
            served.changed.notify_all();
            Ok(Json::Bool(true))
        }
        "take" => served.take(program, place, stream).map(|()| Json::Null),
        "show" => Ok(text(served.show())),
        "drop" => served.drop_first(place).map(|()| Json::Bool(true)),
        _ => Err("this is not understood".to_string()),
    }
}

fn listen(path: &Path) -> Result<UnixListener> {
    // Only one process has the lock, so nobody uses what is there.
    let _ = std::fs::remove_file(path);
    UnixListener::bind(path).map_err(at(path))
}

fn serve_cell(served: &Arc<Served>, listener: &UnixListener) {
    for stream in listener.incoming().flatten() {
        if served.is_gone() {
            return;
        }
        if served.connections.fetch_add(1, Ordering::Relaxed) >= MAX_CONNECTIONS {
            served.connections.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let served = Arc::clone(served);
        std::thread::spawn(move || {
            if let Err(error) = served.serve(stream) {
                eprintln!("cellsh: {}: {error}", served.name);
            }
            served.connections.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

/// Begins to answer for cells that are new in a network, and ends it for those
/// that left. False if there are none.
fn look(all: &All) -> Result<bool> {
    let mut members = BTreeMap::new();
    for (name, cell) in cells::all()? {
        match Membership::load(&cell) {
            Ok(Some(_)) if up::is_down(&cell) => {}
            Ok(Some(own)) => drop(members.insert(name, (cell, own.id))),
            Ok(None) => {}
            Err(error) => eprintln!("cellsh: {name}: {error}"),
        }
    }
    let mut served = all.lock().unwrap_or_else(PoisonError::into_inner);
    served.retain(|name, served| {
        let stays = members.get(name).is_some_and(|(_, id)| *id == served.id);
        if !stays {
            served.is_gone.store(true, Ordering::Relaxed);
            if let Ok(path) = socket(&served.id) {
                // Wakes the one who listens there.
                let _ = UnixStream::connect(&path);
                let _ = std::fs::remove_file(path);
            }
        }
        stays
    });
    for (name, (cell, id)) in &members {
        if served.contains_key(name) {
            continue;
        }
        let begin = || {
            let new = Arc::new(Served::new(name, cell, id.clone())?);
            let listener = listen(&socket(id)?)?;
            let listens = Arc::clone(&new);
            std::thread::spawn(move || serve_cell(&listens, &listener));
            Ok::<_, String>(new)
        };
        match begin() {
            Ok(new) => drop(served.insert(name.clone(), new)),
            Err(error) => eprintln!("cellsh: {name}: {error}"),
        }
    }
    // What waited when cellsh started, or behind something that is too old now.
    for served in served.values() {
        let waits = |(_, line): &(&String, &Line)| !line.busy && !line.waiting.is_empty();
        let places: Vec<String> =
            served.boxes().lines.iter().filter(waits).map(|(place, _)| place.clone()).collect();
        places.iter().for_each(|place| served.work_on(place));
    }
    Ok(!members.is_empty())
}

/// Answers for all cells that are in a network, until none is.
pub fn run_all(stays: bool) -> Result<()> {
    std::env::set_current_dir("/").map_err(at(Path::new("/")))?;
    let all: Arc<All> = Arc::default();
    let mut is_needed = look(&all)?;
    // Whoever reaches this finds the cells too.
    let path = control()?;
    let listener = listen(&path)?;
    let for_control = Arc::clone(&all);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let all = Arc::clone(&for_control);
            std::thread::spawn(move || {
                let answer =
                    control_one(&all, &stream).unwrap_or_else(|error| written(vec![("error", text(error))]));
                // Whoever asked may be gone.
                let _ = (&stream).write_all(format!("{answer}\n").as_bytes());
            });
        }
    });
    while is_needed || stays {
        std::thread::sleep(Duration::from_secs(1));
        is_needed = look(&all)?;
    }
    Ok(())
}
