//! The way out of a cell. Everything here is outside of it: the rules, what
//! was sent and why something was stopped.
//!
//! A person writes rules in `rules`. They count when `cellsh rules apply` has
//! checked them, and are then kept together in the file `accepted`, with whom
//! each program is by. So a rule is for a program by somebody and not for
//! whatever has the same name.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use cellsh_bank::{Manifest, date, hex};
use cellsh_membrane::{COMMON, Counters, Decision, Json, Request, Rules, Site, check, decide};
use cellsh_shell::{Answer, NoAnswer};
use sha2::{Digest, Sha256};

use crate::applied;
use crate::login::{Cover, Login};
use crate::network::{self, Head, Part, Reply};
use crate::repository::{Result, replace};

/// The folders and files of a cell that belong to this.
pub const DRAFTS: &str = "rules";
const FOLDER: &str = "membrane";
const ACCEPTED: &str = "accepted";
const COUNTERS: &str = "counters";
const LOG: &str = "log";

/// Longer bodies are only in the log with their size and checksum.
const MAX_IN_LOG: usize = 1000;

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

pub fn milliseconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

pub fn text(text: impl Into<String>) -> Json {
    Json::Text(text.into())
}

pub fn number(number: u64) -> Json {
    // Fits for the next thousands of years.
    Json::parse(&number.to_string()).unwrap_or(Json::Null)
}

pub fn fields<const N: usize>(fields: [(&str, Json); N]) -> Json {
    Json::Fields(fields.map(|(name, value)| (name.to_string(), value)).to_vec())
}

pub fn text_of<'a>(json: &'a Json, name: &str) -> Option<&'a str> {
    match json.field(name) {
        Some(Json::Text(text)) => Some(text),
        _ => None,
    }
}

/// Reads a file, or `None` if there is none.
pub fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(at(path)(error)),
    }
}

/// A program and whom it is by.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub path: String,
    pub owner: String,
}

/// Whom a package is by, whatever its version.
pub fn owner(package: &Manifest) -> String {
    format!("{} by {}", package.bank.id, package.publisher_id)
}

/// The program with a name, given the packages and whether cellsh has it.
pub fn program(name: &str, comes_with_cellsh: bool, packages: &[Manifest]) -> Option<Program> {
    if comes_with_cellsh {
        return Some(Program { path: format!("/bin/{name}"), owner: "cellsh".to_string() });
    }
    let has =
        |package: &&Manifest| package.files.iter().any(|file| file.path.strip_prefix("bin/") == Some(name));
    let package = packages.iter().find(has)?;
    Some(Program { path: format!("/usr/bin/{name}"), owner: owner(package) })
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuleFile {
    /// Without the `.rules` at the end.
    pub name: String,
    /// `None` only for what all commands share.
    pub program: Option<Program>,
    pub text: String,
}

/// The rules that count.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Accepted(pub Vec<RuleFile>);

impl Accepted {
    pub fn load(cell: &Path) -> Result<Self> {
        let path = cell.join(FOLDER).join(ACCEPTED);
        let Some(text) = read(&path)? else { return Ok(Accepted::default()) };
        let wrong = || format!("{} is damaged. `cellsh rules apply` writes it again", path.display());
        let Json::List(files) = Json::parse(&text).map_err(|_| wrong())? else { return Err(wrong()) };
        let read = |file: &Json| {
            let name = text_of(file, "name")?.to_string();
            let program = match (text_of(file, "path"), text_of(file, "owner")) {
                (Some(path), Some(owner)) => {
                    Some(Program { path: path.to_string(), owner: owner.to_string() })
                }
                _ if name == COMMON => None,
                _ => return None,
            };
            Some(RuleFile { name, program, text: text_of(file, "text")?.to_string() })
        };
        files.iter().map(read).collect::<Option<_>>().map(Accepted).ok_or_else(wrong)
    }

    /// Lets these rules count. `why` is for the history, where they are first.
    pub fn save(&self, cell: &Path, why: &str) -> Result<()> {
        let file = |file: &RuleFile| {
            (format!("{DRAFTS}/{}.rules", file.name), Rc::new(file.text.clone().into_bytes()))
        };
        let is_rule = |path: &str| path.starts_with(DRAFTS);
        applied::record(cell, self.0.iter().map(file).collect(), is_rule, why)?;
        let write = |file: &RuleFile| {
            let mut written = vec![("name", &file.name), ("text", &file.text)];
            if let Some(program) = &file.program {
                written.extend([("path", &program.path), ("owner", &program.owner)]);
            }
            Json::Fields(written.into_iter().map(|(name, value)| (name.to_string(), text(value))).collect())
        };
        let folder = cell.join(FOLDER);
        fs::create_dir_all(&folder).map_err(at(&folder))?;
        let all = Json::List(self.0.iter().map(write).collect());
        replace(&folder, &folder.join(ACCEPTED), format!("{all}\n").as_bytes())
    }

    /// Reads and checks the rules. The error is for a person, with a line for
    /// each problem.
    pub fn rules(&self) -> Result<Rules> {
        let files: Vec<_> = self.0.iter().map(|file| (file.name.clone(), file.text.clone())).collect();
        let rules = Rules::parse(&files)?;
        let later = |file: &str, line, what| {
            Err(format!("{file}.rules, line {line}: this version of cellsh has no {what} yet"))
        };
        if let Some(reading) = rules.readings.first() {
            return later(COMMON, reading.line, "readings");
        }
        let problems = check(&rules);
        if problems.is_empty() {
            return Ok(rules);
        }
        let lines = problems
            .iter()
            .map(|problem| format!("{}.rules, line {}: {}", problem.file, problem.line, problem.text));
        Err(lines.collect::<Vec<_>>().join("\n"))
    }
}

/// How a request that is allowed is sent.
struct Way {
    /// Whether it may go to a machine on a private network.
    local: bool,
    /// The login, with its name.
    name: Option<String>,
    login: Option<Login>,
}

impl Way {
    fn new(site: &Site) -> Result<Self> {
        let login = site.login.as_deref().map(Login::load).transpose()?;
        login.iter().try_for_each(|login| login.check(site))?;
        Ok(Way { local: site.local, name: site.login.clone(), login })
    }
}

/// The logins that rules name must be there, and be for the same address.
pub fn check_logins(rules: &Rules) -> Result<()> {
    rules.sites.iter().try_for_each(|site| Way::new(site).map(|_| ()))
}

/// Appends lines to a file for each day. What it cannot write is not done.
pub struct Log {
    pub folder: PathBuf,
}

impl Log {
    pub fn add(&self, now: u64, entry: &Json) -> Result<()> {
        let path = self.folder.join(format!("{}.jsonl", &date(now / 1000)[..10]));
        let write = || {
            fs::create_dir_all(&self.folder)?;
            let mut file = OpenOptions::new().append(true).read(true).create(true).open(&path)?;
            // A line that was cut off does not spoil the next one.
            let mut last = *b"\n";
            if file.metadata()?.len() > 0 {
                file.seek(SeekFrom::End(-1))?;
                file.read_exact(&mut last)?;
            }
            let start = if last == *b"\n" { "" } else { "\n" };
            file.write_all(format!("{start}{entry}\n").as_bytes())?;
            file.sync_data()
        };
        write().map_err(at(&path))
    }
}

pub struct Membrane {
    cell: PathBuf,
    /// The packages in the cell, which stay as they are while it is open.
    packages: Vec<Manifest>,
    log: Rc<Log>,
    /// The last rules, so they are not checked again for each request.
    known: RefCell<Option<(Accepted, Rc<Rules>)>>,
    /// Tells the requests of this session apart.
    count: RefCell<u64>,
    session: u32,
}

impl Membrane {
    pub fn new(cell: &Path, packages: Vec<Manifest>, session: u32) -> Self {
        Membrane {
            cell: cell.to_path_buf(),
            packages,
            log: Rc::new(Log { folder: cell.join(FOLDER).join(LOG) }),
            known: RefCell::default(),
            count: RefCell::default(),
            session,
        }
    }

    /// The rules as they are now, since a person may just have changed them.
    fn rules(&self) -> Result<(Accepted, Rc<Rules>)> {
        let accepted = Accepted::load(&self.cell)?;
        if let Some((known, rules)) = &*self.known.borrow()
            && *known == accepted
        {
            return Ok((accepted, Rc::clone(rules)));
        }
        let rules = Rc::new(accepted.rules()?);
        self.known.replace(Some((accepted.clone(), Rc::clone(&rules))));
        Ok((accepted, rules))
    }

    /// The name under which the rules for a program are. The reason if it has
    /// none, or is by somebody else than the one they were made for.
    fn command(&self, accepted: &Accepted, path: &str) -> Result<String> {
        let (folder, name) = path.rsplit_once('/').unwrap_or_default();
        let file =
            accepted.0.iter().find(|file| file.program.as_ref().is_some_and(|program| program.path == path));
        let program = program(name, folder == "/bin", &self.packages).filter(|program| program.path == path);
        match (file, program) {
            (Some(file), Some(program)) if file.program.as_ref() == Some(&program) => Ok(file.name.clone()),
            (Some(_), _) => Err(format!("the rules for {name} were accepted for a program by somebody else")),
            _ => Err(format!("there are no rules for {path}")),
        }
    }

    fn counters(&self) -> Result<Counters> {
        let path = self.cell.join(FOLDER).join(COUNTERS);
        let Some(text) = read(&path)? else { return Ok(Counters::default()) };
        let times = |value: &Json| match value {
            Json::List(times) => times.iter().map(|time| time.to_string().parse().ok()).collect(),
            _ => None,
        };
        let read = || match Json::parse(&text).ok()? {
            Json::Fields(all) => all.into_iter().map(|(key, value)| Some((key, times(&value)?))).collect(),
            _ => None,
        };
        let counters: Option<BTreeMap<_, _>> = read();
        counters.map(Counters).ok_or_else(|| format!("{} is damaged", path.display()))
    }

    fn save_counters(&self, counters: &Counters) -> Result<()> {
        let list = |times: &Vec<u64>| Json::List(times.iter().map(|time| number(*time)).collect());
        let all = Json::Fields(counters.0.iter().map(|(key, times)| (key.clone(), list(times))).collect());
        let folder = self.cell.join(FOLDER);
        replace(&folder, &folder.join(COUNTERS), all.to_string().as_bytes())
    }

    /// Whether the request may be sent. The error is the reason.
    fn decide(&self, path: &str, request: &Request, now: u64) -> Result<Way> {
        let (accepted, rules) = self.rules()?;
        let command = self.command(&accepted, path)?;
        let mut counters = self.counters()?;
        match decide(&rules, &command, request, &BTreeMap::new(), &counters, now) {
            Decision::Stopped(reason) => Err(reason),
            Decision::Allowed(rule) => {
                let way = Way::new(&rule.site)?;
                if let Some((header, _)) = way.login.as_ref().and_then(|login| login.header.as_ref())
                    && request.headers.iter().any(|(name, _)| name == header)
                {
                    return Err(format!("the program sent {header} itself, but that is for the login"));
                }
                if rule.limit.is_some() {
                    counters.count(rule, now);
                    self.save_counters(&counters)?;
                }
                Ok(way)
            }
        }
    }

    pub fn send(
        &self,
        path: &str,
        head: &str,
        body: &[u8],
        interrupted: Rc<dyn Fn() -> bool>,
    ) -> std::result::Result<Box<dyn Answer>, NoAnswer> {
        let now = milliseconds();
        *self.count.borrow_mut() += 1;
        let id = format!("{now}-{}-{}", self.session, self.count.borrow());
        let entry = |what: &str, request: Option<&Request>| {
            // A request without a clear meaning is not shown as if it had one.
            let line = request.map_or_else(|| first_line(head), Request::to_string);
            let mut entry = fields([
                ("time", text(date(now / 1000))),
                ("id", text(&id)),
                ("session", number(self.session.into())),
                ("what", text(what)),
                ("program", text(path)),
                ("request", text(line)),
            ]);
            if let (Json::Fields(entry), Some(request)) = (&mut entry, request) {
                let headers = request.headers.iter().map(|(name, value)| (name.clone(), text(value)));
                entry.push(("headers".to_string(), Json::Fields(headers.collect())));
                let body = request.body();
                if !body.is_empty() {
                    let sum = hex(&Sha256::digest(body.as_bytes()));
                    entry.push(("size".to_string(), number(body.len() as u64)));
                    entry.push(("sha256".to_string(), text(sum)));
                    if body.len() <= MAX_IN_LOG {
                        entry.push(("body".to_string(), text(body)));
                    }
                }
            }
            entry
        };
        let stopped = |request: Option<&Request>, reason: String| {
            let mut entry = entry("stopped", request);
            if let Json::Fields(entry) = &mut entry {
                entry.push(("reason".to_string(), text(reason)));
            }
            tell(self.log.add(now, &entry));
        };
        let request = match Request::parse(head, body) {
            Ok(request) => request,
            Err(reason) => {
                stopped(None, reason);
                return Err(NoAnswer::Unclear);
            }
        };
        let way = match self.decide(path, &request, now) {
            Ok(way) => way,
            Err(reason) => {
                stopped(Some(&request), reason);
                return Err(NoAnswer::Stopped);
            }
        };
        // Written before it is sent, so nothing leaves that is not in the log.
        let mut sent = entry("sent", Some(&request));
        if let (Json::Fields(sent), Some(name)) = (&mut sent, &way.name) {
            sent.push(("login".to_string(), text(name)));
        }
        if !tell(self.log.add(now, &sent)) {
            return Err(NoAnswer::Stopped);
        }
        let end = End { log: Rc::clone(&self.log), id };
        let cover = way.login.as_ref().map(Login::cover).unwrap_or_default();
        match network::send(request, way.local, way.login) {
            Ok(reply) => Ok(Box::new(Incoming::new(reply, cover, end, interrupted))),
            Err(error) => {
                end.write(vec![("error", text(error))]);
                Err(NoAnswer::Stopped)
            }
        }
    }
}

/// The start of a request that could not be read.
fn first_line(head: &str) -> String {
    head.lines().next().unwrap_or_default().chars().take(200).collect()
}

/// Tells the person that the log fails. False if so.
fn tell(written: Result<()>) -> bool {
    written.inspect_err(|error| eprintln!("cellsh: the log of requests cannot be written: {error}")).is_ok()
}

/// Writes how a request ended.
struct End {
    log: Rc<Log>,
    id: String,
}

impl End {
    fn write(&self, more: Vec<(&str, Json)>) {
        let now = milliseconds();
        let mut entry =
            fields([("time", text(date(now / 1000))), ("id", text(&self.id)), ("what", text("answer"))]);
        if let Json::Fields(entry) = &mut entry {
            entry.extend(more.into_iter().map(|(name, value)| (name.to_string(), value)));
        }
        tell(self.log.add(now, &entry));
    }
}

struct Incoming {
    reply: Reply,
    cover: Cover,
    /// The status and the headers, once they are there.
    head: Option<(u16, String)>,
    /// Whether the program knows the head.
    is_told: bool,
    part: Vec<u8>,
    used: usize,
    /// What came so far.
    size: u64,
    sum: Sha256,
    /// How it ended, once it has.
    over: Option<std::result::Result<(), String>>,
    end: End,
    interrupted: Rc<dyn Fn() -> bool>,
}

impl Incoming {
    fn new(reply: Reply, cover: Cover, end: End, interrupted: Rc<dyn Fn() -> bool>) -> Self {
        let (part, sum) = (Vec::new(), Sha256::new());
        Incoming {
            reply,
            cover,
            head: None,
            is_told: false,
            part,
            used: 0,
            size: 0,
            sum,
            over: None,
            end,
            interrupted,
        }
    }

    fn begins(&mut self, found: std::result::Result<Head, String>) {
        match found {
            Ok(found) => {
                let mut head = found.status.to_string();
                // A cookie is a login, and those do not belong in a cell.
                for (name, value) in found.headers.iter().filter(|(name, _)| !name.starts_with("set-cookie"))
                {
                    head.push_str(&format!("\n{name}: {}", self.cover.text(value)));
                }
                self.head = Some((found.status, head));
            }
            Err(error) => self.over = Some(Err(error)),
        }
    }

    fn goes_on(&mut self, part: Part) {
        match part {
            Part::Data(data) => {
                self.size += data.len() as u64;
                self.sum.update(&data);
                (self.part, self.used) = (self.cover.part(data), 0);
            }
            Part::End => self.over = Some(Ok(())),
            Part::Cut(error) => self.over = Some(Err(error)),
        }
        if self.over.is_some() {
            (self.part, self.used) = (self.cover.rest(), 0);
        }
    }

    fn needs_head(&self) -> bool {
        self.head.is_none() && self.over.is_none()
    }

    fn needs_part(&self) -> bool {
        self.used == self.part.len() && self.over.is_none()
    }
}

impl Answer for Incoming {
    fn head(&mut self) -> Option<&str> {
        if self.needs_head() {
            let found = self.reply.head(&*self.interrupted);
            self.begins(found);
        }
        self.is_told = true;
        self.head.as_ref().map(|(_, head)| head.as_str())
    }

    fn read(&mut self, buffer: &mut [u8]) -> Option<usize> {
        self.head()?;
        while self.needs_part() {
            let part = self.reply.next(&*self.interrupted);
            self.goes_on(part);
        }
        let rest = &self.part[self.used..];
        if rest.is_empty() && matches!(self.over, Some(Err(_))) {
            return None;
        }
        let length = rest.len().min(buffer.len());
        buffer[..length].copy_from_slice(&rest[..length]);
        self.used += length;
        Some(length)
    }

    fn is_ready(&mut self) -> bool {
        if self.needs_head() {
            let Some(found) = self.reply.try_head() else { return false };
            self.begins(found);
        }
        while self.is_told && self.needs_part() {
            let Some(part) = self.reply.try_next() else { return false };
            self.goes_on(part);
        }
        true
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        let mut more = Vec::new();
        if let Some((status, _)) = self.head {
            more.push(("status", number(status.into())));
            more.push(("size", number(self.size)));
        }
        more.push(match self.over.take() {
            Some(Ok(())) => ("sha256", text(hex(&std::mem::take(&mut self.sum).finalize()))),
            Some(Err(error)) => ("error", text(error)),
            None => ("error", text("the program did not read all of it")),
        });
        self.end.write(more);
    }
}

/// Shows the log, a line for each request.
pub fn show_log(cell: &Path, only_stopped: bool) -> Result<()> {
    let folder = cell.join(FOLDER).join(LOG);
    let mut days: Vec<PathBuf> =
        fs::read_dir(&folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    days.sort();
    let mut entries = Vec::new();
    for day in &days {
        // A line that was cut off says nothing.
        entries.extend(read(day)?.unwrap_or_default().lines().filter_map(|line| Json::parse(line).ok()));
    }
    let is = |entry: &Json, what| text_of(entry, "what") == Some(what);
    let mut answers = BTreeMap::new();
    for entry in entries.iter().filter(|entry| is(entry, "answer")) {
        answers.insert(text_of(entry, "id").unwrap_or_default(), entry);
    }
    let mut output = io::stdout().lock();
    for entry in &entries {
        let get = |name| text_of(entry, name).unwrap_or_default();
        let (mark, outcome) = if is(entry, "stopped") {
            ("stopped", get("reason").to_string())
        } else if is(entry, "sent") && !only_stopped {
            let outcome = answers.get(get("id")).map(|answer| {
                let part = |name| answer.field(name).map(Json::to_string);
                let status = part("status")
                    .map(|status| format!("{status}, {} bytes", part("size").unwrap_or_default()));
                let error = text_of(answer, "error").map(str::to_string);
                [status, error].into_iter().flatten().collect::<Vec<_>>().join(", ")
            });
            ("sent", outcome.unwrap_or_else(|| "nothing is known of an answer".to_string()))
        } else {
            continue;
        };
        let body = match (text_of(entry, "body"), entry.field("size")) {
            (Some(body), _) => format!("\n    body: {body}"),
            (None, Some(size)) => format!("\n    body: {size} bytes"),
            _ => String::new(),
        };
        let login =
            text_of(entry, "login").map_or(String::new(), |login| format!("  with the login {login}"));
        let line = format!("{} {mark:<7} {}  {}{login}", get("time"), get("program"), get("request"));
        let lines = [line, body.trim_start_matches('\n').to_string(), format!("    {outcome}")];
        for line in lines.iter().filter(|line| !line.is_empty()) {
            // It is what programs in the cell asked for, so it may try to
            // control the terminal.
            if writeln!(output, "{}", crate::log::escape(line)).is_err() {
                return Ok(());
            }
        }
    }
    Ok(())
}
