//! Runs the schedules of all cells. A person writes one in the file
//! `schedule` of a cell, outside of what the cell sees. It counts after
//! `cellsh cron apply`, until it is switched off. The programs in a cell have a
//! list of their own, which is short. They see and change only that one.
//!
//! One process in the background looks at the clock. Each job gets a session
//! of its own, whose server writes down how it ended. The same process looks
//! after the services.

use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::{Duration, Instant};

use cellsh_membrane::Json;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use sha2::{Digest, Sha256};

use crate::applied;
use crate::banks::{now, plain};
use crate::cells::{self, existing};
use crate::membrane::{Log, fields, milliseconds, number, read, text, text_of};
use crate::network;
use crate::repository::{Files, Result};
use crate::schedule::{Job, parse};
use crate::services::{self, Keeper};
use crate::session;
use crate::started::{DEPTH, itself};
use crate::turn;

pub const USAGE: &str =
    "       cellsh cron check|apply NAME what the schedule of a cell means, and to let it count
       cellsh cron list NAME        the jobs, how they went and when they run next
       cellsh cron now NAME JOB     run a job now, by its number in the list
       cellsh cron off NAME         switch it off, with the jobs of programs
       cellsh cron drop NAME JOB    take away a job that a program planned
       cellsh cron start            run the schedules, in the background
       cellsh cron run              the same, but stay here
       cellsh cron service          a file for systemd or launchd, to start with the computer";

/// The file, both as a person writes it and as it counts.
const SCHEDULE: &str = "schedule";

/// The jobs that programs planned, and their limits. Nobody may be there to
/// notice that there are more and more.
const PLANNED: &str = "planned";
const MAX_PLANNED: usize = 5;
const PLANNED_WAIT: Duration = Duration::from_mins(10);

/// The folder of a cell for what this writes down.
const FOLDER: &str = "cron";

/// The output of so many jobs is kept.
const MAX_OUTPUTS: u32 = 200;

/// How often to look at the clock and the services. The clock can jump, when
/// the computer has slept.
const LOOK: Duration = Duration::from_millis(200);

/// How long a session has to show up after it started.
const PATIENCE: Duration = Duration::from_secs(3);

/// The screen of a job.
const SIZE: (u16, u16) = (160, 50);

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

pub fn lock(path: &Path) -> Result<File> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(at(folder))?;
    }
    File::options().write(true).create(true).truncate(false).open(path).map_err(at(path))
}

fn try_lock(file: &File) -> Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(format!("the schedules cannot be locked: {error}")),
    }
}

/// Held while jobs of a cell are started, and while its schedule changes.
fn cell_lock(cell: &Path) -> Result<File> {
    let path = cell.join(FOLDER).join("lock");
    let file = lock(&path)?;
    file.lock().map_err(at(&path))?;
    Ok(file)
}

/// Held by the process that runs the schedules and services.
fn runner_lock() -> Result<File> {
    lock(&cells::home()?.join("cron.lock"))
}

pub fn is_running() -> Result<bool> {
    Ok(!try_lock(&runner_lock()?)?)
}

fn is_on(cell: &Path) -> bool {
    [SCHEDULE, PLANNED].iter().any(|name| cell.join(applied::FOLDER).join(name).exists())
}

fn applied(cell: &Path, name: &str) -> Result<Vec<Job>> {
    let text = read(&cell.join(applied::FOLDER).join(name))?;
    Ok(text.map(|text| parse(&text)).transpose()?.unwrap_or_default())
}

/// The jobs that count, and how many of them are those of the person. They
/// come first.
fn all_jobs(cell: &Path) -> Result<(Vec<Job>, usize)> {
    let mut jobs = applied(cell, SCHEDULE)?;
    let count = jobs.len();
    jobs.extend(applied(cell, PLANNED)?);
    Ok((jobs, count))
}

/// What a job is called as a session. A command never runs twice at once,
/// because a session with this name is there already.
fn session_name(job: &Job) -> String {
    let sum = Sha256::digest(job.command.as_bytes());
    let name: String = sum[..4].iter().map(|byte| format!("{byte:02x}")).collect();
    format!("cron-{name}")
}

fn write_down<const N: usize>(cell: &Path, job: &str, what: &str, more: [(&str, Json); N]) -> Result<()> {
    let log = Log { folder: cell.join(FOLDER).join("log") };
    let mut entry =
        fields([("time", text(cellsh_bank::date(now()))), ("job", text(job)), ("what", text(what))]);
    if let Json::Fields(entry) = &mut entry {
        entry.extend(more.map(|(name, value)| (name.to_string(), value)));
    }
    log.add(milliseconds(), &entry)
}

/// How a job ended, told by the server of its session.
pub struct Ended<'a> {
    pub name: &'a str,
    pub number: u32,
    pub status: i32,
    pub time: Duration,
    pub too_long: bool,
    pub output: &'a str,
}

fn output_file(cell: &Path, session: u32) -> PathBuf {
    cell.join(FOLDER).join("output").join(format!("{session}.txt"))
}

pub fn ended(cell: &Path, job: &Ended) -> Result<()> {
    let path = output_file(cell, job.number);
    let folder = path.parent().unwrap_or(cell);
    fs::create_dir_all(folder).map_err(at(folder))?;
    let written = fs::write(&path, job.output).map_err(at(&path));
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let old = entry.path();
        let session =
            old.file_stem().and_then(|name| name.to_str()).and_then(|name| name.parse::<u32>().ok());
        if session.is_some_and(|session| session.saturating_add(MAX_OUTPUTS) <= job.number) {
            // One that stays too long is no harm.
            let _ = fs::remove_file(old);
        }
    }
    let what = if job.too_long { "too long" } else { "ended" };
    let status = Json::parse(&job.status.to_string()).unwrap_or(Json::Null);
    let more =
        [("session", number(job.number.into())), ("status", status), ("seconds", number(job.time.as_secs()))];
    write_down(cell, job.name, what, more).and(written)
}

/// Starts a job in a session of its own. `None` if it still runs since the
/// last time.
fn start_job(name: &str, cell: &Path, job: &Job) -> Result<Option<u32>> {
    let key = session_name(job);
    if turn::find(cell, &key)?.is_some() {
        write_down(cell, &key, "skipped", [("command", text(&job.command))])?;
        return Ok(None);
    }
    let session = turn::new_number(cell)?;
    // Nothing runs that is not written down.
    write_down(
        cell,
        &key,
        "started",
        [("command", text(&job.command)), ("session", number(session.into()))],
    )?;
    let args = ["--name", &key, name, "-c", &job.command].map(str::to_string);
    if let Err(error) = session::start(cell, session, SIZE, Some(job.limit), &args) {
        write_down(cell, &key, "failed", [("session", number(session.into())), ("reason", text(&error))])?;
        return Err(error);
    }
    // Until others see that it runs. It may be done already.
    let start = Instant::now();
    while start.elapsed() < PATIENCE && session::is_there(cell, session) && turn::find(cell, &key)?.is_none()
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(Some(session))
}

/// Starts what a cell has to do in this minute.
fn tick(name: &str, cell: &Path, minute: &ZonedDateTime) -> Result<()> {
    if !is_on(cell) {
        return Ok(());
    }
    let _lock = cell_lock(cell)?;
    for job in all_jobs(cell)?.0.iter().filter(|job| job.is_now(minute)) {
        // It is written down, and must not keep the others from running.
        let _ = start_job(name, cell, job);
    }
    Ok(())
}

fn begin_of_minute(time: &ZonedDateTime) -> Option<ZonedDateTime> {
    time.with().second(0).subsec_nanosecond(0).build().ok()
}

/// Runs the schedules and services until there are none, or for ever if it
/// `stays`.
/// Minutes that are over, because the computer was off, are left out.
fn run(stays: bool) -> Result<()> {
    std::env::set_current_dir("/").map_err(at(Path::new("/")))?;
    let mut last = begin_of_minute(&ZonedDateTime::now());
    let mut keeper = Keeper::default();
    loop {
        keeper.look(&cells::all()?);
        std::thread::sleep(LOOK);
        // The time zone may have been changed.
        let minute = begin_of_minute(&Timestamp::now().to_zoned_datetime(TimeZone::system()));
        if minute == last {
            continue;
        }
        let is_later = minute > last;
        // A clock that was set back a little does nothing twice.
        let is_set_back = match (&last, &minute) {
            (Some(last), Some(minute)) => {
                last.timestamp().as_second() - minute.timestamp().as_second() > 3 * 60 * 60
            }
            _ => true,
        };
        if !is_later && !is_set_back {
            continue;
        }
        last = minute;
        let Some(minute) = &last else { continue };
        let mut is_needed = stays || keeper.is_busy();
        for (name, cell) in cells::all()? {
            is_needed |= is_on(&cell) || services::is_on(&cell);
            if let Err(error) = tick(&name, &cell, minute) {
                eprintln!("cellsh: {name}: {error}");
            }
        }
        if !is_needed {
            return Ok(());
        }
    }
}

fn is_any_on() -> Result<bool> {
    Ok(cells::all()?.iter().any(|(_, cell)| is_on(cell) || services::is_on(cell)))
}

fn run_in_background() -> Result<()> {
    session::go_to_background()?;
    // One may be switched on just when this ends, so it looks again after it
    // has let others in.
    while is_any_on()? {
        let lock = runner_lock()?;
        if !try_lock(&lock)? {
            return Ok(());
        }
        run(false)?;
    }
    Ok(())
}

/// Makes sure that somebody runs the schedules and services.
pub fn start() -> Result<()> {
    if is_running()? {
        return Ok(());
    }
    let failed = |error: io::Error| format!("the schedules cannot be run: {error}");
    itself()
        .map_err(failed)?
        .args(["cron", "run", "--background"])
        // It does not belong to the program that planned something.
        .env_remove(DEPTH)
        .env_remove(network::WITH)
        .env_remove(network::CHAIN)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    let start = Instant::now();
    while !is_running()? {
        if start.elapsed() > PATIENCE {
            return Err("the schedules do not run. `cellsh cron run` shows why".to_string());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// Switches the schedule of a cell off. False if it was off.
pub fn off(name: &str, cell: &Path, why: &str) -> Result<bool> {
    let _lock = cell_lock(cell)?;
    if !is_on(cell) {
        return Ok(false);
    }
    applied::record(
        cell,
        Files::new(),
        |path| path == SCHEDULE || path == PLANNED,
        &format!("{why} {name}"),
    )?;
    Ok(true)
}

fn local(time: &ZonedDateTime) -> String {
    time.strftime("%Y-%m-%d %H:%M").to_string()
}

/// The jobs of a schedule, if each of them can ever run.
pub fn checked(text: &str) -> Result<Vec<Job>> {
    let jobs = parse(text)?;
    let now = ZonedDateTime::now();
    match jobs.iter().position(|job| job.next(&now).is_none()) {
        Some(at) => Err(format!("job {} never runs, since there is no such day", at + 1)),
        None => Ok(jobs),
    }
}

/// The schedule that counts.
pub fn applied_text(cell: &Path) -> Result<Option<String>> {
    read(&cell.join(applied::FOLDER).join(SCHEDULE))
}

/// Lets a schedule count that was checked.
fn apply_text(cell: &Path, text: &str, why: &str) -> Result<()> {
    let lock = cell_lock(cell)?;
    let files = [(SCHEDULE.to_string(), Rc::new(text.as_bytes().to_vec()))].into();
    applied::record(cell, files, |path| path == SCHEDULE, why)?;
    drop(lock);
    start()
}

/// Gives a cell a schedule that was checked, and lets it count.
pub fn give(cell: &Path, text: &str, why: &str) -> Result<()> {
    let path = cell.join(SCHEDULE);
    fs::write(&path, text).map_err(at(&path))?;
    apply_text(cell, text, why)
}

fn check(name: &str, apply: bool) -> Result<()> {
    let cell = existing(name)?;
    let path = cell.join(SCHEDULE);
    let Some(written) = read(&path)? else {
        return Err(format!(
            "{name} has no schedule. Write one in {}, with lines such as:\n*/10 * * * *  /check.sh",
            path.display()
        ));
    };
    let jobs = checked(&written)?;
    if jobs.is_empty() {
        return Err(format!(
            "there is nothing in {}. `cellsh cron off {name}` switches it off",
            path.display()
        ));
    }
    let now = ZonedDateTime::now();
    for (number, job) in jobs.iter().enumerate() {
        println!("{:>3}  {}  {}", number + 1, plain(&job.when), plain(&job.command));
        let mut time = now.clone();
        let mut next = Vec::new();
        while next.len() < 3
            && let Some(found) = job.next(&time)
        {
            next.push(local(&found));
            time = found;
        }
        println!("     next: {}", next.join(", "));
        println!("     ends after {} at most", duration(job.limit));
    }
    println!("Times are in {}.", now.time_zone().iana_name().unwrap_or("the time zone of this computer"));
    if apply {
        apply_text(&cell, &written, &format!("cellsh cron apply {name}"))?;
        println!("This schedule counts from now on.");
    } else if applied_text(&cell)? == Some(written) {
        println!("This schedule counts.");
    } else {
        println!("Nothing is wrong. To use it: cellsh cron apply {name}");
    }
    Ok(())
}

/// Whether a job never runs again sooner than a planned one may.
fn is_seldom(job: &Job) -> bool {
    let mut time = ZonedDateTime::now();
    for count in 0..100 {
        let Some(next) = job.next(&time) else { break };
        if count > 0
            && next.timestamp().as_second() - time.timestamp().as_second() < PLANNED_WAIT.as_secs() as i64
        {
            return false;
        }
        time = next;
    }
    true
}

fn keep_planned(name: &str, cell: &Path, jobs: &[Job], why: &str) -> Result<()> {
    let text: String = jobs.iter().map(|job| format!("{} {}\n", job.when, job.command)).collect();
    let files = if jobs.is_empty() {
        Files::new()
    } else {
        [(PLANNED.to_string(), Rc::new(text.into_bytes()))].into()
    };
    applied::record(cell, files, |path| path == PLANNED, &format!("cellsh cron {why} {name}")).map(|_| ())
}

fn add(name: &str, cell: &Path, when: &str, command: &str) -> Result<()> {
    let job = parse(&format!("{when} {command}"))?.into_iter().next();
    let job = job.filter(|job| job.command == command.trim());
    // Such as with a new line in it, or six parts.
    let job = job.ok_or("a job needs five parts for its time, and a command in one line")?;
    let next = job.next(&ZonedDateTime::now()).ok_or("this job never runs, since there is no such day")?;
    if !is_seldom(&job) {
        return Err(format!("a job may run every {} at most", duration(PLANNED_WAIT)));
    }
    let lock = cell_lock(cell)?;
    if all_jobs(cell)?.0.iter().any(|other| other.command == job.command) {
        return Err("there is a job with this command already".to_string());
    }
    let mut jobs = applied(cell, PLANNED)?;
    if jobs.len() >= MAX_PLANNED {
        return Err(format!("there may be {MAX_PLANNED} jobs at most"));
    }
    jobs.push(job);
    keep_planned(name, cell, &jobs, "add")?;
    drop(lock);
    start()?;
    println!("Runs for the first time {}.", local(&next));
    Ok(())
}

/// Takes a planned job away. `before` is how many others come first in the
/// list that somebody looks at.
fn drop_job(name: &str, cell: &Path, job: &str, before: usize) -> Result<()> {
    let _lock = cell_lock(cell)?;
    let mut jobs = applied(cell, PLANNED)?;
    let at = job.parse::<usize>().ok().and_then(|number| number.checked_sub(before + 1));
    let at = at.filter(|at| *at < jobs.len()).ok_or_else(|| format!("no program planned a job {job}"))?;
    let gone = jobs.remove(at);
    keep_planned(name, cell, &jobs, "drop")?;
    println!("Took away: {}", plain(&gone.command));
    Ok(())
}

/// What a program in the cell may do. It learns nothing of the machine.
pub fn for_program(name: &str, words: &[String]) -> Result<()> {
    let cell = existing(name)?;
    match words.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["list"] => {
            let entries = entries(&cell)?;
            for (count, job) in applied(&cell, PLANNED)?.iter().enumerate() {
                println!("{:>3}  {}  {}", count + 1, plain(&job.when), plain(&job.command));
                let last = last(&cell, job, &entries)?.into_iter().map(|(line, _)| line);
                for line in last.chain([next(job)]) {
                    println!("     {}", plain(&line));
                }
            }
            Ok(())
        }
        // The job would have more rights than what plans it.
        ["add", ..] if network::only_with().is_some() => {
            Err("another cell led to this, so it cannot plan jobs".to_string())
        }
        ["add", when, command] => add(name, &cell, when, command),
        ["drop", job] => drop_job(name, &cell, job, 0),
        _ => Err("a program can only list, add and drop jobs".to_string()),
    }
}

fn duration(time: Duration) -> String {
    match time.as_secs() {
        seconds if seconds >= 3600 && seconds.is_multiple_of(3600) => format!("{} h", seconds / 3600),
        seconds if seconds >= 60 && seconds.is_multiple_of(60) => format!("{} min", seconds / 60),
        seconds => format!("{seconds} s"),
    }
}

fn entries(cell: &Path) -> Result<Vec<Json>> {
    let folder = cell.join(FOLDER).join("log");
    let mut days: Vec<PathBuf> =
        fs::read_dir(&folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    days.sort();
    let mut entries = Vec::new();
    for day in days {
        // A line that was cut off says nothing.
        entries.extend(read(&day)?.unwrap_or_default().lines().filter_map(|line| Json::parse(line).ok()));
    }
    Ok(entries)
}

/// How a job went the last time, and in which session.
fn last(cell: &Path, job: &Job, entries: &[Json]) -> Result<Option<(String, Option<u32>)>> {
    let key = session_name(job);
    let Some(entry) = entries.iter().rev().find(|entry| text_of(entry, "job") == Some(&key)) else {
        return Ok(None);
    };
    let get = |name| entry.field(name).map(Json::to_string).unwrap_or_default();
    let time = text_of(entry, "time").and_then(|time| time.parse::<Timestamp>().ok());
    let time = time.map(|time| local(&time.to_zoned_datetime(TimeZone::system()))).unwrap_or_default();
    let session = get("session");
    let is_there = turn::find(cell, &key)?.is_some();
    let how = match text_of(entry, "what") {
        Some("started") if is_there => format!("runs in session {session}"),
        Some("started") => format!("session {session} was cut off"),
        Some("skipped") => "skipped, since it still ran".to_string(),
        Some("failed") => format!("did not start: {}", text_of(entry, "reason").unwrap_or_default()),
        Some("too long") => format!("stopped after {} s, which was too long", get("seconds")),
        _ if get("status") == "0" => format!("went well, in {} s", get("seconds")),
        _ => format!("FAILED with {}, after {} s", get("status"), get("seconds")),
    };
    Ok(Some((format!("last: {time}  {how}"), session.parse().ok())))
}

fn next(job: &Job) -> String {
    format!("next: {}", job.next(&ZonedDateTime::now()).map_or("never".to_string(), |time| local(&time)))
}

fn list(name: &str) -> Result<()> {
    let cell = existing(name)?;
    if !is_on(&cell) {
        println!("The schedule of {name} is off.");
        return Ok(());
    }
    let (jobs, of_person) = all_jobs(&cell)?;
    let entries = entries(&cell)?;
    let mut output = io::stdout().lock();
    for (count, job) in jobs.iter().enumerate() {
        let mut lines = vec![format!("{:>3}  {}  {}", count + 1, job.when, job.command)];
        if count >= of_person {
            lines.push("     by a program in the cell".to_string());
        }
        if let Some((how, session)) = last(&cell, job, &entries)? {
            lines.push(format!("     {how}"));
            if let Some(path) =
                session.map(|session| output_file(&cell, session)).filter(|path| path.exists())
            {
                lines.push(format!("     output: {}", path.display()));
            }
        }
        lines.push(format!("     {}", next(job)));
        for line in lines {
            if writeln!(output, "{}", plain(&line)).is_err() {
                return Ok(());
            }
        }
    }
    drop(output);
    if read(&cell.join(SCHEDULE))? != read(&cell.join(applied::FOLDER).join(SCHEDULE))? {
        println!("The file was changed since then. To use it: cellsh cron apply {name}");
    }
    if !is_running()? {
        println!(
            "NOTHING RUNS NOW: the process for schedules is not there. Start it with: cellsh cron start"
        );
    }
    Ok(())
}

fn now_command(name: &str, job: &str) -> Result<()> {
    let cell = existing(name)?;
    if !is_on(&cell) {
        return Err(format!("the schedule of {name} is off"));
    }
    let (jobs, _) = all_jobs(&cell)?;
    let wanted = job.parse::<usize>().ok().and_then(|number| jobs.get(number.checked_sub(1)?));
    let wanted =
        wanted.ok_or_else(|| format!("there is no job {job}. `cellsh cron list {name}` shows them"))?;
    let _lock = cell_lock(&cell)?;
    match start_job(name, &cell, wanted)? {
        Some(session) => {
            println!("Runs in session {session}. To look: cellsh attach {name} {session} --watch")
        }
        None => return Err("it still runs since the last time".to_string()),
    }
    Ok(())
}

/// Writes a file for systemd, or for launchd on macOS, that keeps a command of
/// cellsh running.
pub fn print_service(about: &str, command: &str) -> Result<()> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?.display().to_string();
    let data = cells::home()?;
    let data = data.parent().unwrap_or(&data).display().to_string();
    let file = if cfg!(target_os = "macos") {
        for_launchd(&program, &data, command)
    } else {
        for_systemd(&program, &data, about, command)?
    };
    println!("{file}");
    Ok(())
}

fn for_systemd(program: &str, data: &str, about: &str, command: &str) -> Result<String> {
    // systemd gives these a meaning of their own.
    if let Some(name) = [program, data].into_iter().find(|name| name.contains(['"', '\\', '%', '$', '\n'])) {
        return Err(format!("{name:?}: this name cannot be used for systemd"));
    }
    Ok(format!(
        "[Unit]
Description={about}

[Service]
Environment=\"XDG_DATA_HOME={data}\"
ExecStart=\"{program}\" {command}
Restart=always
# What runs goes on when this starts again.
KillMode=process

[Install]
WantedBy=default.target"
    ))
}

fn for_launchd(program: &str, data: &str, command: &str) -> String {
    let safe = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let words: String = std::iter::once(program)
        .chain(command.split(' '))
        .map(|word| format!("<string>{}</string>", safe(word)))
        .collect();
    // The first word of the command tells the two services apart.
    let which = command.split(' ').next().unwrap_or_default();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.github.styrops.cellsh.{which}</string>
  <key>ProgramArguments</key><array>{words}</array>
  <key>EnvironmentVariables</key><dict><key>XDG_DATA_HOME</key><string>{}</string></dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <!-- What runs goes on when this starts again. -->
  <key>AbandonProcessGroup</key><true/>
</dict>
</plist>"#,
        safe(data)
    )
}

pub fn command(args: &[&str]) -> Result<()> {
    match args {
        ["check", name] => check(name, false),
        ["apply", name] => check(name, true),
        ["list", name] => list(name),
        ["now", name, job] => now_command(name, job),
        ["drop", name, job] => {
            let cell = existing(name)?;
            drop_job(name, &cell, job, applied(&cell, SCHEDULE)?.len())
        }
        ["off", name] => {
            let was_on = off(name, &existing(name)?, "cellsh cron off")?;
            println!("The schedule of {name} {} off.", if was_on { "is" } else { "was" });
            Ok(())
        }
        ["start"] if !is_any_on()? => Err("no cell has a schedule or a service that is on".to_string()),
        ["start"] => start(),
        ["run", "--background"] => run_in_background(),
        ["run"] => {
            let lock = runner_lock()?;
            // Takes over when the one in the background is done.
            lock.lock().map_err(|error| error.to_string())?;
            run(true)
        }
        ["service"] => print_service("Schedules and services of cellsh", "cron run"),
        _ => Err(format!("usage:\n{USAGE}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{for_launchd, for_systemd};

    #[test]
    fn the_files_that_start_with_the_computer() {
        let file = for_systemd("/bin/cellsh", "/data", "About", "cron run").unwrap();
        assert!(file.contains("ExecStart=\"/bin/cellsh\" cron run\n"), "{file}");
        assert!(for_systemd("/a%b", "/data", "About", "cron run").is_err());
        let file = for_launchd("/a & b/cellsh", "/data", "network run");
        assert!(file.contains("cellsh.network</string>"), "{file}");
        assert!(
            file.contains("<string>/a &amp; b/cellsh</string><string>network</string><string>run</string>"),
            "{file}"
        );
    }
}
