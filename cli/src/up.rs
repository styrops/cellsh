//! Several cells and their network from one file, `cells.yaml`. It says how
//! they should be, and `cellsh up` does what is missing. A person sees that
//! first, and says yes to all rights at once. Then it shows what the cells do,
//! until the person ends them.
//!
//! Next to the file is a folder for each cell with what goes into it. A login
//! is only a path there: the secret is read here and never put in a cell.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Component, Path, PathBuf};

use cellsh_membrane::{COMMON, Json, Rules, Scheme, Segment, abilities};
use cellsh_shell::files::Files;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::banks::plain;
use crate::cells::{self, Cell, PROTECTED, Settings, agrees, plain_lines, write_draft};
use crate::cron;
use crate::kubeconfig;
use crate::login::{self, Login};
use crate::membrane::{self, Accepted, RuleFile, draft, fields, read, text, text_of};
use crate::network;
use crate::repository::{Result, replace};
use crate::root::{self, Root};
use crate::services;
use crate::turn;
use crate::unit;
use crate::watch::{Seen, Watch};

pub const USAGE: &str =
    "       cellsh up [--yes] [--verbose]  make the cells in cells.yaml, or what is new there, and show
                                    what they do. Ctrl-C ends them. --verbose also shows all that
                                    their agents say and think
       cellsh up -d [--yes]         the same, but they run in the background
       cellsh up --check            only say what it would do
       cellsh down                  end all that runs in them. They stay, with their files
       cellsh ps                    what runs in them
       each with -f FILE for another file than cells.yaml";

const FILE: &str = "cells.yaml";

/// Where an agent in the cell finds its prompt.
const PROMPT: &str = "/etc/prompt.md";

/// In the folder of a cell: what `up` put there the last time.
const RECORD: &str = "up";

/// In the folder of a cell, as long as nobody answers for it.
const DOWN: &str = "down";

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

/// Whether a cell is down, so others in its network do not reach it.
pub fn is_down(cell: &Path) -> bool {
    cell.join(DOWN).exists()
}

/// The file. What it does not know is an error, so nobody relies on something
/// that does nothing.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    network: String,
    #[serde(default)]
    logins: BTreeMap<String, Source>,
    cells: BTreeMap<String, Wanted>,
}

/// Where a login comes from. All but the address and the names are paths.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    kubeconfig: Option<String>,
    context: Option<String>,
    address: Option<String>,
    token: Option<String>,
    user: Option<String>,
    password: Option<String>,
    header: Option<String>,
    secret: Option<String>,
    certificate: Option<String>,
    key: Option<String>,
    authority: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Wanted {
    purpose: String,
    /// What an agent in the cell is told, besides what all agents are.
    prompt: String,
    /// From the folder of the cell to a path in the cell.
    files: BTreeMap<String, String>,
    /// Files, or the names of programs that come with rules.
    rules: Vec<String>,
    services: Vec<String>,
    schedule: Option<String>,
}

fn sum(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What `up` did in a cell the last time.
#[derive(Default)]
struct Record {
    network: String,
    /// The hash of each file, by its path in the cell.
    files: BTreeMap<String, String>,
    services: Vec<String>,
    /// The hash of the schedule that a person said yes to.
    schedule: String,
}

impl Record {
    fn load(cell: &Path) -> Result<Option<Self>> {
        let path = cell.join(RECORD);
        let Some(written) = read(&path)? else { return Ok(None) };
        let read = || {
            let json = Json::parse(&written).ok()?;
            let Json::Fields(files) = json.field("files")? else { return None };
            let hash = |(path, hash): &(String, Json)| match hash {
                Json::Text(hash) => Some((path.clone(), hash.clone())),
                _ => None,
            };
            let services = text_of(&json, "services")?.split_whitespace().map(str::to_string);
            Some(Record {
                network: text_of(&json, "network")?.to_string(),
                files: files.iter().map(hash).collect::<Option<_>>()?,
                services: services.collect(),
                schedule: text_of(&json, "schedule")?.to_string(),
            })
        };
        read().map(Some).ok_or_else(|| format!("{} is damaged", path.display()))
    }

    fn written(&self) -> String {
        let files = self.files.iter().map(|(path, hash)| (path.clone(), text(hash)));
        let json = fields([
            ("network", text(&self.network)),
            ("files", Json::Fields(files.collect())),
            ("services", text(self.services.join(" "))),
            ("schedule", text(&self.schedule)),
        ]);
        format!("{json}\n")
    }

    fn save(&self, cell: &Path) -> Result<()> {
        replace(cell, &cell.join(RECORD), self.written().as_bytes())
    }
}

/// The file, and where it is.
struct Project {
    plan: Plan,
    folder: PathBuf,
}

impl Project {
    fn open(file: &str) -> Result<Self> {
        let path = Path::new(file);
        let written = read(path)?.ok_or_else(|| format!("there is no {file} here. -f names another file"))?;
        let plan: Plan = serde_yaml_ng::from_str(&written).map_err(|error| format!("{file}: {error}"))?;
        if !cellsh_network::is_name(&plan.network) {
            return Err(format!(
                "{file}: {:?} cannot be the name of a network. Use small letters, digits and -",
                plan.network
            ));
        }
        for name in plan.cells.keys() {
            if !cellsh_network::is_name(name) || !cells::is_name(&format!("{}-{name}", plan.network)) {
                return Err(format!(
                    "{file}: {name:?} cannot be the name of a cell in a network. Use small letters, digits and -"
                ));
            }
        }
        let path = path.canonicalize().map_err(at(path))?;
        let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
        Ok(Project { plan, folder })
    }

    /// What a cell is called on this computer, so two networks can both have
    /// an `agent`.
    fn whole_name(&self, name: &str) -> String {
        format!("{}-{name}", self.plan.network)
    }

    /// The cell if it is there, with what `up` did in it.
    fn cell(&self, name: &str) -> Result<Option<(PathBuf, Record)>> {
        let whole = self.whole_name(name);
        let Some(cell) = cells::find(&whole) else { return Ok(None) };
        match Record::load(&cell)?.filter(|record| record.network == self.plan.network) {
            Some(record) => Ok(Some((cell, record))),
            None => Err(format!("there is a cell {whole} already, which `cellsh up` did not make")),
        }
    }

    /// A file for a cell. It has to be in the folder of `cells.yaml`, so
    /// nothing else of this computer gets into a cell.
    fn own_file(&self, cell: &str, path: &str) -> Result<PathBuf> {
        let given = self.folder.join(cell).join(path);
        let real = given.canonicalize().map_err(at(&given))?;
        if path.starts_with("~/") || !real.starts_with(&self.folder) {
            return Err(format!(
                "{path} is not in {}. Only what is there can go into a cell. A secret belongs in `logins`",
                self.folder.display()
            ));
        }
        Ok(real)
    }

    fn own_text(&self, cell: &str, path: &str) -> Result<String> {
        let path = self.own_file(cell, path)?;
        fs::read_to_string(&path).map_err(at(&path))
    }

    /// A path of the person who starts this, for logins only.
    fn any_file(&self, path: &str) -> Result<PathBuf> {
        match path.strip_prefix("~/") {
            Some(rest) => Ok(std::env::home_dir().ok_or("there is no home folder")?.join(rest)),
            None => Ok(self.folder.join(path)),
        }
    }

    /// The file of a login, and where its secret is read from.
    fn login(&self, source: &Source) -> Result<(String, String)> {
        let text = |path: &String| {
            let path = self.any_file(path)?;
            fs::read_to_string(&path).map_err(at(&path))
        };
        let secret = |path: &String| {
            let shown = self.any_file(path)?;
            login::checked_secret(&text(path)?).map_err(|error| format!("{}: {error}", shown.display()))
        };
        let Source {
            kubeconfig,
            context,
            address,
            token,
            user,
            password,
            header,
            secret: other,
            certificate,
            key,
            authority,
        } = source;
        if let Some(path) = kubeconfig {
            let others = [address, token, user, password, header, other, certificate, key, authority];
            if others.iter().any(|other| other.is_some()) {
                return Err("with a kubeconfig, there can only be a context".to_string());
            }
            let (address, parts) = kubeconfig::read(&self.any_file(path)?, context.as_deref())?;
            return Ok((login::written(&address, parts)?, path.clone()));
        }
        let address = address.as_ref().ok_or("it needs an address, or a kubeconfig")?;
        let (mut parts, from) = match (token, user, password, header, other, certificate, key) {
            (Some(token), None, None, None, None, None, None) => {
                (vec![("secret", secret(token)?)], token.clone())
            }
            (None, Some(user), Some(password), None, None, None, None) => {
                (vec![("user", user.clone()), ("secret", secret(password)?)], password.clone())
            }
            (None, None, None, Some(header), Some(other), None, None) => {
                (vec![("header", header.clone()), ("secret", secret(other)?)], other.clone())
            }
            (None, None, None, None, None, Some(certificate), Some(key)) => {
                (vec![("certificate", text(certificate)?), ("key", text(key)?)], key.clone())
            }
            _ => {
                return Err("it needs one of these: kubeconfig, token, user with password, header with \
                            secret, or certificate with key"
                    .to_string());
            }
        };
        if let Some(authority) = authority {
            parts.push(("authority", text(authority)?));
        }
        Ok((login::written(address, parts)?, from))
    }
}

/// What has to be done in a cell.
struct Step<'a> {
    name: &'a str,
    whole: String,
    wanted: &'a Wanted,
    /// `None` if it has to be made.
    cell: Option<PathBuf>,
    was_down: bool,
    /// The files that are new or others.
    files: Vec<(String, Vec<u8>)>,
    /// Those that somebody changed in the cell, which stay.
    kept: Vec<String>,
    /// What all of them are by now.
    record: Record,
    rules: Accepted,
    meaning: Rules,
    has_new_rules: bool,
    /// Rules that a person wrote in the cell, and that never counted.
    lost: Vec<String>,
    /// It is new in the network, or something there is.
    joins: bool,
    schedule: Option<String>,
    has_new_schedule: bool,
    asks_for_schedule: bool,
    services: Vec<&'a str>,
    ends: Vec<String>,
}

fn target(path: &str) -> Result<()> {
    let is_plain = path.len() > 1
        && Path::new(path).components().skip(1).all(|part| matches!(part, Component::Normal(_)))
        && !path.split('/').skip(1).any(|part| part.is_empty() || part == ".")
        && path.starts_with('/')
        && !path.contains(char::is_control);
    if !is_plain {
        return Err(format!("{path:?} is no path in a cell. It starts with / and names a file"));
    }
    let is_in =
        |folder: &str| path == folder || path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'));
    if PROTECTED.iter().chain(&["/tmp", "/etc/hosts"]).any(|folder| is_in(folder)) {
        return Err(format!("nothing can be put at {path}, which cellsh looks after itself"));
    }
    Ok(())
}

/// A file, or all files in a folder, with their paths in the cell.
fn gather(from: &Path, to: &str, found: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
    if fs::symlink_metadata(from).map_err(at(from))?.is_symlink() {
        return Err(format!("{} is a link. Only files can go into a cell", from.display()));
    }
    if from.is_dir() {
        for entry in fs::read_dir(from).map_err(at(from))? {
            let entry = entry.map_err(at(from))?;
            let name = entry.file_name().into_string().map_err(|_| "a file has a name that is not text")?;
            gather(&entry.path(), &format!("{}/{name}", to.trim_end_matches('/')), found)?;
        }
        return Ok(());
    }
    target(to)?;
    if found.insert(to.to_string(), fs::read(from).map_err(at(from))?).is_some() {
        return Err(format!("two files go to {to}"));
    }
    Ok(())
}

impl<'a> Step<'a> {
    fn new(
        project: &Project,
        root: &Root,
        logins: &BTreeMap<&str, Login>,
        (name, wanted): (&'a str, &'a Wanted),
    ) -> Result<Self> {
        let whole = project.whole_name(name);
        let (cell, before) = project.cell(name)?.unzip();
        let before = before.unwrap_or_default();

        let mut all = BTreeMap::new();
        for (from, to) in &wanted.files {
            gather(&project.own_file(name, from)?, to, &mut all)?;
        }
        let prompt = wanted.prompt.trim();
        if !prompt.is_empty() && all.insert(PROMPT.to_string(), format!("{prompt}\n").into_bytes()).is_some()
        {
            return Err(format!("there is a prompt, and also a file for {PROMPT}"));
        }
        for (path, data) in &all {
            if let Some((login, _)) = logins.iter().find(|(_, login)| login.is_in(data)) {
                return Err(format!(
                    "the file for {path} has the secret of the login {login} in it. A cell must never get that"
                ));
            }
        }
        let services = check_services(wanted, &all)?;

        let (mut files, mut kept, mut record) = (Vec::new(), Vec::new(), Record::default());
        record.network = project.plan.network.clone();
        for (path, data) in all {
            let there = match &cell {
                Some(cell) => {
                    let place = cell.join("tree").join(&path[1..]);
                    match fs::read(&place) {
                        Ok(data) => Some(data),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                        Err(error) => return Err(at(&place)(error)),
                    }
                }
                None => None,
            };
            let last = before.files.get(&path);
            match there {
                Some(there) if there == data => drop(record.files.insert(path, sum(&data))),
                Some(there) if last != Some(&sum(&there)) => {
                    record.files.extend(last.map(|last| (path.clone(), last.clone())));
                    kept.push(path);
                }
                _ => {
                    record.files.insert(path.clone(), sum(&data));
                    files.push((path, data));
                }
            }
        }

        let rules = rules(project, root, (name, wanted), cell.as_deref())?;
        let meaning = rules.rules()?;
        for site in &meaning.sites {
            let Some(login) = &site.login else { continue };
            match logins.get(login.as_str()) {
                Some(known) => known.check(site)?,
                None => Login::load(login)
                    .map_err(|error| format!("{error}\n  or say where it is under `logins`"))?
                    .check(site)?,
            }
        }
        let counts = match &cell {
            Some(cell) => Accepted::load(cell)?,
            None => cells::first_rules(),
        };
        let mut lost = Vec::new();
        for file in cell.iter().flat_map(|_| &rules.0) {
            let Some(cell) = &cell else { continue };
            let there = read(&draft(cell, &file.name))?;
            let counted = counts.0.iter().find(|known| known.name == file.name).map(|known| &known.text);
            if there.as_ref().is_some_and(|there| *there != file.text && Some(there) != counted) {
                lost.push(file.name.clone());
            }
        }

        let schedule = wanted.schedule.as_ref().map(|path| project.own_text(name, path)).transpose()?;
        if let Some(text) = &schedule {
            if cron::checked(text)?.is_empty() {
                return Err("there is nothing in its schedule".to_string());
            }
            record.schedule = sum(text.as_bytes());
        }
        let applied = cell.as_deref().map(cron::applied_text).transpose()?.flatten();
        record.services = services.iter().map(|service| service.to_string()).collect();
        let ends = before.services.iter().filter(|service| !services.contains(&service.as_str()));
        let purpose = wanted.purpose.trim();
        let is_member = cell.as_deref().map(|cell| network::is_well(cell, &record.network, name, purpose));
        Ok(Step {
            joins: !is_member.transpose()?.unwrap_or(false),
            name,
            whole,
            wanted,
            was_down: cell.as_deref().is_some_and(is_down),
            has_new_rules: rules != counts,
            has_new_schedule: schedule.is_some() && schedule != applied,
            asks_for_schedule: schedule.is_some() && record.schedule != before.schedule,
            ends: ends.cloned().collect(),
            cell,
            files,
            kept,
            record,
            rules,
            meaning,
            lost,
            schedule,
            services,
        })
    }

    /// The services that have to start, or to start again.
    fn starts(&self) -> Result<Vec<&'a str>> {
        let mut starts = self.services.clone();
        if let Some(cell) = &self.cell
            && self.files.is_empty()
        {
            let well = starts.iter().map(|name| services::is_well(cell, name)).collect::<Result<Vec<_>>>()?;
            let mut well = well.into_iter();
            starts.retain(|_| !well.next().unwrap_or(false));
        }
        Ok(starts)
    }

    fn needs_a_yes(&self) -> bool {
        self.has_new_rules || self.asks_for_schedule
    }

    /// Says what is new. False if nothing is.
    fn show(&self) -> Result<bool> {
        let mut lines = Vec::new();
        lines.extend(self.files.iter().map(|(path, _)| format!("writes {path}")));
        for path in &self.kept {
            lines.push(format!(
                "leaves {path} as it is, since it was changed in the cell. To get yours, remove it there first"
            ));
        }
        if self.has_new_rules {
            lines.push("has these rules:".to_string());
            let abilities = abilities(&self.meaning);
            if abilities.is_empty() {
                lines.push("  nothing may leave the cell".to_string());
            }
            lines.extend(abilities.into_iter().map(|line| format!("  {line}")));
        }
        for name in &self.lost {
            lines.push(format!("takes the place of your {name}.rules in the cell, which never counted"));
        }
        if self.has_new_schedule {
            lines.push("runs at certain times:".to_string());
            let jobs = cron::checked(self.schedule.as_deref().unwrap_or_default())?;
            lines.extend(jobs.iter().map(|job| format!("  {}  {}", job.when, job.command)));
        }
        if self.joins {
            let purpose = self.wanted.purpose.trim();
            let purpose = if purpose.is_empty() { "nothing in particular" } else { purpose };
            lines.push(format!("is there for: {purpose}"));
        }
        lines.extend(self.ends.iter().map(|service| format!("ends the service {service}")));
        lines.extend(self.starts()?.iter().map(|service| format!("starts the service {service}")));
        let state = match &self.cell {
            None => "new",
            Some(_) if self.was_down => "is down now, and comes up",
            Some(_) if lines.is_empty() => "nothing new",
            Some(_) => "",
        };
        println!("{}", format!("{}: {state}", self.name).trim_end());
        lines.iter().for_each(|line| println!("  {}", plain(line)));
        Ok(self.cell.is_none() || self.was_down || lines.len() > self.kept.len())
    }

    /// Makes the cell or changes it. Rules come first, so what is there never
    /// has more rights than before for longer than needed.
    fn prepare(&self) -> Result<()> {
        let why = "cellsh up";
        let cell = match &self.cell {
            Some(cell) => cell.clone(),
            None => {
                // So another try knows whose it is.
                let begun = Record { network: self.record.network.clone(), ..Record::default() };
                let given = [(RECORD, begun.written()), (DOWN, String::new())];
                let given = given.each_ref().map(|(name, text)| (*name, text.as_str()));
                cells::create(&self.whole, &Settings::default(), &given, why)?
            }
        };
        if self.has_new_rules {
            let before = Accepted::load(&cell)?;
            self.rules.save(&cell, why)?;
            for file in before.0.iter().filter(|file| !self.rules.0.iter().any(|new| new.name == file.name)) {
                // What counted is in the history. What did not is a person's.
                let path = draft(&cell, &file.name);
                if read(&path)?.as_ref() == Some(&file.text) {
                    fs::remove_file(&path).map_err(at(&path))?;
                }
            }
        }
        for file in &self.rules.0 {
            write_draft(&cell, &file.name, &file.text)?;
        }
        if !self.files.is_empty() {
            let files = Files::default();
            let mut open = Cell::session(&cell, &files, &[], &|| false)?;
            for (path, data) in &self.files {
                files.put(path, data.clone())?;
            }
            open.mount.commit(why, true)?;
        }
        let services = Record::load(&cell)?.map(|record| record.services).unwrap_or_default();
        // The old services are still there if this is cut off now.
        let record = Record {
            network: self.record.network.clone(),
            files: self.record.files.clone(),
            schedule: self.record.schedule.clone(),
            services: services.into_iter().chain(self.record.services.clone()).collect(),
        };
        record.save(&cell)
    }

    fn cell(&self) -> Result<PathBuf> {
        cells::existing(&self.whole)
    }

    /// Lets others reach it.
    fn connect(&self) -> Result<()> {
        let down = self.cell()?.join(DOWN);
        if down.exists() {
            fs::remove_file(&down).map_err(at(&down))?;
        }
        network::join(&self.record.network, &self.whole, self.name, self.wanted.purpose.trim())
    }

    /// Starts what runs in it. A service that fails does not stop the others.
    fn run(&self, starts: &[&str]) -> Result<Vec<String>> {
        let cell = self.cell()?;
        let mut problems = Vec::new();
        if self.has_new_schedule
            && let Some(schedule) = &self.schedule
        {
            cron::give(&cell, schedule, "cellsh up")?;
        }
        for service in &self.ends {
            services::end(&cell, service)?;
        }
        for service in starts {
            problems.extend(services::run(&cell, service).err());
        }
        self.record.save(&cell)?;
        Ok(problems)
    }
}

/// Every service needs its file, which must be right.
fn check_services<'a>(wanted: &'a Wanted, files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<&'a str>> {
    let mut names = Vec::new();
    for service in &wanted.services {
        let name = service.strip_suffix(services::END).unwrap_or(service);
        let path = format!("{}/{name}{}", services::UNITS, services::END);
        let text = files.get(&path).ok_or_else(|| {
            format!("the service {name} needs a file. Under `files`, write: {name}{}: {path}", services::END)
        })?;
        let unit = unit::parse(&String::from_utf8_lossy(text)).map_err(|error| format!("{path}: {error}"))?;
        if !unit.is_wanted {
            return Err(format!("{path}: it needs a section [Install] with WantedBy=multi-user.target"));
        }
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.len() > services::MAX_SERVICES {
        return Err(format!("there may be {} services at most in a cell", services::MAX_SERVICES));
    }
    Ok(names)
}

fn rules(
    project: &Project,
    root: &Root,
    (name, wanted): (&str, &Wanted),
    cell: Option<&Path>,
) -> Result<Accepted> {
    let packages = cell.map(cells::packages_in).transpose()?.unwrap_or_default();
    let has = |program: &str| match cell {
        Some(cell) => cell.join("tree/bin").join(program).is_file(),
        None => root.programs.contains_key(program),
    };
    let mut files = Vec::new();
    for given in &wanted.rules {
        let (program, text) = match given.strip_suffix(".rules") {
            Some(path) => {
                (path.rsplit('/').next().unwrap_or(path).to_string(), project.own_text(name, given)?)
            }
            None => {
                let text = root.rules.get(given).ok_or_else(|| {
                    format!("no rules come with {given}. A file with rules has a name such as {given}.rules")
                })?;
                (given.clone(), text.clone())
            }
        };
        let owner = membrane::program(&program, has(&program), &packages);
        if owner.is_none() && program != COMMON {
            return Err(format!("there are rules for {program}, but the cell has no such program"));
        }
        if files.iter().any(|file: &RuleFile| file.name == program) {
            return Err(format!("there are two files with rules for {program}"));
        }
        files.push(RuleFile { program: owner.filter(|_| program != COMMON), name: program, text });
    }
    if !files.iter().any(|file| file.name == COMMON) {
        files.extend(cells::first_rules().0);
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Accepted(files))
}

/// Compares what cells may ask each other with what those accept. An error is
/// something that can never work, and a line is what may be on purpose.
fn compare(steps: &[Step]) -> Result<Vec<String>> {
    let find = |name: &str| steps.iter().find(|step| step.name == name);
    let is_same = |a: &[String], b: &[String]| {
        a.is_empty() || b.is_empty() || a.iter().any(|method| b.contains(method))
    };
    let mut lines = BTreeSet::new();
    for step in steps {
        for rule in step.meaning.allows.iter().filter(|rule| rule.site.scheme == Scheme::Cell) {
            let host = &rule.site.host;
            let other = find(host).ok_or_else(|| {
                format!("{}: {}: there is no cell {host} in this network", step.name, rule.place())
            })?;
            let Some(Segment::Exactly(place)) = rule.path.first() else { continue };
            let accepts = other.meaning.accepts.iter().any(|accept| {
                accept.rule.site.host == step.name
                    && accept.place == *place
                    && is_same(&accept.rule.methods, &rule.methods)
            });
            if !accepts {
                lines.insert(format!(
                    "{} may ask {host} for /{place}, but {host} does not accept it",
                    step.name
                ));
            }
        }
        for accept in &step.meaning.accepts {
            let host = &accept.rule.site.host;
            let other = find(host).ok_or_else(|| {
                format!("{}: {}: there is no cell {host} in this network", step.name, accept.rule.place())
            })?;
            let asks = other.meaning.allows.iter().any(|rule| {
                rule.site.scheme == Scheme::Cell
                    && rule.site.host == step.name
                    && is_same(&accept.rule.methods, &rule.methods)
                    && rule.path.first().is_none_or(|first| match first {
                        Segment::Exactly(text) => *text == accept.place,
                        _ => true,
                    })
            });
            if !asks {
                lines.insert(format!(
                    "{} accepts /{} from {host}, but {host} has no rule to ask for it",
                    step.name, accept.place
                ));
            }
        }
    }
    Ok(lines.into_iter().collect())
}

/// How `up` was asked for.
#[derive(Default)]
struct How {
    only_check: bool,
    agreed: bool,
    /// Returns when all cells are up, and does not show what they do.
    in_background: bool,
    /// Shows whole texts, and the conversations of agents.
    shows_all: bool,
}

/// False if the cells did not come up, since nobody wanted that.
fn up(project: &Project, how: &How) -> Result<bool> {
    let (mut problems, mut given, mut logins) = (Vec::new(), BTreeMap::new(), BTreeMap::new());
    for (name, source) in &project.plan.logins {
        match project.login(source).and_then(|found| Ok((found, login::stored(name)?))) {
            Ok(((written, from), stored)) => {
                logins.extend(Login::read(&written).map(|login| (name.as_str(), login)));
                if stored.as_ref() != Some(&written) {
                    given.insert(name, (written, from, stored));
                }
            }
            Err(error) => problems.push(format!("the login {name}: {error}")),
        }
    }
    let root = root::read()?;
    let mut steps = Vec::new();
    for (name, wanted) in &project.plan.cells {
        // An error with a login would only be there twice.
        if !problems.is_empty() {
            break;
        }
        match Step::new(project, &root, &logins, (name, wanted)) {
            Ok(step) => steps.push(step),
            Err(error) => problems.push(format!("{name}: {error}")),
        }
    }
    let hints = if problems.is_empty() { compare(&steps)? } else { Vec::new() };
    if !problems.is_empty() {
        return Err(format!(
            "nothing was changed, since something is wrong\n{}",
            plain_lines(&problems.join("\n"))
        ));
    }

    let mut is_new = !given.is_empty();
    for (name, (written, from, stored)) in &given {
        let address =
            |text: &str| Json::parse(text).ok().and_then(|json| Some(text_of(&json, "address")?.to_string()));
        let (new, old) = (address(written), stored.as_deref().and_then(address));
        if stored.is_some() && old != new {
            return Err(format!(
                "there is a login {name} already, for {}. Use another name for this one",
                old.unwrap_or_default()
            ));
        }
        let kind = if stored.is_some() { "in place of the one before" } else { "new" };
        println!("login {name}: {kind}");
        println!("  is read from {}, and only ever sent to {}", plain(from), new.unwrap_or_default());
    }
    for step in &steps {
        is_new |= step.show()?;
    }
    for (whole, _) in others(project)? {
        println!("{whole} is not in the file any more, and stays as it is");
    }
    hints.iter().for_each(|hint| println!("Perhaps something is missing: {}", plain(hint)));
    if !is_new {
        // Nobody may answer for the cells since the computer started.
        if !how.only_check {
            network::start()?;
        }
        println!("Everything is as it should be.");
        return Ok(!how.only_check);
    }
    if how.only_check {
        println!("Nothing was changed. To do it: cellsh up");
        return Ok(false);
    }
    if !how.agreed && (!given.is_empty() || steps.iter().any(Step::needs_a_yes)) {
        if !io::stdin().is_terminal() {
            return Err("nothing was changed. To allow this: cellsh up --yes".to_string());
        }
        if !agrees("Allow this?")? {
            println!("Nothing was changed.");
            return Ok(false);
        }
    }

    // Before anything changes, or it would look as if they had started.
    let starts = steps.iter().map(Step::starts).collect::<Result<Vec<_>>>()?;
    for (name, (written, ..)) in &given {
        login::keep(name, written)?;
    }
    let again =
        |name: &str, error| format!("{name}: {error}\nThis is only half done. `cellsh up` goes on with it");
    for step in &steps {
        step.prepare().map_err(|error| again(step.name, error))?;
        println!("{} is ready", step.whole);
    }
    for step in &steps {
        step.connect().map_err(|error| again(step.name, error))?;
    }
    for (step, starts) in steps.iter().zip(&starts) {
        let failed = step.run(starts).map_err(|error| again(step.name, error))?;
        problems.extend(failed.into_iter().map(|error| format!("{}: {error}", step.name)));
    }
    if !problems.is_empty() {
        let what = format!("the cells are up, but not all services\n{}", plain_lines(&problems.join("\n")));
        if how.in_background {
            return Err(what);
        }
        // The person sees below what the services say.
        eprintln!("cellsh: {what}");
        return Ok(true);
    }
    let names: Vec<String> = steps.iter().map(|step| step.whole.clone()).collect();
    println!("All cells are up: {}", names.join(", "));
    Ok(true)
}

/// The cells that `up` made for this network, but that are not in the file.
fn others(project: &Project) -> Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    for (whole, cell) in cells::all()? {
        let is_ours = Record::load(&cell)?.is_some_and(|record| record.network == project.plan.network);
        if is_ours && !project.plan.cells.keys().any(|name| project.whole_name(name) == whole) {
            found.push((whole, cell));
        }
    }
    Ok(found)
}

/// The cells also have to end if the terminal is gone, so that is no error.
fn say(line: &str) {
    let _ = writeln!(io::stdout(), "{line}");
}

/// Also ends those that are not in the file any more.
fn down(project: &Project) -> Result<()> {
    let mut there = Vec::new();
    for name in project.plan.cells.keys() {
        there.extend(project.cell(name)?.map(|(cell, _)| (project.whole_name(name), cell)));
    }
    there.extend(others(project)?);
    // First, so no cell starts something in another one that has ended.
    for (_, cell) in &there {
        let path = cell.join(DOWN);
        fs::write(&path, "").map_err(at(&path))?;
    }
    for (whole, cell) in &there {
        network::leaves(cell)?;
        cells::end_all(whole, cell, "cellsh down")?;
        say(&format!("{whole} is down"));
    }
    if there.is_empty() {
        say("There are no cells yet. Make them with: cellsh up");
    }
    Ok(())
}

fn show(project: &Project) -> Result<()> {
    let width = project.plan.cells.keys().map(|name| project.whole_name(name).len()).max().unwrap_or(0);
    for name in project.plan.cells.keys() {
        let whole = project.whole_name(name);
        let Some((cell, _)) = project.cell(name)? else {
            println!("{whole:<width$}  not made yet");
            continue;
        };
        let sessions = turn::sessions(&cell)?.iter().filter(|session| !session.is_service()).count();
        let state = if is_down(&cell) { "down" } else { "up" };
        let sessions = match sessions {
            0 => String::new(),
            1 => "  1 session".to_string(),
            count => format!("  {count} sessions"),
        };
        println!("{whole:<width$}  {state}{sessions}");
        for line in services::list(&cell)? {
            println!("  {}", plain(&line));
        }
    }
    Ok(())
}

/// Shows what the cells do, until the person or somebody else ends them.
fn follow(project: &Project, seen: Seen, shows_all: bool) -> Result<()> {
    let mut cells = Vec::new();
    for name in project.plan.cells.keys() {
        cells.extend(project.cell(name)?.map(|(cell, _)| (name.clone(), cell)));
    }
    let mut watch = Watch::new(cells, seen, shows_all)?;
    say("Ctrl-C ends them. To let them run in the background: cellsh up -d");
    if watch.until(|cells| cells.iter().all(|(_, cell)| is_down(cell) || !cell.exists())) {
        say("All cells were ended.");
        return Ok(());
    }
    let ended = at_work(|| down(project));
    watch.show();
    ended
}

/// One at a time, or both would make the same cells.
pub fn at_work<T>(act: impl FnOnce() -> Result<T>) -> Result<T> {
    let lock = cron::lock(&cells::home()?.join("up.lock"))?;
    if lock.try_lock().is_err() {
        return Err("another `cellsh up` or `down` is at work".to_string());
    }
    act()
}

/// `cellsh up`, `cellsh down` and `cellsh ps`. Gives the exit code.
pub fn command(command: &str, args: &[String]) -> Result<i32> {
    let (mut file, mut how) = (FILE, How::default());
    let mut given = args.iter();
    while let Some(arg) = given.next() {
        match (arg.as_str(), command) {
            ("-f", _) => file = given.next().ok_or_else(|| format!("usage:\n{USAGE}"))?,
            ("--check", "up") => how.only_check = true,
            ("--yes", "up") => how.agreed = true,
            ("-d", "up") => how.in_background = true,
            ("--verbose", "up") => how.shows_all = true,
            _ => return Err(format!("usage:\n{USAGE}")),
        }
    }
    if how.in_background && how.shows_all {
        return Err("with -d nothing is shown, so there is nothing for --verbose".to_string());
    }
    let project = Project::open(file)?;
    match command {
        "ps" => show(&project)?,
        "up" => {
            // Before anything starts, so its first lines are shown too.
            let names = project.plan.cells.keys();
            let seen = Seen::now(names.filter_map(|name| cells::find(&project.whole_name(name))));
            if at_work(|| up(&project, &how))? && !how.in_background {
                follow(&project, seen, how.shows_all)?;
            }
        }
        _ => at_work(|| down(&project))?,
    }
    Ok(0)
}
