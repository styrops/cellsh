//! What several cells do, as it happens: what their services write, which
//! commands run, and what they ask others. It is all in the logs of the cells
//! already, so this only reads.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cellsh_bank::date;
use cellsh_membrane::Json;

use crate::banks::{now, plain};
use crate::log;
use crate::membrane::{self, text_of};
use crate::repository::Result;
use crate::services;

const LOOK: Duration = Duration::from_millis(200);

/// Longer lines are cut. All of it is in the logs.
const MAX_LINE: usize = 300;

#[derive(Clone, Copy)]
enum Kind {
    Service,
    Command,
    Request,
    Conversation,
}

/// Where agents write down their conversations, as the agent of cellsh does.
const TRANSCRIPTS: &str = "transcripts";

/// The logs of a cell that are there now.
fn logs(cell: &Path) -> Vec<(Kind, PathBuf)> {
    let folders = [
        (Kind::Service, services::journal_folder(cell), "log"),
        (Kind::Command, cell.join("tree").join(log::FOLDER), "log"),
        (Kind::Request, membrane::log_folder(cell), "jsonl"),
        (Kind::Conversation, cell.join("tree").join(TRANSCRIPTS), "md"),
    ];
    let mut found = Vec::new();
    for (kind, folder, end) in folders {
        // Programs in the cell make some of them. A link could lead out of it.
        if !fs::symlink_metadata(&folder).is_ok_and(|folder| folder.is_dir()) {
            continue;
        }
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let files = entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()));
        let files = files.map(|entry| entry.path());
        let is_log = |path: &PathBuf| path.extension().is_some_and(|extension| extension == end);
        found.extend(files.filter(is_log).map(|path| (kind, path)));
    }
    found
}

/// How far each log was read.
pub struct Seen(BTreeMap<PathBuf, u64>);

impl Seen {
    pub fn now(cells: impl Iterator<Item = PathBuf>) -> Self {
        let logs = cells.flat_map(|cell| logs(&cell));
        Seen(logs.map(|(_, path)| (path.clone(), fs::metadata(&path).map_or(0, |file| file.len()))).collect())
    }

    /// What is new in a log: whole lines, and the start of one that is not
    /// over. That one comes again.
    fn read(&mut self, path: &Path) -> io::Result<(Vec<String>, String)> {
        let size = fs::metadata(path)?.len();
        let seen = self.0.entry(path.to_path_buf()).or_default();
        if size < *seen {
            // Another file was begun.
            *seen = 0;
        }
        if size == *seen {
            return Ok(Default::default());
        }
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(*seen))?;
        let mut new = Vec::new();
        file.read_to_end(&mut new)?;
        let whole = new.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
        *seen += whole as u64;
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        Ok((text(&new[..whole]).lines().map(str::to_string).collect(), text(&new[whole..])))
    }
}

pub struct Watch {
    /// Their names in the network, and where they are.
    cells: Vec<(String, PathBuf)>,
    seen: Seen,
    /// Logs with a command at the end that was shown, and still runs.
    begun: BTreeSet<PathBuf>,
    /// Requests without an answer yet, by their number.
    open: BTreeMap<String, String>,
    interrupted: Arc<AtomicBool>,
    /// Also conversations and bodies, and nothing is cut.
    shows_all: bool,
}

impl Watch {
    /// From now on Ctrl-C only ends `until`. Another one ends all of cellsh.
    pub fn new(cells: Vec<(String, PathBuf)>, seen: Seen, shows_all: bool) -> Result<Self> {
        let interrupted = Arc::new(AtomicBool::new(false));
        let pressed = Arc::clone(&interrupted);
        ctrlc::set_handler(move || {
            if pressed.swap(true, Ordering::Relaxed) {
                std::process::exit(130);
            }
        })
        .map_err(|error| error.to_string())?;
        Ok(Watch { cells, seen, begun: BTreeSet::new(), open: BTreeMap::new(), interrupted, shows_all })
    }

    /// Shows what happens. True once it `is_over`, and false if the person
    /// ends it, or cannot see it any more.
    pub fn until(&mut self, is_over: impl Fn(&[(String, PathBuf)]) -> bool) -> bool {
        loop {
            let over = is_over(&self.cells);
            let is_seen = self.show();
            if over {
                return true;
            }
            if !is_seen || self.interrupted.load(Ordering::Relaxed) {
                return false;
            }
            std::thread::sleep(LOOK);
        }
    }

    /// Shows what is new. False if nobody can read it.
    pub fn show(&mut self) -> bool {
        let width = self.cells.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
        let mut lines = Vec::new();
        for (name, cell) in self.cells.clone() {
            for (kind, path) in logs(&cell) {
                if matches!(kind, Kind::Conversation) && !self.shows_all {
                    continue;
                }
                // One that is just being replaced is there the next time.
                let Ok((whole, rest)) = self.seen.read(&path) else { continue };
                let said = match kind {
                    Kind::Service => service(&path, &whole),
                    Kind::Command => self.commands(&path, &whole, &rest),
                    Kind::Request => self.requests(&whole),
                    Kind::Conversation => conversation(&whole),
                };
                lines.extend(said.into_iter().map(|(time, line)| (time, name.clone(), line)));
            }
        }
        lines.sort_by(|a, b| a.0.cmp(&b.0));
        let shows_all = self.shows_all;
        let mut output = io::stdout().lock();
        let mut write = |(_, name, line): &(String, String, String)| {
            // It comes from programs in the cell.
            let line = plain(line);
            let cut = line.char_indices().nth(MAX_LINE).map(|(at, _)| at).filter(|_| !shows_all);
            let (line, more) = cut.map_or((line.as_str(), ""), |at| (&line[..at], " ..."));
            writeln!(output, "{name:<width$}  {line}{more}")
        };
        lines.iter().try_for_each(&mut write).and_then(|()| output.flush()).is_ok()
    }

    /// A command is shown when it starts, and again only if it fails.
    fn commands(&mut self, path: &Path, whole: &[String], rest: &str) -> Vec<(String, String)> {
        let mut lines = Vec::new();
        for line in whole.iter().map(String::as_str).chain([rest]) {
            let parts: Vec<&str> = line.split('\t').collect();
            let (&[time, who, command], status) = (match parts.as_slice() {
                [start @ .., status] if start.len() == 3 => (start, Some(*status)),
                start => (start, None),
            }) else {
                continue;
            };
            // The service itself says that it started.
            if who == "service" {
                continue;
            }
            let was_shown = self.begun.remove(path);
            if !was_shown {
                lines.push((time.to_string(), format!("$ {command}")));
            }
            match status {
                None => drop(self.begun.insert(path.to_path_buf())),
                Some("0") => {}
                Some(status) => lines.push((time.to_string(), format!("ended with {status}: {command}"))),
            }
        }
        lines
    }

    /// Requests are shown when they are over. What another of these cells
    /// asked for is shown there already.
    fn requests(&mut self, whole: &[String]) -> Vec<(String, String)> {
        let mut lines = Vec::new();
        for entry in whole.iter().filter_map(|line| Json::parse(line).ok()) {
            let get = |name| text_of(&entry, name).unwrap_or_default().to_string();
            let is_from_here = |who: &str| {
                who.strip_prefix("cell ").is_some_and(|who| self.cells.iter().any(|(name, _)| name == who))
            };
            // Longer ones are not in the log.
            let body = text_of(&entry, "body").filter(|_| self.shows_all);
            let body = body.map(|body| format!(" with {body}")).unwrap_or_default();
            let request = get("request") + &body;
            let line = match get("what").as_str() {
                "sent" => {
                    self.open.insert(get("id"), request);
                    continue;
                }
                "arrived" if !is_from_here(&get("program")) => {
                    self.open.insert(get("id"), format!("{} asked: {request}", get("program")));
                    continue;
                }
                "answer" => match self.open.remove(&get("id")) {
                    Some(request) => format!("{request}: {}", membrane::outcome(&entry)),
                    None => continue,
                },
                "stopped" => format!("STOPPED {request} by {}: {}", get("program"), get("reason")),
                "worked" => format!("{}: {}", get("request"), get("reason")),
                _ => continue,
            };
            lines.push((get("time"), line));
        }
        lines
    }
}

/// A transcript has no times, so it is as if it was said just now.
fn conversation(whole: &[String]) -> Vec<(String, String)> {
    let said = whole.iter().filter(|line| !line.trim().is_empty());
    said.map(|line| (date(now()), format!("| {line}"))).collect()
}

fn service(path: &Path, whole: &[String]) -> Vec<(String, String)> {
    let name = path.file_stem().and_then(|name| name.to_str()).unwrap_or_default();
    let line = |line: &String| {
        let (time, said) = line.split_once(' ')?;
        let said = said.strip_prefix("cellsh: ").unwrap_or(said);
        Some((time.to_string(), format!("{name}{}: {said}", services::END)))
    };
    whole.iter().filter_map(line).collect()
}
