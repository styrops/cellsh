//! Runs the schedules of all cells. A person writes one in the file
//! `schedule` of a cell, outside of what the cell sees. It counts after
//! `cellsh cron apply`, until it is switched off.
//!
//! One process in the background looks at the clock. Each job gets a session
//! of its own, whose server writes down how it ended.

use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
use crate::repository::{Files, Result};
use crate::schedule::{Job, parse};
use crate::session;
use crate::turn;

pub const USAGE: &str =
    "       cellsh cron check|apply NAME what the schedule of a cell means, and to let it count
       cellsh cron list NAME        the jobs, how they went and when they run next
       cellsh cron now NAME JOB     run a job now, by its number in the list
       cellsh cron off NAME
       cellsh cron start            run the schedules, in the background
       cellsh cron run              the same, but stay here
       cellsh cron service          a file for systemd, to start with the computer";

/// The file, both as a person writes it and as it counts.
const SCHEDULE: &str = "schedule";

/// The folder of a cell for what this writes down.
const FOLDER: &str = "cron";

/// The output of so many jobs is kept.
const MAX_OUTPUTS: u32 = 200;

/// How often to look at the clock. It can jump, when the computer has slept.
const LOOK: Duration = Duration::from_secs(1);

/// How long a session has to show up after it started.
const PATIENCE: Duration = Duration::from_secs(3);

/// The screen of a job.
const SIZE: (u16, u16) = (160, 50);

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

fn lock(path: &Path) -> Result<File> {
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

/// Held by the process that runs the schedules.
fn runner_lock() -> Result<File> {
    lock(&cells::home()?.join("cron.lock"))
}

fn is_running() -> Result<bool> {
    Ok(!try_lock(&runner_lock()?)?)
}

/// The schedule that counts, or `None` if it is off.
fn applied(cell: &Path) -> Result<Option<Vec<Job>>> {
    read(&cell.join(applied::FOLDER).join(SCHEDULE))?.map(|text| parse(&text)).transpose()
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
    if !cell.join(applied::FOLDER).join(SCHEDULE).exists() {
        return Ok(());
    }
    let _lock = cell_lock(cell)?;
    for job in applied(cell)?.unwrap_or_default().iter().filter(|job| job.is_now(minute)) {
        // It is written down, and must not keep the others from running.
        let _ = start_job(name, cell, job);
    }
    Ok(())
}

fn begin_of_minute(time: &ZonedDateTime) -> Option<ZonedDateTime> {
    time.with().second(0).subsec_nanosecond(0).build().ok()
}

/// Runs the schedules until there are none, or for ever if it `stays`.
/// Minutes that are over, because the computer was off, are left out.
fn run(stays: bool) -> Result<()> {
    std::env::set_current_dir("/").map_err(at(Path::new("/")))?;
    let mut last = begin_of_minute(&ZonedDateTime::now());
    loop {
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
        let mut is_needed = stays;
        for (name, cell) in cells::all()? {
            is_needed |= cell.join(applied::FOLDER).join(SCHEDULE).exists();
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
    Ok(cells::all()?.iter().any(|(_, cell)| cell.join(applied::FOLDER).join(SCHEDULE).exists()))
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

/// Makes sure that somebody runs the schedules.
fn start() -> Result<()> {
    if is_running()? {
        return Ok(());
    }
    let failed = |error: io::Error| format!("the schedules cannot be run: {error}");
    Command::new(std::env::current_exe().map_err(failed)?)
        .args(["cron", "run", "--background"])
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
    if !cell.join(applied::FOLDER).join(SCHEDULE).exists() {
        return Ok(false);
    }
    applied::record(cell, Files::new(), |path| path == SCHEDULE, &format!("{why} {name}"))?;
    Ok(true)
}

fn local(time: &ZonedDateTime) -> String {
    time.strftime("%Y-%m-%d %H:%M").to_string()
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
    let jobs = parse(&written)?;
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
        if next.is_empty() {
            return Err(format!("job {} never runs, since there is no such day", number + 1));
        }
        println!("     next: {}", next.join(", "));
        println!("     ends after {} at most", duration(job.limit));
    }
    println!("Times are in {}.", now.time_zone().iana_name().unwrap_or("the time zone of this computer"));
    if apply {
        let lock = cell_lock(&cell)?;
        let files = [(SCHEDULE.to_string(), Rc::new(written.into_bytes()))].into();
        applied::record(&cell, files, |path| path == SCHEDULE, &format!("cellsh cron apply {name}"))?;
        drop(lock);
        start()?;
        println!("This schedule counts from now on.");
    } else if read(&cell.join(applied::FOLDER).join(SCHEDULE))? == Some(written) {
        println!("This schedule counts.");
    } else {
        println!("Nothing is wrong. To use it: cellsh cron apply {name}");
    }
    Ok(())
}

fn duration(time: Duration) -> String {
    match time.as_secs() {
        seconds if seconds >= 3600 && seconds.is_multiple_of(3600) => format!("{} h", seconds / 3600),
        seconds if seconds >= 60 && seconds.is_multiple_of(60) => format!("{} min", seconds / 60),
        seconds => format!("{seconds} s"),
    }
}

/// How each job went the last time, from the log.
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

fn list(name: &str) -> Result<()> {
    let cell = existing(name)?;
    let Some(jobs) = applied(&cell)? else {
        println!("The schedule of {name} is off.");
        return Ok(());
    };
    let entries = entries(&cell)?;
    let now = ZonedDateTime::now();
    let mut output = io::stdout().lock();
    for (count, job) in jobs.iter().enumerate() {
        let key = session_name(job);
        let mut lines = vec![format!("{:>3}  {}  {}", count + 1, job.when, job.command)];
        for entry in entries.iter().rev().filter(|entry| text_of(entry, "job") == Some(&key)).take(1) {
            let get = |name| entry.field(name).map(Json::to_string).unwrap_or_default();
            let time = text_of(entry, "time").and_then(|time| time.parse::<Timestamp>().ok());
            let time =
                time.map(|time| local(&time.to_zoned_datetime(now.time_zone().clone()))).unwrap_or_default();
            let session = get("session");
            let is_there = turn::find(&cell, &key)?.is_some();
            let how = match text_of(entry, "what") {
                Some("started") if is_there => format!("runs in session {session}"),
                Some("started") => format!("session {session} was cut off"),
                Some("skipped") => "skipped, since it still ran".to_string(),
                Some("failed") => format!("did not start: {}", text_of(entry, "reason").unwrap_or_default()),
                Some("too long") => format!("stopped after {} s, which was too long", get("seconds")),
                _ if get("status") == "0" => format!("went well, in {} s", get("seconds")),
                _ => format!("FAILED with {}, after {} s", get("status"), get("seconds")),
            };
            lines.push(format!("     last: {time}  {how}"));
            if let Ok(session) = session.parse()
                && output_file(&cell, session).exists()
            {
                lines.push(format!("     output: {}", output_file(&cell, session).display()));
            }
        }
        lines.push(format!("     next: {}", job.next(&now).map_or("never".to_string(), |time| local(&time))));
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
    let jobs = applied(&cell)?.ok_or_else(|| format!("the schedule of {name} is off"))?;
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

fn service() -> Result<()> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?.display().to_string();
    let data = cells::home()?;
    let data = data.parent().unwrap_or(&data).display().to_string();
    // systemd gives these a meaning of their own.
    if let Some(name) = [&program, &data].into_iter().find(|name| name.contains(['"', '\\', '%', '$', '\n']))
    {
        return Err(format!("{name:?}: this name cannot be used for systemd"));
    }
    println!(
        "[Unit]
Description=Schedules of cellsh

[Service]
Environment=\"XDG_DATA_HOME={data}\"
ExecStart=\"{program}\" cron run
Restart=always
# What runs goes on when this starts again.
KillMode=process

[Install]
WantedBy=default.target"
    );
    Ok(())
}

pub fn command(args: &[&str]) -> Result<()> {
    match args {
        ["check", name] => check(name, false),
        ["apply", name] => check(name, true),
        ["list", name] => list(name),
        ["now", name, job] => now_command(name, job),
        ["off", name] => {
            let was_on = off(name, &existing(name)?, "cellsh cron off")?;
            println!("The schedule of {name} {} off.", if was_on { "is" } else { "was" });
            Ok(())
        }
        ["start"] if !is_any_on()? => Err("no cell has a schedule that is on".to_string()),
        ["start"] => start(),
        ["run", "--background"] => run_in_background(),
        ["run"] => {
            let lock = runner_lock()?;
            // Takes over when the one in the background is done.
            lock.lock().map_err(|error| error.to_string())?;
            run(true)
        }
        ["service"] => service(),
        _ => Err(format!("usage:\n{USAGE}")),
    }
}
