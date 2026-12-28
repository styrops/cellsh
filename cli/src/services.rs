//! Services: commands of a cell that run all the time, without a session.
//! They are used like those of systemd. A program in the cell writes the file
//! of a service and starts it with `systemctl`. That only changes the plan,
//! which is outside of the cell. The process that runs the schedules reads the
//! plan, starts what is in it, and tells how it goes.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write, pipe};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use cellsh_bank::date;
use cellsh_membrane::Json;

use crate::banks::{now, plain};
use crate::cells::existing;
use crate::cron;
use crate::membrane::{fields, number, read, text, text_of};
use crate::network;
use crate::repository::{Result, replace};
use crate::unit::{self, Unit};

pub const USAGE: &str = "       cellsh services NAME         what runs in the cell all the time
       cellsh services NAME log SERVICE
       cellsh services NAME off|on  end all of them, and let them run again";

/// Where the files of services are in a cell.
pub const UNITS: &str = "/etc/systemd/system";

/// The folder of a cell for what this writes down.
const FOLDER: &str = "services";
const PLAN: &str = "plan";
const REPORTS: &str = "reports";

/// How many may run or be enabled. Nobody may be there to notice that there
/// are more and more.
pub const MAX_SERVICES: usize = 5;

/// How many are remembered after they ended.
const MAX_KNOWN: usize = 32;

/// One that starts so often in this time does not start again, as with systemd.
const MAX_STARTS: usize = 5;
const START_TIME: Duration = Duration::from_secs(10);

/// How long a service has to end by itself.
const LAST_CHANCE: Duration = Duration::from_secs(5);

/// How long to wait until something happened that was asked for.
const PATIENCE: Duration = Duration::from_secs(15);

/// A service that ends so soon after its start did not really start.
const SOON: Duration = Duration::from_millis(500);

const LOOK: Duration = Duration::from_millis(20);

/// The journal of a service has two files of this size at most.
const MAX_JOURNAL: u64 = 512 * 1024;
const MAX_LINE: u64 = 4096;

/// So many lines are kept in this time, or a small disk would soon wear out.
const MAX_LINES: u32 = 1000;
const LINES_TIME: Duration = Duration::from_secs(10);

/// The end of the name of its session.
pub const END: &str = ".service";

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

/// Tells one start of the computer from the next.
fn boot() -> String {
    // Without it, services go on after a restart as if there was none.
    #[cfg(not(target_os = "macos"))]
    let id = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default();
    #[cfg(target_os = "macos")]
    let id = {
        // Asked for often, and the same for as long as this runs.
        static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        ID.get_or_init(|| {
            let mut asked = std::process::Command::new("/usr/sbin/sysctl");
            let output = asked.args(["-n", "kern.bootsessionuuid"]).output();
            output.map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default()
        })
    };
    id.trim().to_string()
}

/// A service as it should be.
#[derive(Clone, Debug)]
struct Planned {
    name: String,
    /// The file, as it was when the service was started or enabled.
    text: String,
    enabled: bool,
    runs: bool,
    /// Is another one each time that it has to start or stop.
    wish: u64,
}

#[derive(Clone, Debug, Default)]
struct Plan {
    /// Nothing runs, and nothing in the cell can change that.
    off: bool,
    boot: String,
    services: Vec<Planned>,
}

fn is_true(json: &Json, name: &str) -> bool {
    json.field(name) == Some(&Json::Bool(true))
}

fn count(json: &Json, name: &str) -> Option<u64> {
    json.field(name)?.to_string().parse().ok()
}

impl Plan {
    fn load(cell: &Path) -> Result<Self> {
        let path = cell.join(FOLDER).join(PLAN);
        let Some(written) = read(&path)? else { return Ok(Plan::default()) };
        let read = || {
            let json = Json::parse(&written).ok()?;
            let Some(Json::List(services)) = json.field("services") else { return None };
            let service = |json: &Json| {
                Some(Planned {
                    name: text_of(json, "name")?.to_string(),
                    text: text_of(json, "text")?.to_string(),
                    enabled: is_true(json, "enabled"),
                    runs: is_true(json, "runs"),
                    wish: count(json, "wish")?,
                })
            };
            Some(Plan {
                off: is_true(&json, "off"),
                boot: text_of(&json, "boot")?.to_string(),
                services: services.iter().map(service).collect::<Option<_>>()?,
            })
        };
        read().ok_or_else(|| format!("{} is damaged", path.display()))
    }

    fn save(&mut self, cell: &Path) -> Result<()> {
        let mut old = self.services.iter().filter(|service| !service.counts()).count();
        // The first ones are the oldest.
        self.services.retain(|service| {
            let stays = service.counts() || old <= MAX_KNOWN;
            old -= usize::from(!stays);
            stays
        });
        let service = |service: &Planned| {
            fields([
                ("name", text(&service.name)),
                ("text", text(&service.text)),
                ("enabled", Json::Bool(service.enabled)),
                ("runs", Json::Bool(service.runs)),
                ("wish", number(service.wish)),
            ])
        };
        let all = fields([
            ("off", Json::Bool(self.off)),
            ("boot", text(&self.boot)),
            ("services", Json::List(self.services.iter().map(service).collect())),
        ]);
        let folder = cell.join(FOLDER);
        replace(&folder, &folder.join(PLAN), format!("{all}\n").as_bytes())
    }

    fn find(&self, name: &str) -> Option<&Planned> {
        self.services.iter().find(|service| service.name == name)
    }

    fn is_on(&self) -> bool {
        !self.off && self.services.iter().any(Planned::counts)
    }
}

impl Planned {
    fn counts(&self) -> bool {
        self.runs || self.enabled
    }

    fn wishes(&mut self, runs: bool) {
        self.runs = runs;
        self.wish += 1;
    }
}

/// Changes the plan. Only one does that at a time.
fn change<T>(cell: &Path, change: impl FnOnce(&mut Plan) -> Result<T>) -> Result<T> {
    let path = cell.join(FOLDER).join("lock");
    let lock = cron::lock(&path)?;
    lock.lock().map_err(at(&path))?;
    let mut plan = Plan::load(cell)?;
    if plan.boot != boot() {
        plan.boot = boot();
        for service in &mut plan.services {
            service.wishes(service.enabled);
        }
    }
    let result = change(&mut plan)?;
    plan.save(cell)?;
    Ok(result)
}

/// Whether something in the cell should run.
pub fn is_on(cell: &Path) -> bool {
    Plan::load(cell).is_ok_and(|plan| plan.is_on())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Active,
    /// Starts again in a moment.
    Waits,
    Stops,
    Inactive,
    Failed,
}

const STATES: [(State, &str, &str); 5] = [
    (State::Active, "active", "running"),
    (State::Waits, "activating", "start"),
    (State::Stops, "deactivating", "stop"),
    (State::Inactive, "inactive", "dead"),
    (State::Failed, "failed", "dead"),
];

impl State {
    fn words(self) -> (&'static str, &'static str) {
        STATES.iter().find(|(state, ..)| *state == self).map_or(("", ""), |(_, word, more)| (word, more))
    }
}

/// How a service goes.
#[derive(Clone, Debug, PartialEq)]
struct Report {
    name: String,
    /// The wish that this is the answer to.
    wish: u64,
    state: State,
    since: u64,
    restarts: u64,
    /// How it ended the last time, or empty.
    reason: String,
}

impl Report {
    fn new(name: &str, wish: u64) -> Self {
        let (name, reason) = (name.to_string(), String::new());
        Report { name, wish, state: State::Inactive, since: now(), restarts: 0, reason }
    }

    fn becomes(&mut self, state: State) {
        if self.state != state {
            (self.state, self.since) = (state, now());
        }
    }
}

fn reports(cell: &Path) -> Result<Vec<Report>> {
    let Some(written) = read(&cell.join(FOLDER).join(REPORTS))? else { return Ok(Vec::new()) };
    let Ok(Json::List(all)) = Json::parse(&written) else { return Ok(Vec::new()) };
    let report = |json: &Json| {
        let state = text_of(json, "state")?;
        Some(Report {
            name: text_of(json, "name")?.to_string(),
            wish: count(json, "wish")?,
            state: STATES.iter().find(|(_, word, _)| *word == state)?.0,
            since: count(json, "since")?,
            restarts: count(json, "restarts")?,
            reason: text_of(json, "reason")?.to_string(),
        })
    };
    Ok(all.iter().filter_map(report).collect())
}

fn save_reports<'a>(cell: &Path, reports: impl Iterator<Item = &'a Report>) -> Result<()> {
    let report = |report: &Report| {
        fields([
            ("name", text(&report.name)),
            ("wish", number(report.wish)),
            ("state", text(report.state.words().0)),
            ("since", number(report.since)),
            ("restarts", number(report.restarts)),
            ("reason", text(&report.reason)),
        ])
    };
    let folder = cell.join(FOLDER);
    let all = Json::List(reports.map(report).collect());
    replace(&folder, &folder.join(REPORTS), format!("{all}\n").as_bytes())
}

/// What a service writes, and what became of it.
struct Journal {
    path: PathBuf,
    /// How many lines came since when, so there are never too many.
    since: Instant,
    lines: u32,
}

pub fn journal_folder(cell: &Path) -> PathBuf {
    cell.join(FOLDER).join("journal")
}

fn journal_path(cell: &Path, name: &str) -> PathBuf {
    journal_folder(cell).join(format!("{name}.log"))
}

fn older(path: &Path) -> PathBuf {
    path.with_extension("log.old")
}

impl Journal {
    fn add(&mut self, line: &str) {
        if self.since.elapsed() > LINES_TIME {
            let left_out = self.lines.saturating_sub(MAX_LINES);
            (self.since, self.lines) = (Instant::now(), 0);
            if left_out > 0 {
                self.write(&format!("cellsh: {left_out} lines were left out, since there were too many"));
            }
        }
        self.lines = self.lines.saturating_add(1);
        if self.lines <= MAX_LINES {
            self.write(line);
        }
    }

    /// What cellsh itself says is never left out.
    fn write(&self, line: &str) {
        let write = || {
            if let Some(folder) = self.path.parent() {
                fs::create_dir_all(folder)?;
            }
            if fs::metadata(&self.path).is_ok_and(|file| file.len() > MAX_JOURNAL) {
                fs::rename(&self.path, older(&self.path))?;
            }
            let mut file = OpenOptions::new().append(true).create(true).open(&self.path)?;
            file.write_all(format!("{} {}\n", date(now()), plain(line)).as_bytes())
        };
        if let Err(error) = write() {
            eprintln!("cellsh: {}: {error}", self.path.display());
        }
    }
}

fn journal(cell: &Path, name: &str) -> Result<Vec<String>> {
    let path = journal_path(cell, name);
    let mut lines = Vec::new();
    for path in [older(&path), path] {
        lines.extend(read(&path)?.unwrap_or_default().lines().map(str::to_string));
    }
    Ok(lines)
}

/// A service that this process looks after.
struct Kept {
    report: Report,
    unit: Option<Unit>,
    child: Option<Child>,
    /// Since when it has to end.
    ends: Option<Instant>,
    /// When it starts next.
    next: Option<Instant>,
    starts: VecDeque<Instant>,
    journal: Arc<Mutex<Journal>>,
}

impl Kept {
    fn new(cell: &Path, report: Report) -> Self {
        let path = journal_path(cell, &report.name);
        let journal = Arc::new(Mutex::new(Journal { path, since: Instant::now(), lines: 0 }));
        Kept { report, unit: None, child: None, ends: None, next: None, starts: VecDeque::new(), journal }
    }

    fn say(&self, line: &str) {
        self.journal.lock().unwrap_or_else(PoisonError::into_inner).write(&format!("cellsh: {line}"));
    }

    fn start(&mut self, cell: &str) {
        self.next = None;
        let spawn = || -> io::Result<Child> {
            let (from, to) = pipe()?;
            let mut command = crate::started::itself()?;
            command.args([RUN, cell, &self.report.name]);
            command.stdin(Stdio::null()).stdout(to.try_clone()?).stderr(to);
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.process_group(0);
            }
            let child = command.spawn()?;
            let journal = Arc::clone(&self.journal);
            std::thread::Builder::new().spawn(move || {
                let mut from = BufReader::new(from);
                let mut line = Vec::new();
                while from.by_ref().take(MAX_LINE).read_until(b'\n', &mut line).is_ok_and(|length| length > 0)
                {
                    let text = String::from_utf8_lossy(&line);
                    journal.lock().unwrap_or_else(PoisonError::into_inner).add(text.trim_end());
                    line.clear();
                }
            })?;
            Ok(child)
        };
        match spawn() {
            Ok(child) => {
                self.child = Some(child);
                self.starts.push_back(Instant::now());
                self.report.becomes(State::Active);
                self.say("started");
            }
            Err(error) => {
                self.report.reason = format!("it cannot be started: {error}");
                self.report.becomes(State::Failed);
                self.say(&self.report.reason);
            }
        }
    }

    /// Asks it to end, and later makes it. True when it is over.
    fn stop(&mut self) -> bool {
        self.next = None;
        let Some(child) = &mut self.child else { return true };
        // An error means that it is not there any more.
        if !matches!(child.try_wait(), Ok(None)) {
            self.child = None;
            self.ends = None;
            self.report.becomes(State::Inactive);
            self.say("stopped");
            return true;
        }
        match self.ends {
            None => {
                signal(child, false);
                self.ends = Some(Instant::now());
                self.report.becomes(State::Stops);
            }
            Some(since) if since.elapsed() > LAST_CHANCE => signal(child, true),
            Some(_) => {}
        }
        false
    }

    /// Looks whether it ended by itself, and what comes then.
    fn look(&mut self) {
        let Some(child) = &mut self.child else { return };
        let status = match child.try_wait() {
            Ok(None) => return,
            Ok(Some(status)) => status.code(),
            Err(_) => None,
        };
        self.child = None;
        self.report.reason = match status {
            Some(status) => format!("ended with {status}"),
            None => "was killed".to_string(),
        };
        self.say(&self.report.reason);
        let went_well = status == Some(0);
        let ended = if went_well { State::Inactive } else { State::Failed };
        let Some(unit) = self.unit.as_ref().filter(|unit| unit.restart.is_after(went_well)) else {
            self.report.becomes(ended);
            return;
        };
        while self.starts.front().is_some_and(|start| start.elapsed() > START_TIME) {
            self.starts.pop_front();
        }
        if self.starts.len() >= MAX_STARTS {
            self.report.reason += &format!(
                ", {MAX_STARTS} times in {} seconds, so it does not start again",
                START_TIME.as_secs()
            );
            self.report.becomes(State::Failed);
            self.say(&self.report.reason);
            return;
        }
        self.next = Instant::now().checked_add(unit.wait);
        self.report.restarts += 1;
        self.report.becomes(State::Waits);
    }
}

fn signal(child: &mut Child, kill: bool) {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        let signal = if kill { Signal::KILL } else { Signal::TERM };
        // It may have ended just now.
        let _ = kill_process_group(Pid::from_child(child), signal);
    }
    #[cfg(not(unix))]
    if kill {
        let _ = child.kill();
    }
}

/// Looks after the services of all cells.
#[derive(Default)]
pub struct Keeper {
    kept: BTreeMap<(PathBuf, String), Kept>,
    /// What was told last of each cell.
    told: BTreeMap<PathBuf, Vec<Report>>,
}

impl Keeper {
    /// Does what is due. Is called again and again.
    pub fn look(&mut self, cells: &[(String, PathBuf)]) {
        for (name, cell) in cells {
            if let Err(error) = self.look_at(name, cell) {
                eprintln!("cellsh: {name}: {error}");
            }
        }
        // A cell may have been removed while something ran there.
        self.kept.retain(|(cell, _), kept| cells.iter().any(|(_, known)| known == cell) || !kept.stop());
        self.told.retain(|cell, _| cells.iter().any(|(_, known)| known == cell));
    }

    fn look_at(&mut self, name: &str, cell: &Path) -> Result<()> {
        if !cell.join(FOLDER).join(PLAN).exists() {
            return Ok(());
        }
        let mut plan = Plan::load(cell)?;
        if plan.boot != boot() {
            plan = change(cell, |plan| Ok(plan.clone()))?;
        }
        if !self.told.contains_key(cell) {
            let before = reports(cell)?;
            for report in &before {
                // Another process like this one may have been cut off.
                let mut report = report.clone();
                if !matches!(report.state, State::Inactive | State::Failed) {
                    // So it starts again if it should run.
                    report.wish = 0;
                    report.becomes(State::Inactive);
                }
                self.kept.insert((cell.to_path_buf(), report.name.clone()), Kept::new(cell, report));
            }
            self.told.insert(cell.to_path_buf(), before);
        }
        let mut over = Vec::new();
        for planned in &plan.services {
            let key = (cell.to_path_buf(), planned.name.clone());
            let kept = self.kept.entry(key).or_insert_with(|| Kept::new(cell, Report::new(&planned.name, 0)));
            let runs = planned.runs && !plan.off;
            if kept.report.wish != planned.wish || !runs {
                if !kept.stop() {
                    continue;
                }
                if kept.report.wish != planned.wish {
                    kept.starts.clear();
                    kept.report = Report::new(&planned.name, planned.wish);
                    // It was read before, when it was put in the plan.
                    kept.unit = unit::parse(&planned.text).ok();
                    kept.next = runs.then(Instant::now);
                } else if kept.report.state == State::Waits {
                    kept.report.becomes(State::Inactive);
                }
            }
            kept.look();
            if kept.next.is_some_and(|next| next <= Instant::now()) {
                kept.start(name);
            }
            if runs && matches!(kept.report.state, State::Inactive | State::Failed) {
                over.push((planned.name.clone(), planned.wish));
            }
        }
        let is_planned = |service: &str| plan.find(service).is_some();
        self.kept.retain(|(of, service), kept| of != cell || is_planned(service) || !kept.stop());
        let reports: Vec<Report> =
            self.kept.iter().filter(|((of, _), _)| of == cell).map(|(_, kept)| kept.report.clone()).collect();
        if self.told.get(cell) != Some(&reports) {
            save_reports(cell, reports.iter())?;
            self.told.insert(cell.to_path_buf(), reports);
        }
        if !over.is_empty() {
            change(cell, |plan| {
                for service in &mut plan.services {
                    // Unless somebody wants something else by now.
                    if over.contains(&(service.name.clone(), service.wish)) {
                        service.runs = false;
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Whether something still runs.
    pub fn is_busy(&self) -> bool {
        self.kept.values().any(|kept| kept.child.is_some())
    }
}

/// The hidden command that runs a service, without a session of a person.
pub const RUN: &str = "--service";

/// What to run for a service that is in the plan.
pub fn planned(cell: &Path, name: &str) -> Result<Unit> {
    let plan = Plan::load(cell)?;
    unit::parse(&plan.find(name).ok_or_else(|| format!("there is no service {name}"))?.text)
}

/// Waits until all services have ended, and that is written down.
pub fn settle(cell: &Path) -> Result<()> {
    let start = Instant::now();
    let runs = |report: &Report| !matches!(report.state, State::Inactive | State::Failed);
    while cron::is_running()? && reports(cell)?.iter().any(runs) {
        if start.elapsed() > PATIENCE {
            return Err("some services did not end".to_string());
        }
        std::thread::sleep(LOOK);
    }
    Ok(())
}

/// Switches all services of a cell off. False if there were none.
pub fn off(cell: &Path) -> Result<bool> {
    if !is_on(cell) {
        return Ok(false);
    }
    change(cell, |plan| {
        plan.off = true;
        Ok(true)
    })
}

/// Lets services run again. Those that are enabled start now.
fn on(cell: &Path) -> Result<()> {
    change(cell, |plan| {
        if plan.off {
            plan.off = false;
            plan.services.iter_mut().for_each(|service| service.wishes(service.enabled));
        }
        Ok(())
    })?;
    if is_on(cell) { cron::start() } else { Ok(()) }
}

/// Whether a service runs, as its file is now, and also starts with the
/// computer.
pub fn is_well(cell: &Path, name: &str) -> Result<bool> {
    let is_well = |known: Known| known.report.state == State::Active && known.enabled && !known.is_older;
    Ok(!Plan::load(cell)?.off && known(cell, name)?.is_some_and(is_well))
}

/// Lets a service run, with its file as it is now.
pub fn run(cell: &Path, name: &str) -> Result<()> {
    on(cell)?;
    start(cell, name, true)
}

/// Ends a service, which does not start again.
pub fn end(cell: &Path, name: &str) -> Result<()> {
    disable(cell, name)?;
    stop(cell, name)
}

fn is_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// The name of a service, which may be given with `.service` at the end.
fn service_name(word: &str) -> Result<&str> {
    let name = word.strip_suffix(END).unwrap_or(word);
    let other = [".timer", ".socket", ".target", ".path", ".mount"];
    if other.iter().any(|end| name.ends_with(end)) {
        let hint = if name.ends_with(".timer") { ". `cron` runs commands at certain times" } else { "" };
        return Err(format!("{word}: there are only services here{hint}"));
    }
    if is_name(name) { Ok(name) } else { Err(format!("{word:?} cannot be the name of a service")) }
}

fn unit_path(name: &str) -> String {
    format!("{UNITS}/{name}{END}")
}

/// The file of a service, as it is in the cell now.
fn unit_text(cell: &Path, name: &str) -> Result<Option<String>> {
    read(&cell.join("tree").join(unit_path(name).trim_start_matches('/')))
        // A program in the cell learns nothing of the machine.
        .map_err(|_| format!("{} cannot be read", unit_path(name)))
}

/// Reads and checks the file of a service.
fn load(cell: &Path, name: &str) -> Result<(String, Unit)> {
    let path = unit_path(name);
    let text = unit_text(cell, name)?.ok_or_else(|| format!("there is no {path}"))?;
    let unit = unit::parse(&text).map_err(|error| format!("{path}: {error}"))?;
    Ok((text, unit))
}

/// Puts a service in the plan, as its file is now.
fn put<'a>(plan: &'a mut Plan, name: &str, text: String) -> Result<&'a mut Planned> {
    if plan.off {
        return Err("the services of this cell were switched off from outside".to_string());
    }
    let others = plan.services.iter().filter(|service| service.counts() && service.name != name).count();
    if others >= MAX_SERVICES {
        return Err(format!("there may be {MAX_SERVICES} services at most that run or are enabled"));
    }
    let at = plan.services.iter().position(|service| service.name == name).unwrap_or_else(|| {
        let (name, text) = (name.to_string(), String::new());
        // Never the number of one that had this name before.
        let wish = crate::membrane::milliseconds();
        plan.services.push(Planned { name, text, enabled: false, runs: false, wish });
        plan.services.len() - 1
    });
    let service = &mut plan.services[at];
    service.text = text;
    Ok(service)
}

/// Waits until a wish was fulfilled.
fn wait_for(cell: &Path, name: &str, wish: u64, is_done: impl Fn(State) -> bool) -> Result<Report> {
    let start = Instant::now();
    while start.elapsed() < PATIENCE {
        let report = reports(cell)?.into_iter().find(|report| report.name == name && report.wish >= wish);
        if let Some(report) = report.filter(|report| is_done(report.state)) {
            return Ok(report);
        }
        std::thread::sleep(LOOK);
    }
    Err(format!("{name}: nothing happened. The process that runs services may be of an older cellsh"))
}

fn start(cell: &Path, name: &str, enable: bool) -> Result<()> {
    let (text, unit) = load(cell, name)?;
    if enable {
        check_enabled(name, &unit)?;
    }
    let wish = change(cell, |plan| {
        let service = put(plan, name, text)?;
        service.enabled |= enable;
        service.wishes(true);
        Ok(service.wish)
    })?;
    cron::start()?;
    wait_for(cell, name, wish, |state| state != State::Stops)?;
    // Many mistakes only show when the command runs.
    let start = Instant::now();
    while start.elapsed() < SOON {
        std::thread::sleep(LOOK);
        let ended =
            reports(cell)?.into_iter().find(|report| report.name == name && !report.reason.is_empty());
        if let Some(report) = ended {
            if report.state == State::Inactive {
                break;
            }
            return Err(format!("{name} {}. `journalctl -u {name}` shows what it wrote", report.reason));
        }
    }
    Ok(())
}

fn stop(cell: &Path, name: &str) -> Result<()> {
    let wish = change(cell, |plan| {
        let service = plan.services.iter_mut().find(|service| service.name == name);
        // One that ended by itself keeps how it did.
        Ok(service.filter(|service| service.runs).map(|service| {
            service.wishes(false);
            service.wish
        }))
    })?;
    match wish {
        Some(wish) if cron::is_running()? => {
            wait_for(cell, name, wish, |state| state == State::Inactive).map(|_| ())
        }
        Some(_) => Ok(()),
        None if Plan::load(cell)?.find(name).is_some() => Ok(()),
        None => load(cell, name).map(|_| ()),
    }
}

fn check_enabled(name: &str, unit: &Unit) -> Result<()> {
    if unit.is_wanted {
        return Ok(());
    }
    Err(format!(
        "{}: to be enabled it needs a section [Install] with WantedBy=multi-user.target",
        unit_path(name)
    ))
}

fn enable(cell: &Path, name: &str) -> Result<()> {
    let (text, unit) = load(cell, name)?;
    check_enabled(name, &unit)?;
    change(cell, |plan| {
        // One that runs goes on as it was until it is restarted.
        let text = plan.find(name).filter(|service| service.runs).map_or(text, |known| known.text.clone());
        put(plan, name, text)?.enabled = true;
        Ok(())
    })?;
    cron::start()
}

fn disable(cell: &Path, name: &str) -> Result<()> {
    let known = change(cell, |plan| {
        let service = plan.services.iter_mut().find(|service| service.name == name);
        Ok(service.map(|service| service.enabled = false).is_some())
    })?;
    if known { Ok(()) } else { load(cell, name).map(|_| ()) }
}

/// What is known of a service, from all places.
struct Known {
    name: String,
    enabled: bool,
    /// Its file was changed since it started.
    is_older: bool,
    report: Report,
    unit: Result<Unit>,
}

fn known(cell: &Path, name: &str) -> Result<Option<Known>> {
    let plan = Plan::load(cell)?;
    let (planned, text) = (plan.find(name), unit_text(cell, name)?);
    let Some(used) = planned.map(|planned| &planned.text).or(text.as_ref()) else { return Ok(None) };
    let report = reports(cell)?.into_iter().find(|report| report.name == name);
    let mut report = report.unwrap_or_else(|| Report { since: 0, ..Report::new(name, 0) });
    let is_over = matches!(report.state, State::Inactive | State::Failed);
    if !cron::is_running()? {
        if !is_over {
            report.becomes(State::Inactive);
            report.reason = "was cut off".to_string();
        }
    } else if let Some(planned) = planned.filter(|planned| planned.wish != report.wish) {
        // It is about to happen.
        report.becomes(if planned.runs { State::Waits } else { State::Stops });
    }
    Ok(Some(Known {
        name: name.to_string(),
        enabled: planned.is_some_and(|planned| planned.enabled),
        is_older: planned.is_some_and(|planned| planned.runs && text.as_ref() != Some(&planned.text)),
        unit: unit::parse(used),
        report,
    }))
}

fn all_known(cell: &Path) -> Result<Vec<Known>> {
    let mut names: Vec<String> = Plan::load(cell)?.services.into_iter().map(|service| service.name).collect();
    let folder = cell.join("tree").join(UNITS.trim_start_matches('/'));
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        names.extend(name.to_str().and_then(|name| name.strip_suffix(END)).map(str::to_string));
    }
    names.retain(|name| is_name(name));
    names.sort();
    names.dedup();
    Ok(names
        .iter()
        .map(|name| known(cell, name))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect())
}

fn ago(since: u64) -> String {
    match now().saturating_sub(since) {
        seconds if seconds >= 2 * 24 * 60 * 60 => format!("{} days", seconds / (24 * 60 * 60)),
        seconds if seconds >= 2 * 60 * 60 => format!("{} h", seconds / (60 * 60)),
        seconds if seconds >= 2 * 60 => format!("{} min", seconds / 60),
        seconds => format!("{seconds} s"),
    }
}

/// Lines for somebody to read. An error means that nobody does any more.
fn show(lines: impl IntoIterator<Item = String>) -> io::Result<()> {
    let mut output = io::stdout().lock();
    lines.into_iter().try_for_each(|line| writeln!(output, "{}", plain(&line)))?;
    output.flush()
}

pub fn list(cell: &Path) -> Result<Vec<String>> {
    let known = all_known(cell)?;
    let width = known.iter().map(|service| service.name.len()).max().unwrap_or(0);
    let line = |service: Known| {
        let (state, _) = service.report.state.words();
        let enabled = if service.enabled { "enabled" } else { "disabled" };
        let about = match &service.unit {
            Ok(unit) => unit.description.clone(),
            Err(error) => format!("its file is wrong: {error}"),
        };
        format!("{:<width$}  {state:<12}  {enabled:<8}  {about}", service.name).trim_end().to_string()
    };
    Ok(known.into_iter().map(line).collect())
}

fn status(cell: &Path, name: &str) -> Result<(Vec<String>, i32)> {
    let Some(service) = known(cell, name)? else {
        return Ok((vec![format!("There is no {}", unit_path(name))], 4));
    };
    let (word, more) = service.report.state.words();
    let title = service.unit.as_ref().map(|unit| unit.description.clone()).unwrap_or_default();
    let title = if title.is_empty() { String::new() } else { format!(" - {title}") };
    let enabled = if service.enabled { "enabled" } else { "disabled" };
    let since = match service.report.since {
        0 => String::new(),
        since => format!(" since {}; {} ago", date(since), ago(since)),
    };
    let mut lines = vec![
        format!("● {name}{END}{title}"),
        format!("     Loaded: loaded ({}; {enabled})", unit_path(name)),
        format!("     Active: {word} ({more}){since}"),
    ];
    if let Err(error) = &service.unit {
        lines.push(format!("      Wrong: {error}"));
    }
    if !service.report.reason.is_empty() {
        lines.push(format!("       Last: {}", service.report.reason));
    }
    if service.report.restarts > 0 {
        lines.push(format!("   Restarts: {}", service.report.restarts));
    }
    if service.is_older {
        lines.push(format!("The file was changed since it started. To use it: systemctl restart {name}"));
    }
    let journal = journal(cell, name)?;
    if !journal.is_empty() {
        lines.push(String::new());
        lines.extend_from_slice(&journal[journal.len().saturating_sub(10)..]);
    }
    Ok((lines, if service.report.state == State::Active { 0 } else { 3 }))
}

/// Shows the journal of a service, and what is new if it `follows`.
fn show_journal(cell: &Path, name: &str, count: usize, follows: bool) -> Result<()> {
    let mut lines = journal(cell, name)?;
    if lines.is_empty() && known(cell, name)?.is_none() {
        return Err(format!("there is no service {name}"));
    }
    lines.drain(..lines.len().saturating_sub(count));
    if show(lines).is_err() || !follows {
        return Ok(());
    }
    let path = journal_path(cell, name);
    let length = |path: &Path| fs::metadata(path).map_or(0, |file| file.len());
    let mut seen = length(&path);
    loop {
        std::thread::sleep(LOOK * 10);
        let size = length(&path);
        if size < seen {
            // Another file was begun.
            seen = 0;
        }
        if size == seen {
            continue;
        }
        let read = || -> io::Result<Vec<u8>> {
            use std::io::{Seek, SeekFrom};
            let mut file = File::open(&path)?;
            file.seek(SeekFrom::Start(seen))?;
            let mut new = Vec::new();
            file.read_to_end(&mut new)?;
            Ok(new)
        };
        let mut new = read().map_err(at(&path))?;
        // The last line may only be half there.
        new.truncate(new.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1));
        seen += new.len() as u64;
        if show(String::from_utf8_lossy(&new).lines().map(str::to_string)).is_err() {
            return Ok(());
        }
    }
}

/// Does something with each service, and goes on when it fails for one.
fn each(names: &[&str], act: impl Fn(&str) -> Result<()>) -> Result<i32> {
    let mut code = 0;
    for word in names {
        if let Err(error) = service_name(word).and_then(&act) {
            eprintln!("{error}");
            code = 1;
        }
    }
    Ok(code)
}

/// What a program in the cell may do, with the exit code.
pub fn for_program(cell: &str, words: &[String]) -> Result<i32> {
    let cell = &existing(cell)?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    // The service would have more rights than what starts it.
    if let ["systemctl", "start" | "restart" | "enable", ..] = words.as_slice()
        && network::only_with().is_some()
    {
        return Err("another cell led to this, so it cannot start services".to_string());
    }
    match words.as_slice() {
        ["systemctl", "start", names @ ..] => each(names, |name| {
            // One that runs already goes on, also if its file is new.
            let runs = known(cell, name)?.is_some_and(|known| known.report.state == State::Active);
            if runs { Ok(()) } else { start(cell, name, false) }
        }),
        ["systemctl", "restart", names @ ..] => each(names, |name| start(cell, name, false)),
        ["systemctl", "stop", names @ ..] => each(names, |name| stop(cell, name)),
        ["systemctl", "enable", "--now", names @ ..] => each(names, |name| start(cell, name, true)),
        ["systemctl", "enable", names @ ..] => each(names, |name| enable(cell, name)),
        ["systemctl", "disable", "--now", names @ ..] => {
            each(names, |name| disable(cell, name).and_then(|()| stop(cell, name)))
        }
        ["systemctl", "disable", names @ ..] => each(names, |name| disable(cell, name)),
        ["systemctl", "status", names @ ..] => {
            let mut code = 0;
            for word in names {
                let (lines, status) = status(cell, service_name(word)?)?;
                code = code.max(status);
                if show(lines).is_err() {
                    break;
                }
            }
            Ok(code)
        }
        ["systemctl", what @ ("is-active" | "is-enabled"), names @ ..] => {
            let mut is_so = false;
            for word in names {
                let known = known(cell, service_name(word)?)?;
                let answer = match &known {
                    Some(known) if *what == "is-active" => known.report.state.words().0,
                    None if *what == "is-active" => "inactive",
                    Some(known) if known.enabled => "enabled",
                    Some(_) => "disabled",
                    None => "not-found",
                };
                is_so |= matches!(answer, "active" | "enabled");
                if show([answer.to_string()]).is_err() {
                    break;
                }
            }
            Ok(if is_so { 0 } else { 3 })
        }
        ["systemctl", "list-units"] => {
            let _ = show(list(cell)?);
            Ok(0)
        }
        // Files are read when a service starts. This says what is wrong.
        ["systemctl", "daemon-reload"] => {
            let mut code = 0;
            for service in all_known(cell)? {
                if unit_text(cell, &service.name)?.is_some()
                    && let Err(error) = load(cell, &service.name)
                {
                    eprintln!("{error}");
                    code = 1;
                }
            }
            Ok(code)
        }
        ["journalctl", name, count, follows] => {
            let count = count.parse().map_err(|_| format!("{count:?} is not a number"))?;
            show_journal(cell, service_name(name)?, count, *follows == "follow").map(|()| 0)
        }
        _ => Err("systemctl does not have this".to_string()),
    }
}

/// `cellsh services ...`
pub fn command(args: &[&str]) -> Result<()> {
    match args {
        [name] => {
            let cell = existing(name)?;
            let lines = list(&cell)?;
            if lines.is_empty() {
                println!("There are no services in {name}.");
            }
            // Nobody may read it any more.
            let _ = show(lines);
            if Plan::load(&cell)?.off {
                println!("They are switched off. To let them run again: cellsh services {name} on");
            } else if is_on(&cell) && !cron::is_running()? {
                println!(
                    "NOTHING RUNS NOW: the process for services is not there. Start it with: cellsh cron start"
                );
            }
            Ok(())
        }
        [name, "log", service] => show_journal(&existing(name)?, service_name(service)?, usize::MAX, false),
        [name, "off"] => {
            let cell = existing(name)?;
            change(&cell, |plan| {
                plan.off = true;
                Ok(())
            })?;
            settle(&cell)?;
            println!("The services of {name} are off.");
            Ok(())
        }
        [name, "on"] => {
            let cell = existing(name)?;
            on(&cell)?;
            println!("The services of {name} may run. Those that are enabled start now.");
            Ok(())
        }
        _ => Err(format!("usage:\n{USAGE}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_journal_stays_small() {
        let folder = tempfile::tempdir().unwrap();
        let path = journal_path(folder.path(), "a");
        let mut journal = Journal { path: path.clone(), since: Instant::now(), lines: 0 };
        for _ in 0..MAX_LINES + 50 {
            journal.add("a line\u{1b}[31m");
        }
        assert_eq!(super::journal(folder.path(), "a").unwrap().len() as u32, MAX_LINES);
        journal.since = Instant::now().checked_sub(LINES_TIME * 2).unwrap();
        journal.add("next");
        let lines = super::journal(folder.path(), "a").unwrap();
        assert!(lines[lines.len() - 2].ends_with("50 lines were left out, since there were too many"));
        assert!(lines.last().unwrap().ends_with(" next") && !lines[0].contains('\u{1b}'));

        for _ in 0..1000 {
            journal.write(&"x".repeat(2000));
        }
        let size = |path: &Path| fs::metadata(path).unwrap().len();
        assert!(size(&path) < MAX_JOURNAL + 4096 && size(&older(&path)) < MAX_JOURNAL + 4096);
    }

    #[test]
    fn names_stay_in_their_folder() {
        for name in ["a", "a.service", "send-data_2", "a.b"] {
            assert!(service_name(name).is_ok(), "{name}");
        }
        for name in ["", ".service", "..", "a/b", "a b", "-a", "a@b", "a.timer"] {
            assert!(service_name(name).is_err(), "{name}");
        }
    }
}
