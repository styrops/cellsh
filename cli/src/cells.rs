//! Cells that last. Each is a folder on the machine with its files in `tree`
//! and their history in `git`, where nothing in the cell can reach it.

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use cellsh_bank::{Manifest, Release};
use cellsh_membrane::{COMMON, Rules, abilities};
use cellsh_runtime::{Compiled, Runtime};
use cellsh_shell::files::{Files, Found};

use crate::banks::{Access, plain};
use crate::clean;
use crate::cron;
use crate::log;
use crate::membrane::{self, Accepted, Program, RuleFile, draft};
use crate::mount::Mount;
use crate::network;
use crate::packages;
use crate::repository::{Change, Repository, Result};
use crate::root;
use crate::services;
use crate::session;
use crate::turn::{self, Info, Presence, Turn};
use crate::up;

const COMMANDS: [&str; 21] = [
    "attach", "bank", "clean", "cron", "detach", "down", "help", "install", "list", "log", "login",
    "network", "new", "ps", "remove", "rules", "services", "sessions", "stop", "up", "upgrade",
];

const USAGE: &str = "usage: cellsh new NAME              make a cell that lasts
       cellsh new NAME --like OTHER [--yes]  with the settings, packages and rules of another
       cellsh list [NAME]           the cells, or the packages in one
       cellsh install NAME FILE.bank [--publisher ID] [--passphrase-file FILE] [--rules]
       cellsh remove NAME PACKAGE
       cellsh upgrade NAME          give it the programs of this cellsh
       cellsh rules check|apply NAME
       cellsh rules add NAME PROGRAM [--yes]  the ones that come with a program
       cellsh log NAME [--stopped]  what its programs sent, or tried to
       cellsh sessions NAME         what runs in the cell
       cellsh attach NAME [SESSION] [--watch]
       cellsh detach NAME SESSION   leave it on all terminals, while it goes on
       cellsh stop NAME [SESSION]   end one session, or all in the cell";

/// What a new cell has as its first rules.
pub const COMMON_RULES: &str = include_str!("common.rules");

/// The folders that only cellsh changes.
pub const PROTECTED: [&str; 3] = ["/bin", "/usr", "/var/log/commands"];

fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

/// Where everything is that lasts.
pub fn home() -> Result<PathBuf> {
    let set = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    let folder = set.or_else(|| Some(std::env::home_dir()?.join(".local/share")));
    Ok(folder.ok_or("there is no home folder to keep cells in")?.join("cellsh"))
}

pub fn is_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !COMMANDS.contains(&name)
}

/// The folder of a cell, if it exists.
pub fn find(name: &str) -> Option<PathBuf> {
    let folder = home().ok()?.join("cells").join(name);
    (is_name(name) && folder.is_dir()).then_some(folder)
}

pub fn existing(name: &str) -> Result<PathBuf> {
    find(name).ok_or_else(|| format!("there is no cell {name:?}. `cellsh list` shows them"))
}

pub struct Cell {
    pub mount: Mount,
    pub tree: PathBuf,
    pub packages: Vec<Manifest>,
    pub turn: Turn,
    pub presence: Presence,
}

impl Cell {
    /// Opens a cell to change its programs, which nobody may be using.
    fn alone(folder: &Path, files: &Files) -> Result<Self> {
        let presence = Presence::alone(folder)?;
        let turn = Turn::new(folder)?;
        turn.take(|| false)?;
        Cell::open(folder, files, &[], turn, (presence, true))
    }

    /// Opens a cell for a session, and has the turn then. `mounts` are where
    /// other things will be mounted in it.
    pub fn session(folder: &Path, files: &Files, mounts: &[&str], stop: &dyn Fn() -> bool) -> Result<Self> {
        for path in PROTECTED {
            let covers = |folder: &str, path: &str| {
                path == folder || path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
            };
            if let Some(mount) = mounts.iter().find(|mount| covers(mount, path) || covers(path, mount)) {
                return Err(format!("nothing can be mounted at {mount}, since only cellsh changes {path}"));
            }
        }
        let turn = Turn::new(folder)?;
        if !turn.take(stop)? {
            return Err("stopped".to_string());
        }
        // In turn, so no two of them look at once whether they are alone.
        let presence = Presence::session(folder)?;
        Cell::open(folder, files, mounts, turn, presence)
    }

    /// Puts the files of a cell in place.
    fn open(
        folder: &Path,
        files: &Files,
        mounts: &[&str],
        turn: Turn,
        (presence, is_alone): (Presence, bool),
    ) -> Result<Self> {
        let (tree, git) = (folder.join("tree"), folder.join("git"));
        let mut repository = Repository::open_apart(&tree, &git)?;
        let (mut found, mut blobs) = repository.found()?;
        let committed = repository.committed()?;
        if !is_alone {
            // What the others have in the log is theirs to commit.
            let is_log = |path: &String| path.starts_with(log::FOLDER);
            found.retain(|path, _| !is_log(path) || blobs.get(path) == committed.get(path));
            for (path, id) in committed.iter().filter(|(path, _)| is_log(path)) {
                if !found.contains_key(path) {
                    found.insert(path.clone(), repository.blob(id)?);
                }
            }
            blobs.retain(|path, _| !is_log(path));
            blobs.extend(
                committed.iter().filter(|(path, _)| is_log(path)).map(|(path, id)| (path.clone(), *id)),
            );
        }
        if blobs != committed {
            let paths = committed.keys().chain(blobs.keys());
            let changed: Vec<&String> =
                paths.filter(|path| blobs.get(*path) != committed.get(*path)).collect();
            if let Some(path) =
                changed.iter().find(|path| path.starts_with("bin/") || path.starts_with("usr/"))
            {
                let place = tree.join(path);
                return Err(if committed.contains_key(*path) {
                    format!(
                        "{} was changed, but only cellsh may do that. This puts it back:\n  \
                         git --git-dir '{}' checkout HEAD -- bin usr",
                        place.display(),
                        git.display()
                    )
                } else {
                    format!("{} does not belong there. Remove it first", place.display())
                });
            }
            // A session that was cut off, or files that a person put there.
            let mut written = found.clone();
            written.retain(|path, _| blobs.get(path) != committed.get(path));
            let change = Change { blobs: &blobs, before: &committed, written: &written };
            repository.commit(&change, "Found when the cell was opened", crate::banks::now())?;
        }
        let without = ["/tmp"].iter().chain(mounts).map(|path| path.trim_start_matches('/').to_string());
        let mount = Mount::whole(files, repository, (found, blobs), without.collect(), log::FOLDER)?;
        for path in ["/tmp"].iter().chain(&PROTECTED) {
            files.make_folders(path)?;
        }
        let packages = packages::installed(files)?;
        Ok(Cell { mount, tree, packages, turn, presence })
    }
}

/// Keeps what is in the cell from changing what only cellsh may change.
pub fn protect(files: &Files) -> Result<()> {
    for folder in PROTECTED {
        files.set_writable(folder, false)?;
    }
    Ok(files.set_writable("/tmp", true)?)
}

/// What runs the programs. Those that come with cellsh are compiled already.
pub fn runtime() -> Result<Runtime> {
    let given = std::env::current_exe().ok().map(|path| path.with_file_name("compiled"));
    let own = home().ok().map(|home| home.join("compiled"));
    Runtime::new(Compiled::new(given, own)).map_err(|error| error.to_string())
}

/// Compiles the programs that come with cellsh into a folder, so that nobody
/// waits for it later.
pub fn compile(folder: &Path) -> Result<()> {
    let runtime = Runtime::new(Compiled::new(None, Some(folder.to_path_buf())));
    let (runtime, files) = (runtime.map_err(|error| error.to_string())?, Files::default());
    add_programs(&files)?;
    for (name, program) in files.below("/bin") {
        // The others are scripts.
        if !program.bytes.borrow().starts_with(b"\0asm") {
            continue;
        }
        runtime.compile(&program.bytes.borrow()).map_err(|error| format!("{name}: {error}"))?;
    }
    Ok(())
}

/// Puts the programs that come with cellsh in `/bin`.
pub fn add_programs(files: &Files) -> Result<()> {
    files.make_folders("/bin")?;
    for (name, program) in root::read()?.programs {
        *files.create(&format!("/bin/{name}"))?.bytes.borrow_mut() = program;
    }
    Ok(())
}

/// Runs `cellsh new` and the others. `None` if it is not one of them.
pub fn command(args: &[String]) -> Option<Result<i32>> {
    let (command, rest) = args.split_first()?;
    let command = command.as_str();
    if matches!(command, "bank" | "login") || !COMMANDS.contains(&command) {
        return None;
    }
    if matches!(command, "up" | "down" | "ps") {
        return Some(up::command(command, rest));
    }
    let mut access = Access::default();
    let mut like = None;
    let (mut with_rules, mut agreed, mut only_stopped, mut watches) = (false, false, false, false);
    let mut names = Vec::new();
    let mut given = rest.iter();
    while let Some(arg) = given.next() {
        match arg.as_str() {
            "--publisher" if command == "install" => access.publishers.extend(given.next().cloned()),
            "--passphrase-file" if command == "install" => {
                access.passphrase_file = given.next().map(PathBuf::from);
            }
            "--rules" if command == "install" => with_rules = true,
            "--yes" if matches!(command, "rules" | "new" | "clean") => agreed = true,
            "--like" if command == "new" => match given.next() {
                Some(other) => like = Some(other.as_str()),
                None => return Some(Err(USAGE.to_string())),
            },
            "--background" if matches!(command, "cron" | "network") => names.push(arg.as_str()),
            "--watch" if command == "attach" => watches = true,
            "--stopped" if command == "log" => only_stopped = true,
            _ if arg.starts_with('-') => return Some(Err(USAGE.to_string())),
            _ => names.push(arg.as_str()),
        }
    }
    let result = match (command, names.as_slice()) {
        ("help", []) => {
            println!(
                "{}\n{USAGE}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
                crate::USAGE,
                cron::USAGE,
                services::USAGE,
                network::USAGE,
                up::USAGE,
                clean::USAGE,
                crate::login::USAGE,
                crate::banks::USAGE
            );
            Ok(())
        }
        ("new", [name]) => new(name, like, agreed),
        ("clean", []) => clean::clean(agreed),
        ("list", []) => list(),
        ("list", [name]) => list_packages(name),
        ("install", [name, file]) => install(name, file.as_ref(), &access, with_rules),
        ("remove", [name, package]) => remove(name, package),
        ("cron", args) => cron::command(args),
        ("network", args) => network::command(args),
        ("services", args) => services::command(args),
        ("sessions", [name]) => list_sessions(name),
        ("attach", [name]) => return Some(attach(name, None, watches)),
        ("attach", [name, session]) => return Some(attach(name, Some(session), watches)),
        ("detach", [name, session]) => detach(name, session),
        ("stop", [name]) => stop(name, None),
        ("stop", [name, session]) => stop(name, Some(session)),
        ("upgrade", [name]) => upgrade(name),
        ("rules", ["check", name]) => check_rules(name, false),
        ("rules", ["apply", name]) => check_rules(name, true),
        ("rules", ["add", name, program]) => add_rules(name, program, agreed),
        ("log", [name]) => existing(name).and_then(|cell| membrane::show_log(&cell, only_stopped)),
        _ => Err(USAGE.to_string()),
    };
    Some(result.map(|()| 0))
}

/// What a cell has that another one can begin with.
#[derive(Default)]
pub struct Settings {
    /// By their whole paths.
    pub files: Vec<(String, Vec<u8>)>,
    pub rules: Vec<(String, String)>,
}

/// The files with settings. Everything else is what became of the cell.
const SETTINGS: [&str; 2] = ["/etc", "/.kube"];

impl Settings {
    fn of(name: &str) -> Result<Self> {
        let folder = existing(name)?;
        let files = Files::default();
        let cell =
            Cell::session(&folder, &files, &[], &|| false).map_err(|error| format!("{name}: {error}"))?;
        let mut found = Vec::new();
        let own = root::read()?.programs;
        for package in &cell.packages {
            let mut names = package.files.iter().filter_map(|file| file.path.strip_prefix("bin/"));
            let id = &package.bank.id;
            if let Some(name) = names.find(|name| own.contains_key(*name)) {
                println!("Left out the package {id}, since cellsh has a program {name} itself");
                continue;
            }
            println!("With the package {id} {}", plain(&package.bank.version));
            for path in packages::places(package) {
                if let Some(Found::File(content)) = files.find(&path) {
                    found.push((path, content.bytes.borrow().clone()));
                }
            }
        }
        for folder in SETTINGS {
            let below =
                files.below(folder).into_iter().map(|(path, content)| (format!("{folder}/{path}"), content));
            // cellsh writes that one, for each cell.
            for (path, content) in below.filter(|(path, _)| path != "/etc/hosts") {
                println!("With {path}");
                found.push((path, content.bytes.borrow().clone()));
            }
        }
        let rules = Accepted::load(&folder)?.0.into_iter().map(|file| (file.name, file.text)).collect();
        Ok(Settings { files: found, rules })
    }
}

/// Makes a cell, with what is given for its folder, outside of what it sees.
pub fn create(name: &str, settings: &Settings, given: &[(&str, &str)], why: &str) -> Result<PathBuf> {
    if !is_name(name) {
        let reason = "Use letters, digits, - and _, and not the name of a cellsh command";
        return Err(format!("{name:?} cannot be the name of a cell. {reason}"));
    }
    let home = home()?;
    let cells = home.join("cells");
    let folder = cells.join(name);
    if folder.exists() {
        return Err(format!("there is a cell {name} already"));
    }
    fs::create_dir_all(&cells).map_err(at(&cells))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).map_err(at(&home))?;
    }
    // It gets its name when all of it is there.
    let unfinished = cells.join(format!(".{name}.{}", std::process::id()));
    let make = || {
        let repository = Repository::create_apart(&unfinished.join("tree"), &unfinished.join("git"))?;
        let files = Files::default();
        let empty = Default::default();
        let mut mount = Mount::whole(&files, repository, empty, vec!["tmp".to_string()], log::FOLDER)?;
        add_programs(&files)?;
        for path in ["/tmp"].iter().chain(&PROTECTED) {
            files.make_folders(path)?;
        }
        for (path, content) in &settings.files {
            files.put(path, content.clone())?;
        }
        mount.commit(why, true)?;
        write_draft(&unfinished, COMMON, COMMON_RULES)?;
        for (command, text) in &settings.rules {
            write_draft(&unfinished, command, text)?;
        }
        first_rules().save(&unfinished, why)?;
        for (file, text) in given {
            let path = unfinished.join(file);
            fs::write(&path, text).map_err(at(&path))?;
        }
        fs::rename(&unfinished, &folder).map_err(at(&folder))
    };
    make().inspect_err(|_| {
        // The first error is the one that matters.
        let _ = fs::remove_dir_all(&unfinished);
    })?;
    Ok(folder)
}

/// The rules of a cell that nobody gave any.
pub fn first_rules() -> Accepted {
    Accepted(vec![RuleFile { name: COMMON.to_string(), program: None, text: COMMON_RULES.to_string() }])
}

fn new(name: &str, like: Option<&str>, agreed: bool) -> Result<()> {
    let settings = like.map(Settings::of).transpose()?.unwrap_or_default();
    let words = like.map(|other| format!(" --like {other}")).unwrap_or_default();
    let folder = create(name, &settings, &[], &format!("cellsh new {name}{words}"))?;
    println!("Made the cell {name}, in {}", folder.display());
    if let Some(other) = like {
        use_rules(name, other, agreed)?;
    }
    println!("Go there with: cellsh {name}");
    Ok(())
}

/// Lets the rules from another cell count, if the person agrees.
fn use_rules(name: &str, other: &str, agreed: bool) -> Result<()> {
    let cell = existing(name)?;
    let drafts = drafts(&cell)?;
    let rules = drafts.rules()?;
    println!("With the rules of {other}:");
    show_abilities(&rules);
    if !agreed && (!io::stdin().is_terminal() || !agrees("Allow this?")?) {
        println!("They do not count. To accept them: cellsh rules apply {name}");
        return Ok(());
    }
    drafts.save(&cell, &format!("cellsh new {name}, with the rules of {other}"))
}

/// All cells, with their folders.
pub fn all() -> Result<Vec<(String, PathBuf)>> {
    let cells = home()?.join("cells");
    let entries = match fs::read_dir(&cells) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(at(&cells)(error)),
    };
    let mut names: Vec<String> =
        entries.flatten().filter_map(|entry| entry.file_name().into_string().ok()).collect();
    names.retain(|name| is_name(name));
    names.sort();
    Ok(names.into_iter().map(|name| (name.clone(), cells.join(name))).collect())
}

fn list() -> Result<()> {
    let all = all()?;
    if all.is_empty() {
        println!("There are no cells. Make one with: cellsh new NAME");
    }
    let width = all.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
    for (name, folder) in all {
        println!("{name:<width$}  {}", folder.display());
    }
    Ok(())
}

/// The packages in a cell. Opens nothing, so it also works while the cell is
/// in use.
pub fn packages_in(cell: &Path) -> Result<Vec<Manifest>> {
    let share = cell.join("tree").join(packages::SHARE);
    let mut folders: Vec<PathBuf> =
        fs::read_dir(&share).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    folders.retain(|path| path.is_dir());
    folders.sort();
    let manifest = |folder: PathBuf| {
        let read = |name: &str| {
            let path = folder.join(name);
            fs::read(&path).map_err(at(&path))
        };
        cellsh_bank::check_manifest(&read(packages::SIGNED[0])?, &read(packages::SIGNED[1])?)
            .map_err(|error| format!("{}: {error}", folder.display()))
    };
    folders.into_iter().map(manifest).collect()
}

/// The sessions that somebody can go to, so not the services.
fn sessions(cell: &Path) -> Result<Vec<Info>> {
    let mut sessions = turn::sessions(cell)?;
    sessions.retain(|session| !session.is_service());
    Ok(sessions)
}

fn list_sessions(name: &str) -> Result<()> {
    let sessions = sessions(&existing(name)?)?;
    if sessions.is_empty() {
        println!("There are no sessions in {name}.");
    }
    for session in sessions {
        println!("{}", plain(&session.to_string()));
    }
    Ok(())
}

fn session(name: &str, cell: &Path, session: &str) -> Result<Info> {
    turn::find(cell, session)?
        .filter(|session| !session.is_service())
        .ok_or_else(|| format!("{name} has no session {session}. `cellsh sessions {name}` shows them"))
}

fn attach(name: &str, wanted: Option<&str>, watches: bool) -> Result<i32> {
    let cell = existing(name)?;
    let number = match wanted {
        Some(wanted) => session(name, &cell, wanted)?.number,
        None => match sessions(&cell)?.as_slice() {
            [] => return Err(format!("there is no session in {name}. `cellsh {name}` starts one")),
            [one] => one.number,
            all => {
                let all: Vec<String> = all.iter().map(|session| plain(&session.to_string())).collect();
                return Err(format!("which session?\n{}", all.join("\n")));
            }
        },
    };
    session::attach(&cell, name, number, watches)
}

fn detach(name: &str, wanted: &str) -> Result<()> {
    let cell = existing(name)?;
    session::detach(&cell, &session(name, &cell, wanted)?)
}

/// Ends all that runs in a cell, and what would start something again.
pub fn end_all(name: &str, cell: &Path, why: &str) -> Result<()> {
    cron::off(name, cell, why)?;
    let had_services = services::off(cell)?;
    session::stop(cell, &turn::sessions(cell)?)?;
    if had_services { services::settle(cell) } else { Ok(()) }
}

fn stop(name: &str, wanted: Option<&str>) -> Result<()> {
    let cell = existing(name)?;
    // First, so nothing starts again.
    if wanted.is_none() && cron::off(name, &cell, "cellsh stop")? {
        println!("The schedule is off. To switch it on: cellsh cron apply {name}");
    }
    let had_services = wanted.is_none() && services::off(&cell)?;
    if had_services {
        println!("The services are off. To let them run again: cellsh services {name} on");
    }
    let sessions = match wanted {
        Some(wanted) => vec![session(name, &cell, wanted)?],
        None => turn::sessions(&cell)?,
    };
    session::stop(&cell, &sessions)?;
    if had_services {
        services::settle(&cell)?;
    }
    for session in sessions.iter().filter(|session| !session.is_service()) {
        println!("Ended session {}", session.number);
    }
    Ok(())
}

fn list_packages(name: &str) -> Result<()> {
    for manifest in packages_in(&existing(name)?)? {
        println!(
            "{} {}  by {}",
            plain(&manifest.bank.id),
            plain(&manifest.bank.version),
            manifest.publisher_id
        );
        for file in manifest.files.iter().filter_map(|file| file.path.strip_prefix("bin/")) {
            println!("  {}", plain(file));
        }
    }
    Ok(())
}

fn install(name: &str, file: &Path, access: &Access, with_rules: bool) -> Result<()> {
    let folder = existing(name)?;
    let release = access.read(file)?;
    let files = Files::default();
    let mut cell = Cell::alone(&folder, &files)?;
    let before = packages::check(&files, &release)?;
    let bank = &release.manifest.bank;
    let (id, version) = (bank.id.clone(), plain(&bank.version));
    if before.as_ref().is_some_and(|before| *before == release.manifest) {
        println!("{id} {version} is installed already");
        for (command, _) in suggested_rules(&release) {
            println!("Rules come with {command}. To look at them: cellsh rules add {name} {command}");
        }
        return Ok(());
    }
    approve(&release.manifest, access)?;
    if let Some(before) = &before {
        packages::remove(&files, before)?;
    }
    let message = format!(
        "cellsh install {id} {version}\n\nPublisher: {}\nRelease: {}",
        release.manifest.publisher_id, release.id
    );
    let suggested = suggested_rules(&release);
    packages::add(&files, release)?;
    // Nothing is kept that could not be opened again.
    packages::installed(&files)?;
    cell.mount.commit(&message, true)?;
    let runtime = runtime()?;
    for (_, program) in files.below("/usr/bin") {
        // Scripts are not compiled, and what cannot run says so when it is used.
        let _ = runtime.compile(&program.bytes.borrow());
    }
    match before {
        Some(before) => println!("{id} {version} takes the place of {}", plain(&before.bank.version)),
        None => println!("Installed {id} {version}"),
    }
    let packages = packages::installed(&files)?;
    for (command, text) in &suggested {
        let program = membrane::program(command, false, &packages);
        suggest(name, &folder, program, (command, text), with_rules)?;
    }
    packages
        .iter()
        .filter(|package| package.bank.id == id)
        .try_for_each(|package| mention_unused(name, &folder, package))
}

/// Tells of rules that a person has for the programs of a package, but that do
/// not count, such as those from before it was removed.
fn mention_unused(name: &str, cell: &Path, package: &Manifest) -> Result<()> {
    let accepted = Accepted::load(cell)?;
    for command in package.files.iter().filter_map(|file| file.path.strip_prefix("bin/")) {
        let program = membrane::program(command, false, std::slice::from_ref(package));
        if draft(cell, command).is_file() && !accepted.0.iter().any(|file| file.program == program) {
            println!(
                "There is a {command}.rules from before, which does not count now. To look at it, and to use it:\n  \
                 cellsh rules check {name}\n  cellsh rules apply {name}"
            );
        }
    }
    Ok(())
}

/// Asks once for each publisher. One that was named with the command is
/// approved, and was checked when the release was read.
fn approve(manifest: &Manifest, access: &Access) -> Result<()> {
    let publisher = &manifest.publisher_id;
    let path = home()?.join("publishers");
    let mut known = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(at(&path)(error)),
    };
    if known.lines().any(|line| line == publisher) {
        return Ok(());
    }
    if access.publishers.is_empty() {
        let bank = &manifest.bank;
        let who = format!("{} {} is by a publisher that is new here", plain(&bank.id), plain(&bank.version));
        if !io::stdin().is_terminal() {
            return Err(format!("{who}. To accept it, add: --publisher {publisher}"));
        }
        println!("{who}:\n  {publisher}\nAsk the publisher for this number in another way, to be sure.");
        for file in manifest.files.iter().filter_map(|file| file.path.strip_prefix("bin/")) {
            println!("  adds the program {}", plain(file));
        }
        if !agrees("Accept programs by this publisher?")? {
            return Err("nothing was installed".to_string());
        }
    }
    known.push_str(publisher);
    known.push('\n');
    fs::write(&path, known).map_err(at(&path))
}

pub fn agrees(question: &str) -> Result<bool> {
    print!("{question} [y/N] ");
    io::stdout().flush().map_err(|error| error.to_string())?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).map_err(|error| error.to_string())?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

pub fn write_draft(cell: &Path, command: &str, text: &str) -> Result<()> {
    let path = draft(cell, command);
    let folder = cell.join(membrane::DRAFTS);
    fs::create_dir_all(&folder).map_err(at(&folder))?;
    fs::write(&path, text).map_err(at(&path))
}

/// Gives a cell that is older than the rules its first ones.
fn add_drafts(cell: &Path) -> Result<()> {
    if cell.join(membrane::DRAFTS).exists() { Ok(()) } else { write_draft(cell, COMMON, COMMON_RULES) }
}

/// The rules as a person wrote them, for the programs that are there.
fn drafts(cell: &Path) -> Result<Accepted> {
    let packages = packages_in(cell)?;
    let folder = cell.join(membrane::DRAFTS);
    let mut names: Vec<String> = fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.strip_suffix(".rules").map(str::to_string))
        .filter(|name| packages::is_plain_name(name))
        .collect();
    names.sort();
    let mut files = Vec::new();
    for name in names {
        let path = draft(cell, &name);
        let text = fs::read_to_string(&path).map_err(at(&path))?;
        let has = cell.join("tree/bin").join(&name).is_file();
        let program = membrane::program(&name, has, &packages);
        if program.is_none() && name != COMMON {
            eprintln!("{name}.rules is left out, since there is no program {name}");
            continue;
        }
        files.push(RuleFile { program: program.filter(|_| name != COMMON), name, text });
    }
    Ok(Accepted(files))
}

fn show_abilities(rules: &Rules) {
    let lines = abilities(rules);
    if lines.is_empty() {
        println!("Nothing may leave the cell.");
    }
    for line in lines {
        println!("{}", plain(&line));
    }
}

fn check_rules(name: &str, apply: bool) -> Result<()> {
    let cell = existing(name)?;
    add_drafts(&cell)?;
    let drafts = drafts(&cell)?;
    let checked = drafts.rules().and_then(|rules| membrane::check_logins(&rules).map(|()| rules));
    let rules = checked.map_err(|problems| {
        let kept = if apply { ". The rules from before still count" } else { "" };
        format!("the rules are not right{kept}\n{problems}")
    })?;
    show_abilities(&rules);
    println!("The files are in {}", cell.join(membrane::DRAFTS).display());
    if apply {
        drafts.save(&cell, &format!("cellsh rules apply {name}"))?;
        println!("These rules count from now on.");
    } else if Accepted::load(&cell).ok().as_ref() == Some(&drafts) {
        println!("These rules count.");
    } else {
        println!("Nothing is wrong. To use these rules: cellsh rules apply {name}");
    }
    Ok(())
}

/// The rules that come with a package, for its own programs only.
fn suggested_rules(release: &Release) -> Vec<(String, String)> {
    let read = |(path, data): (&String, &Rc<Vec<u8>>)| {
        let name = path.strip_prefix("rules/")?.strip_suffix(".rules")?;
        let is_own = release.files.contains_key(&format!("bin/{name}"));
        is_own.then(|| Some((name.to_string(), String::from_utf8(data.to_vec()).ok()?)))?
    };
    release.files.iter().filter_map(read).collect()
}

/// Asks whether to use rules that a program came with. What a person wrote
/// stays, and nothing counts that was not agreed to.
fn suggest(
    name: &str,
    cell: &Path,
    program: Option<Program>,
    (command, text): (&str, &str),
    agreed: bool,
) -> Result<()> {
    let place = draft(cell, command);
    if place.exists() {
        if fs::read_to_string(&place).map_err(at(&place))? != text {
            println!(
                "The rules for {command} stay as they are, in {}. Others are suggested now.",
                place.display()
            );
        } else {
            println!("The rules for {command} are there. To let them count: cellsh rules apply {name}");
        }
        return Ok(());
    }
    let later = format!("cellsh rules add {name} {command}");
    let mut accepted = Accepted::load(cell)?;
    accepted.0.retain(|file| file.name != command);
    accepted.0.push(RuleFile { name: command.to_string(), program, text: text.to_string() });
    let mut rules = match accepted.rules() {
        Ok(rules) => rules,
        Err(problems) => {
            println!(
                "The rules that come with {command} do not fit here yet:\n{}\n\
                 Write what is missing in {}, and then:\n  cellsh rules apply {name}\n  {later}",
                plain_lines(&problems),
                draft(cell, COMMON).display()
            );
            return Ok(());
        }
    };
    rules.allows.retain(|rule| rule.file == command);
    println!("These rules come with {command}:");
    show_abilities(&rules);
    if !agreed {
        if !io::stdin().is_terminal() {
            println!("They do not count. To accept them: {later} --yes");
            return Ok(());
        }
        if !agrees("Allow this?")? {
            println!("Nothing is allowed for {command}. You can write rules in {}", place.display());
            return Ok(());
        }
    }
    accepted.0.sort_by(|a, b| a.name.cmp(&b.name));
    accepted.save(cell, &format!("The rules that come with {command}"))?;
    write_draft(cell, command, text)?;
    println!("The rules are in {}", place.display());
    Ok(())
}

/// Uses the rules that come with a program, whether it is one of cellsh or of
/// a package.
fn add_rules(name: &str, command: &str, agreed: bool) -> Result<()> {
    let folder = existing(name)?;
    let none =
        || format!("no rules come with {command}. `cellsh rules check {name}` shows where to write some");
    if !packages::is_plain_name(command) {
        return Err(none());
    }
    let tree = folder.join("tree");
    let (program, text) = if tree.join("bin").join(command).exists() {
        (membrane::program(command, true, &[]), root::read()?.rules.remove(command))
    } else {
        let files = Files::default();
        let cell = Cell::session(&folder, &files, &[], &|| false)?;
        let package = cell
            .packages
            .iter()
            .find(|package| package.files.iter().any(|file| file.path.strip_prefix("bin/") == Some(command)));
        let package = package.ok_or_else(|| format!("{name} has no program {command}"))?;
        let path = format!("/{}/{}/rules/{command}.rules", packages::SHARE, package.bank.id);
        let text = match files.find(&path) {
            Some(Found::File(content)) => String::from_utf8(content.bytes.borrow().clone()).ok(),
            _ => None,
        };
        (membrane::program(command, false, std::slice::from_ref(package)), text)
    };
    let text = text.ok_or_else(none)?;
    suggest(name, &folder, program, (command, &text), agreed)
}

pub fn plain_lines(text: &str) -> String {
    text.lines().map(plain).collect::<Vec<_>>().join("\n")
}

fn remove(name: &str, package: &str) -> Result<()> {
    let files = Files::default();
    let folder = existing(name)?;
    let mut cell = Cell::alone(&folder, &files)?;
    let Some(found) = cell.packages.iter().find(|found| found.bank.id == package) else {
        return Err(format!("{name} has no package {package:?}. `cellsh list {name}` shows them"));
    };
    packages::remove(&files, found)?;
    let version = plain(&found.bank.version);
    let owner = membrane::owner(found);
    let mut accepted = Accepted::load(&folder)?;
    let count = accepted.0.len();
    accepted.0.retain(|file| file.program.as_ref().is_none_or(|program| program.owner != owner));
    if accepted.0.len() < count {
        accepted.save(&folder, &format!("cellsh remove {package}"))?;
    }
    cell.mount.commit(&format!("cellsh remove {package} {version}"), true)?;
    println!("Removed {package} {version}");
    Ok(())
}

fn upgrade(name: &str) -> Result<()> {
    let files = Files::default();
    let folder = existing(name)?;
    let mut cell = Cell::alone(&folder, &files)?;
    add_drafts(&folder)?;
    files.remove_all("/bin")?;
    add_programs(&files)?;
    let programs = files.list("/bin").unwrap_or_default();
    for package in &cell.packages {
        let mut names = package.files.iter().filter_map(|file| file.path.strip_prefix("bin/"));
        if let Some(taken) = names.find(|name| programs.iter().any(|program| program == name)) {
            let id = &package.bank.id;
            return Err(format!(
                "cellsh has a program {taken} now, and so has the package {id}. To use the one of cellsh:\n  \
                 cellsh remove {name} {id}\n  cellsh upgrade {name}\n  cellsh rules apply {name}"
            ));
        }
    }
    let version = env!("CARGO_PKG_VERSION");
    cell.mount.commit(&format!("cellsh upgrade to {version}"), true)?;
    println!("{name} has the programs of cellsh {version}");
    Ok(())
}
