//! Networks of cells. A person makes one and says which cells are in it. Then
//! cellsh knows who they are, and nothing more: what they may ask of each
//! other is in the rules of both.

mod boxes;
mod members;
mod service;
mod talk;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, sync_channel};
use std::time::{Duration, Instant};

use cellsh_bank::{date, hex};
use cellsh_membrane::Json;
use cellsh_network::{ECDSA, Identity, List, MAX_RECORD, is_name};
use cellsh_shell::{Answer, Taken};
use sha2::{Digest, Sha256};

use crate::banks::{now, plain};
use crate::cells::{self, existing};
use crate::membrane::{read, text, text_of};
use crate::repository::{Result, replace};
use crate::session;
use crate::started::{DEPTH, itself};
use crate::up;

pub use members::Directory;
use members::{FOLDER, KEY, Membership, at, list_file, networks};
pub use talk::{Ask, send};
use talk::{list_of, number_of, written};

pub const USAGE: &str =
    "       cellsh network new NETWORK [DAYS]         a group of cells that know each other
       cellsh network add NETWORK CELL [NAME]    let a cell in
       cellsh network remove NETWORK NAME        take one out
       cellsh network purpose NETWORK NAME TEXT  say what it is there for, which the others see
       cellsh network renew NETWORK              let the list count for longer
       cellsh network list [NETWORK]             who is in it
       cellsh network boxes CELL                 what other cells sent, and what waits
       cellsh network drop CELL BOX              throw away the first thing that waits in a box
       cellsh network start|stop                 answer for the cells, in the background, or no more
       cellsh network run                        the same, but stay here
       cellsh network service                    a file for systemd or launchd, to start with the computer";

/// Tells a session which programs may send requests, if another cell led to
/// it, and which cells those are.
pub const WITH: &str = "CELLSH_WITH";
pub const CHAIN: &str = "CELLSH_CHAIN";

const DAYS: u64 = 30;
const MAX_DAYS: u64 = 3650;

/// `cellsh up` renews a list that counts for fewer seconds than this.
const RENEW: u64 = 7 * 24 * 60 * 60;

/// How long the one in the background has to show up.
const PATIENCE: Duration = Duration::from_secs(5);

/// How often to look whether the person pressed Ctrl-C.
const LOOK: Duration = Duration::from_millis(50);

/// The programs that may send requests in this session. `None` if there is no
/// such limit.
pub fn only_with() -> Option<Vec<String>> {
    let with = std::env::var(WITH).ok()?;
    Some(with.split(',').filter(|name| !name.is_empty()).map(str::to_string).collect())
}

/// Where the one in the background can be reached.
fn control() -> Result<PathBuf> {
    let home = cells::home()?;
    let sum = hex(&Sha256::digest(home.as_os_str().as_encoded_bytes()));
    Ok(session::sockets()?.join(format!("network-{}", &sum[..24])))
}

fn runner_lock() -> Result<File> {
    let path = cells::home()?.join("network.lock");
    File::options().write(true).create(true).truncate(false).open(&path).map_err(at(&path))
}

fn is_running() -> Result<bool> {
    Ok(UnixStream::connect(control()?).is_ok())
}

fn has_members() -> Result<bool> {
    let is_there = |cell: &Path| cell.join(FOLDER).join("member").exists() && !up::is_down(cell);
    Ok(cells::all()?.iter().any(|(_, cell)| is_there(cell)))
}

/// Makes sure that somebody answers for the cells.
pub fn start() -> Result<()> {
    if is_running()? {
        return Ok(());
    }
    let failed = |error: std::io::Error| format!("the network cannot be started: {error}");
    itself()
        .map_err(failed)?
        .args(["network", "run", "--background"])
        // It does not belong to the program that needs it.
        .env_remove(DEPTH)
        .env_remove(WITH)
        .env_remove(CHAIN)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    wait_until(is_running, "the network does not start. `cellsh network run` shows why")
}

fn wait_until(is_so: impl Fn() -> Result<bool>, otherwise: &str) -> Result<()> {
    let start = Instant::now();
    while !is_so()? {
        if start.elapsed() > PATIENCE {
            return Err(otherwise.to_string());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn run_in_background() -> Result<()> {
    session::go_to_background()?;
    while has_members()? {
        let lock = runner_lock()?;
        if lock.try_lock().is_err() {
            return Ok(());
        }
        service::run_all(false)?;
    }
    Ok(())
}

/// Asks the one in the background something, which starts it if needed.
fn ask(fields: Vec<(&str, Json)>) -> Result<UnixStream> {
    start()?;
    let path = control()?;
    let mut stream = UnixStream::connect(&path).map_err(at(&path))?;
    stream.write_all(format!("{}\n", written(fields)).as_bytes()).map_err(at(&path))?;
    Ok(stream)
}

fn answer(stream: &UnixStream) -> Result<Json> {
    next(&mut BufReader::new(stream))
}

fn next(from: &mut impl BufRead) -> Result<Json> {
    let mut line = String::new();
    from.read_line(&mut line).map_err(|error| error.to_string())?;
    let json = Json::parse(&line).map_err(|_| "the network was stopped".to_string())?;
    match text_of(&json, "error") {
        Some(error) => Err(error.to_string()),
        None => Ok(json),
    }
}

/// Keeps what a program says of a state, for other cells that ask.
pub fn tell(cell: &str, program: &str, place: &str, value: Json) -> Result<()> {
    if value.to_string().len() > MAX_RECORD / 2 {
        return Err(format!("a record has at most {} bytes", MAX_RECORD / 2));
    }
    let fields = [("what", "tell"), ("cell", cell), ("program", program), ("place", place)];
    let mut fields: Vec<_> = fields.map(|(name, value)| (name, text(value))).into();
    fields.push(("value", value));
    answer(&ask(fields)?).map(|_| ())
}

/// The cells that led to what a program does now, for all that it took and did
/// not answer yet.
#[derive(Default)]
pub struct Chains(RefCell<BTreeMap<u64, Vec<String>>>);

impl Chains {
    pub fn all(&self) -> Vec<String> {
        let before = std::env::var(CHAIN).unwrap_or_default();
        let mut all: Vec<String> =
            before.split(',').filter(|id| !id.is_empty()).map(str::to_string).collect();
        for id in self.0.borrow().values().flatten() {
            if !all.contains(id) {
                all.push(id.clone());
            }
        }
        all
    }

    fn add(&self, chain: Vec<String>) -> u64 {
        let mut chains = self.0.borrow_mut();
        let key = chains.keys().next_back().map_or(0, |last| last + 1);
        chains.insert(key, chain);
        key
    }
}

/// Something from another cell that a program waits for, or has.
struct Waiting {
    stream: UnixStream,
    line: Receiver<Result<Json>>,
    /// Who sent it, once it is there, and what is left to read.
    head: Option<String>,
    body: Vec<u8>,
    used: usize,
    is_over: bool,
    chains: Rc<Chains>,
    chain: Option<u64>,
    interrupted: Rc<dyn Fn() -> bool>,
}

/// Waits for the next thing in a box of a program.
pub fn take(
    cell: &str,
    program: &str,
    place: &str,
    chains: &Rc<Chains>,
    interrupted: Rc<dyn Fn() -> bool>,
) -> Result<Box<dyn Taken>> {
    let fields = [("what", "take"), ("cell", cell), ("program", program), ("place", place)];
    let stream = ask(fields.map(|(name, value)| (name, text(value))).into())?;
    let mut reads = BufReader::new(stream.try_clone().map_err(|error| error.to_string())?);
    // Whether it may wait there at all.
    next(&mut reads)?;
    let (line_to, line) = sync_channel(1);
    std::thread::spawn(move || drop(line_to.send(next(&mut reads))));
    Ok(Box::new(Waiting {
        stream,
        line,
        head: None,
        body: Vec::new(),
        used: 0,
        is_over: false,
        chains: Rc::clone(chains),
        chain: None,
        interrupted,
    }))
}

impl Waiting {
    fn arrives(&mut self, found: Option<Result<Json>>) {
        let found = match found {
            Some(Ok(found)) => found,
            Some(Err(error)) => {
                eprintln!("cellsh: {error}");
                self.is_over = true;
                return;
            }
            None => {
                self.is_over = true;
                return;
            }
        };
        let Some(from) = text_of(&found, "from") else {
            self.is_over = true;
            return;
        };
        let again = found.field("again") == Some(&Json::Bool(true));
        self.head = Some(format!("{from}{}", if again { "\nagain" } else { "" }));
        self.body = found.field("body").map_or(Vec::new(), |body| format!("{body}\n").into_bytes());
        self.chain = Some(self.chains.add(list_of(&found, "chain").unwrap_or_default()));
    }

    fn is_waiting(&self) -> bool {
        self.head.is_none() && !self.is_over
    }

    /// Nobody answers for it any more.
    fn forget(&mut self) {
        if let Some(chain) = self.chain.take() {
            self.chains.0.borrow_mut().remove(&chain);
        }
    }
}

impl Answer for Waiting {
    fn head(&mut self) -> Option<&str> {
        while self.is_waiting() {
            match self.line.recv_timeout(LOOK) {
                Ok(found) => self.arrives(Some(found)),
                Err(RecvTimeoutError::Disconnected) => self.arrives(None),
                Err(RecvTimeoutError::Timeout) if (self.interrupted)() => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        self.head.as_deref()
    }

    fn read(&mut self, buffer: &mut [u8]) -> Option<usize> {
        self.head()?;
        let rest = &self.body[self.used..];
        let length = rest.len().min(buffer.len());
        buffer[..length].copy_from_slice(&rest[..length]);
        self.used += length;
        Some(length)
    }

    fn is_ready(&mut self) -> bool {
        if self.is_waiting() {
            match self.line.try_recv() {
                Ok(found) => self.arrives(Some(found)),
                Err(TryRecvError::Disconnected) => self.arrives(None),
                Err(TryRecvError::Empty) => return false,
            }
        }
        true
    }
}

impl Taken for Waiting {
    fn answer(&mut self, status: u16, body: &[u8]) -> bool {
        let body = std::str::from_utf8(body).ok().map(str::trim);
        let Some(body) = body.filter(|body| body.len() <= MAX_RECORD / 2) else { return false };
        let body = if body.is_empty() { None } else { Some(Json::parse(body)) };
        let Ok(body) = body.transpose() else { return false };
        if self.head.is_none() || self.chain.is_none() || !(200..600).contains(&status) {
            return false;
        }
        let mut fields = vec![("status", number_of(status))];
        fields.extend(body.map(|body| ("body", body)));
        self.forget();
        self.stream.write_all(format!("{}\n", written(fields)).as_bytes()).is_ok()
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.forget();
        // The one who reads from it ends too.
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// The other cells in the network, as a file for the cell. `None` if it is in
/// none.
pub fn hosts(cell: &Path) -> Option<String> {
    let view = Directory::new(cell).view().ok()?;
    let line = |member: &cellsh_network::Member| {
        let own = if member.id == view.own.id { "  # this cell" } else { "" };
        format!("{}  {}{own}\n", member.id, member.name)
    };
    let about = "# The cells in the network. Being here gives no rights. cellsh writes this file.\n";
    Some(about.to_string() + &view.list.members.iter().map(line).collect::<String>())
}

/// A network, with the key that signs its list.
struct Network {
    name: String,
    folder: PathBuf,
    identity: Identity,
    list: List,
    _lock: File,
}

impl Network {
    fn open(name: &str) -> Result<Self> {
        let folder = networks()?.join(name);
        let key = folder.join(KEY);
        let key = Some(name).filter(|name| is_name(name)).map(|_| read(&key)).transpose()?.flatten();
        let key =
            key.ok_or_else(|| format!("there is no network {name:?}. `cellsh network list` shows them"))?;
        let lock = folder.join("lock");
        let lock = File::options().write(true).create(true).truncate(false).open(&lock).map_err(at(&lock))?;
        lock.lock().map_err(|error| error.to_string())?;
        let identity = Identity::parse(ECDSA, &key)?;
        let content = read(&list_file(name)?)?.ok_or("the list of members is not there")?;
        let list = List::read(&content, &identity.id())?;
        Ok(Network { name: name.to_string(), folder, identity, list, _lock: lock })
    }

    /// Signs the list, and tells the cells here to believe no older one.
    fn save(&mut self) -> Result<()> {
        let signed = self.list.sign(&self.identity, now())?;
        replace(&self.folder, &self.folder.join("members"), signed.as_bytes())?;
        for (_, cell) in cells::all()? {
            if let Some(own) = Membership::load(&cell)?.filter(|own| own.owner == self.identity.id()) {
                own.save(&cell, self.list.number)?;
            }
        }
        Ok(())
    }
}

fn new(name: &str, days: &str) -> Result<()> {
    if !is_name(name) {
        return Err(format!("{name:?} cannot be the name of a network. Use small letters, digits and -"));
    }
    let days = days.parse().ok().filter(|days| (1..=MAX_DAYS).contains(days));
    let days = days.ok_or(format!("the list counts for 1 to {MAX_DAYS} days"))?;
    let folder = networks()?.join(name);
    if folder.exists() {
        return Err(format!("there is a network {name} already"));
    }
    let secret = Identity::secret()?;
    let identity = Identity::parse(ECDSA, &secret)?;
    let signed = List::new(name, days).sign(&identity, now())?;
    let unfinished = networks()?.join(format!(".{name}.{}", std::process::id()));
    fs::create_dir_all(&unfinished).map_err(at(&unfinished))?;
    let key = unfinished.join(KEY);
    crate::banks::write_new(&key, format!("{secret}\n").as_bytes(), true)?;
    crate::banks::write_new(&unfinished.join("members"), signed.as_bytes(), false)?;
    fs::rename(&unfinished, &folder).map_err(at(&folder))?;
    Ok(())
}

/// Lets a cell in, and gives its ID.
fn add(network: &str, name: &str, known_as: &str) -> Result<String> {
    let cell = existing(name)?;
    if !is_name(known_as) {
        return Err(format!(
            "{known_as:?} cannot be a name in a network. Give another one, with small letters, digits and -:\n  \
             cellsh network add {network} {name} NAME"
        ));
    }
    let mut network = Network::open(network)?;
    if let Some(own) = Membership::load(&cell)? {
        return Err(format!("{name} is in the network {} already", own.network));
    }
    if network.list.members.iter().any(|member| member.name == known_as) {
        return Err(format!("there is a {known_as} in {} already", network.name));
    }
    let (own, member) = Membership::new(&network.name, &network.identity.id(), known_as, ECDSA)?;
    let id = own.id.clone();
    network.list.members.push(member);
    own.save(&cell, 0)?;
    if let Err(error) = network.save() {
        // The first error is the one that matters.
        let _ = fs::remove_file(cell.join(FOLDER).join("member"));
        return Err(error);
    }
    answers(&id, true)?;
    Ok(id)
}

/// Waits until somebody answers for a cell, or nobody does any more.
fn answers(id: &str, wanted: bool) -> Result<()> {
    let socket = talk::socket(id)?;
    if wanted {
        start()?;
        return wait_until(
            || Ok(socket.exists()),
            "nobody answers for the cell. `cellsh network run` shows why",
        );
    }
    wait_until(|| Ok(!is_running()? || !socket.exists()), "the network still answers for the cell")
}

/// Whether a cell is in a network as it should be, for some days still.
pub fn is_well(cell: &Path, network: &str, known_as: &str, purpose: &str) -> Result<bool> {
    let Some(own) = Membership::load(cell)?.filter(|own| own.network == network) else { return Ok(false) };
    let list = Network::open(network)?.list;
    let is_it = |member: &&cellsh_network::Member| member.id == own.id;
    let is_right = |member: &cellsh_network::Member| member.name == known_as && member.purpose == purpose;
    Ok(list.until > now() + RENEW && list.members.iter().find(is_it).is_some_and(is_right))
}

/// Makes sure that a cell is in a network, and that others reach it there.
pub fn join(network: &str, name: &str, known_as: &str, purpose: &str) -> Result<()> {
    if !networks()?.join(network).exists() {
        new(network, &DAYS.to_string())?;
    }
    match Membership::load(&existing(name)?)?.filter(|own| own.network == network) {
        Some(own) => answers(&own.id, true)?,
        None => drop(add(network, name, known_as)?),
    }
    let mut network = Network::open(network)?;
    match network.list.members.iter_mut().find(|member| member.name == known_as) {
        Some(member) if member.purpose != purpose => member.purpose = purpose.to_string(),
        _ => {}
    }
    // The list counts for some days from now on.
    network.save()
}

/// Waits until nobody answers any more for a cell that is down.
pub fn leaves(cell: &Path) -> Result<()> {
    match Membership::load(cell)? {
        Some(own) => answers(&own.id, false),
        None => Ok(()),
    }
}

fn remove(network: &str, name: &str) -> Result<()> {
    let mut network = Network::open(network)?;
    let at = network.list.members.iter().position(|member| member.name == name);
    let at = at.ok_or_else(|| format!("there is no {name} in {}", network.name))?;
    let member = network.list.members.remove(at);
    network.save()?;
    for (_, cell) in cells::all()? {
        if Membership::load(&cell)?.is_some_and(|own| own.id == member.id) {
            let file = cell.join(FOLDER).join("member");
            fs::remove_file(&file).map_err(members::at(&file))?;
        }
    }
    println!("{name} is not in {} any more.", network.name);
    Ok(())
}

fn purpose(network: &str, name: &str, purpose: &str) -> Result<()> {
    let mut network = Network::open(network)?;
    let member = network.list.members.iter_mut().find(|member| member.name == name);
    let member = member.ok_or_else(|| format!("there is no {name} in {}", network.name))?;
    member.purpose = purpose.trim().to_string();
    network.save()
}

/// What the program `cell` wants to know: who else is there, for a person or
/// for a message to all of them. Gives the exit code.
pub fn for_program(cell: &str, words: &[String]) -> Result<i32> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let is_for_all = match words.as_slice() {
        ["cell", "list"] => false,
        ["cell", "all"] => true,
        _ => return Err("this is not understood".to_string()),
    };
    // Each cell that hears it could tell all others again.
    if is_for_all && std::env::var(CHAIN).is_ok_and(|chain| !chain.is_empty()) {
        return Err("another cell led to this, so it cannot be sent to all".to_string());
    }
    let view = Directory::new(&existing(cell)?).view()?;
    let mut lines = String::new();
    for member in &view.list.members {
        let own = if member.id == view.own.id { "this" } else { "" };
        lines += &format!("{}\t{}\t{own}\t{}\n", member.name, member.id, member.purpose);
    }
    // Whoever asked may be gone.
    let _ = std::io::stdout().write_all(lines.as_bytes());
    Ok(0)
}

fn list(wanted: Option<&str>) -> Result<()> {
    let names = match wanted {
        Some(name) => vec![name.to_string()],
        None => {
            let entries = fs::read_dir(networks()?).into_iter().flatten().flatten();
            let mut names: Vec<_> =
                entries.filter_map(|entry| entry.file_name().into_string().ok()).collect();
            names.retain(|name| is_name(name));
            names.sort();
            names
        }
    };
    if names.is_empty() {
        println!("There are no networks. Make one with: cellsh network new NAME");
    }
    for name in names {
        let network = Network::open(&name)?;
        let list = &network.list;
        let age = if list.until <= now() { "too old since" } else { "counts until" };
        println!("{name}, {age} {}", date(list.until));
        let width = list.members.iter().map(|member| member.name.len()).max().unwrap_or(0);
        for member in &list.members {
            println!("  {:<width$}  {}", member.name, member.id);
            if !member.purpose.is_empty() {
                println!("  {:<width$}  {}", "", member.purpose);
            }
        }
    }
    Ok(())
}

fn tell_of(name: &str) -> Result<()> {
    println!("Made the network {name}. Its key is in {}", networks()?.join(name).join(KEY).display());
    println!("Let cells in with: cellsh network add {name} CELL");
    Ok(())
}

fn tell_of_member(network: &str, name: &str, id: &str) {
    println!("{name}  {id}");
    println!("It is in {network} now. What it may do there is in the rules.");
}

fn service_file() -> Result<()> {
    crate::cron::print_service("Networks of cellsh", "network run")
}

pub fn command(args: &[&str]) -> Result<()> {
    match args {
        ["new", name] => new(name, &DAYS.to_string()).and_then(|()| tell_of(name)),
        ["new", name, days] => new(name, days).and_then(|()| tell_of(name)),
        ["add", network, cell] => add(network, cell, cell).map(|id| tell_of_member(network, cell, &id)),
        ["add", network, cell, name] => add(network, cell, name).map(|id| tell_of_member(network, name, &id)),
        ["remove", network, name] => remove(network, name),
        ["purpose", network, name, text] => purpose(network, name, text),
        ["renew", network] => {
            let mut network = Network::open(network)?;
            network.save()?;
            println!("The list of {} counts until {}.", network.name, date(network.list.until));
            Ok(())
        }
        ["list"] => list(None),
        ["list", network] => list(Some(network)),
        ["boxes", cell] => {
            existing(cell)?;
            match answer(&ask(vec![("what", text("show")), ("cell", text(*cell))])?)? {
                Json::Text(shown) if shown.is_empty() => println!("Nothing waits."),
                Json::Text(shown) => shown.lines().for_each(|line| println!("{}", plain(line))),
                _ => {}
            }
            Ok(())
        }
        ["drop", cell, place] => {
            existing(cell)?;
            let place = place.trim_start_matches('/');
            answer(&ask(vec![("what", text("drop")), ("cell", text(*cell)), ("place", text(place))])?)?;
            Ok(())
        }
        ["start"] if !has_members()? => Err("no cell is in a network".to_string()),
        ["start"] => start(),
        ["stop"] => {
            if is_running()? {
                ask(vec![("what", text("stop"))])?;
            }
            wait_until(|| Ok(!is_running()?), "it does not stop")
        }
        ["run", "--background"] => run_in_background(),
        ["run"] => {
            let lock = runner_lock()?;
            if lock.try_lock().is_err() {
                return Err("it runs already. `cellsh network stop` ends it".to_string());
            }
            service::run_all(true)
        }
        ["service"] => service_file(),
        _ => Err(format!("usage:\n{USAGE}")),
    }
}
