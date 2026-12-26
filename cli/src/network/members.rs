//! Who a cell is in its network, and who the others are. The keys are outside
//! of the cell. The list of members is signed by a person, and read again
//! whenever it matters, so somebody who is taken out is out at once.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use cellsh_bank::{from_hex, hex};
use cellsh_membrane::Json;
use cellsh_network::{Identity, List, Member, exchange_pair};

use crate::banks::now;
use crate::cells;
use crate::membrane::{fields, number, read, text, text_of};
use crate::repository::{Result, replace};

/// The folder of a cell for this.
pub const FOLDER: &str = "network";
const FILE: &str = "member";

/// The folder of a network, with the key of the person and the list.
const NETWORKS: &str = "networks";
pub const KEY: &str = "key";
const LIST: &str = "members";

pub fn at(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

pub fn networks() -> Result<PathBuf> {
    Ok(cells::home()?.join(NETWORKS))
}

pub fn list_file(network: &str) -> Result<PathBuf> {
    Ok(networks()?.join(network).join(LIST))
}

/// What a cell knows of itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Membership {
    pub network: String,
    /// The ID of whoever signs the list.
    pub owner: String,
    pub id: String,
    pub suite: u32,
    /// What the ID comes from. It signs the key for connections.
    secret: String,
    /// The secret for connections.
    pub exchange: Vec<u8>,
    /// The number of the last list that this cell was told of.
    least: u64,
}

impl Membership {
    /// A new one, with its line for the list.
    pub fn new(network: &str, owner: &str, name: &str, suite: u32) -> Result<(Self, Member)> {
        let secret = Identity::secret()?;
        let identity = Identity::parse(suite, &secret)?;
        let (exchange, public) = exchange_pair(suite)?;
        let member = Member::new(owner, name, &identity, &public)?;
        let (network, owner) = (network.to_string(), owner.to_string());
        Ok((Membership { network, owner, id: identity.id(), suite, secret, exchange, least: 0 }, member))
    }

    fn read(content: &str) -> Option<Self> {
        let json = Json::parse(content).ok()?;
        let get = |name| text_of(&json, name).map(str::to_string);
        let count = |name| json.field(name)?.to_string().parse().ok();
        Some(Membership {
            network: get("network")?,
            owner: get("owner")?,
            id: get("id")?,
            suite: u32::try_from(count("suite")?).ok()?,
            secret: get("secret")?,
            exchange: from_hex(&get("exchange")?)?,
            least: count("least")?,
        })
    }

    pub fn load(cell: &Path) -> Result<Option<Self>> {
        let path = cell.join(FOLDER).join(FILE);
        let Some(content) = read(&path)? else { return Ok(None) };
        Membership::read(&content).map(Some).ok_or_else(|| format!("{} is damaged", path.display()))
    }

    /// `least` is the number of the list that counts from now on.
    pub fn save(&self, cell: &Path, least: u64) -> Result<()> {
        let folder = cell.join(FOLDER);
        fs::create_dir_all(&folder).map_err(at(&folder))?;
        let json = fields([
            ("network", text(&self.network)),
            ("owner", text(&self.owner)),
            ("id", text(&self.id)),
            ("suite", number(self.suite.into())),
            ("secret", text(&self.secret)),
            ("exchange", text(hex(&self.exchange))),
            ("least", number(least)),
        ]);
        let path = folder.join(FILE);
        replace(&folder, &path, format!("{json}\n").as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(at(&path))?;
        }
        Ok(())
    }

    /// What both sides of a connection to a cell say it is for.
    pub fn purpose(&self, to: &str) -> Vec<u8> {
        format!("cellsh connection 1\n{}\n{to}\n", self.owner).into_bytes()
    }
}

/// The network as a cell sees it.
pub struct View {
    pub own: Membership,
    pub list: List,
}

/// Reads who is in the network, and checks signatures only when something
/// changed.
pub struct Directory {
    cell: PathBuf,
    known: Mutex<Option<([String; 2], Arc<View>)>>,
}

impl Directory {
    pub fn new(cell: &Path) -> Self {
        Directory { cell: cell.to_path_buf(), known: Mutex::default() }
    }

    /// The error says why the cell cannot talk to others now.
    pub fn view(&self) -> Result<Arc<View>> {
        let place = self.cell.join(FOLDER).join(FILE);
        let own = read(&place)?.ok_or("this cell is in no network")?;
        let own_read = || Membership::read(&own).ok_or_else(|| format!("{} is damaged", place.display()));
        let mut known = self.known.lock().map_err(|_| "the list of members cannot be read")?;
        let network = match &*known {
            Some(([before, _], view)) if *before == own => view.own.network.clone(),
            _ => own_read()?.network,
        };
        let list = read(&list_file(&network)?)?.ok_or("the list of members is not there")?;
        let texts = [own, list];
        let view = match &*known {
            Some((before, view)) if *before == texts => Arc::clone(view),
            _ => {
                let own = Membership::read(&texts[0]).ok_or("the keys of the cell are damaged")?;
                let list = List::read(&texts[1], &own.owner)?;
                let view = Arc::new(View { own, list });
                *known = Some((texts, Arc::clone(&view)));
                view
            }
        };
        view.list.check_age(view.own.least, now())?;
        if view.list.with_id(&view.own.id).is_none() {
            return Err(format!("this cell is not in the network {} any more", view.own.network));
        }
        Ok(view)
    }
}
