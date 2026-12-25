//! A folder of the machine whose files are in the cell. Each command that
//! changes them becomes a commit.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

use cellsh_bank::git::{Id, Kind, Objects};
use cellsh_shell::files::{Content, Files};

use crate::banks::{contents, now};
use crate::repository::{Change, EMPTY, Repository, Result};

pub struct Mount {
    files: Files,
    at: String,
    repository: Repository,
    /// What the last commit holds.
    blobs: BTreeMap<String, Id>,
    /// The age of each file at that time.
    ages: BTreeMap<String, u64>,
    /// The empty folders at that time, if they are kept.
    empty: Option<BTreeSet<String>>,
    /// Folders in it that only hold what is not kept, such as other mounts.
    without: Vec<String>,
    /// Where changes wait until something else is committed.
    can_wait: Option<String>,
}

fn is_in(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

fn above(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(folder, _)| if folder.is_empty() { "/" } else { folder })
}

/// The folder that a file in git stands for.
fn empty_folder<'a>(path: &'a str, data: &[u8]) -> Option<&'a str> {
    path.strip_suffix(EMPTY)?.strip_suffix('/').filter(|_| data.is_empty())
}

impl Mount {
    /// Mounts a folder of its own.
    pub fn new(files: &Files, at: &str, folder: &Path) -> Result<Self> {
        let repository = Repository::open(folder)?;
        let (found, blobs) = repository.files()?;
        files.mount(at, contents(found), true).map_err(|error| format!("{at}: {error}"))?;
        let mut mount = Mount {
            files: files.clone(),
            at: at.to_string(),
            repository,
            blobs,
            ages: BTreeMap::new(),
            empty: None,
            without: Vec::new(),
            can_wait: None,
        };
        mount.ages = mount.look().0.into_iter().map(|(path, file)| (path, file.changed.get())).collect();
        Ok(mount)
    }

    /// Mounts the files of a whole cell. Nothing in the folders `without` is
    /// kept, and changes in `can_wait` alone make no commit. These paths have
    /// no slash at the start.
    pub fn whole(
        files: &Files,
        repository: Repository,
        (found, blobs): (cellsh_bank::Files, BTreeMap<String, Id>),
        without: Vec<String>,
        can_wait: &str,
    ) -> Result<Self> {
        let (folders, found): (cellsh_bank::Files, _) =
            found.into_iter().partition(|(path, data)| empty_folder(path, data).is_some());
        files.mount("/", contents(found), true)?;
        for path in folders.keys().filter_map(|path| empty_folder(path, &[])) {
            files.make_folders(&format!("/{path}"))?;
        }
        let mut mount = Mount {
            files: files.clone(),
            at: "/".to_string(),
            repository,
            blobs,
            ages: BTreeMap::new(),
            empty: Some(BTreeSet::new()),
            without,
            can_wait: Some(can_wait.to_string()),
        };
        let (found, empty) = mount.look();
        mount.ages = found.into_iter().map(|(path, file)| (path, file.changed.get())).collect();
        mount.empty = empty;
        Ok(mount)
    }

    /// The files as they are now, and the empty folders if they are kept.
    fn look(&self) -> (Vec<(String, Content)>, Option<BTreeSet<String>>) {
        let is_kept = |path: &str| !self.without.iter().any(|folder| is_in(path, folder));
        let mut found = self.files.below(&self.at);
        found.retain(|(path, _)| is_kept(path));
        let empty = self.empty.as_ref().map(|_| {
            let folders = self.files.empty_below(&self.at).into_iter().filter(|path| is_kept(path));
            folders.chain(self.without.iter().cloned()).collect()
        });
        (found, empty)
    }

    /// Takes in what others committed since the last commit that this knows.
    /// Nothing may have changed here in the meantime, apart from what waits.
    pub fn catch_up(&mut self) -> Result<()> {
        let Some((blobs, new)) = self.repository.catch_up(&self.blobs)? else { return Ok(()) };
        let is_outside = |path: &str| !self.without.iter().any(|folder| is_in(path, folder));
        let removed = self.blobs.keys().filter(|path| !blobs.contains_key(*path) && is_outside(path));
        for path in removed {
            // Folders last as long as there is something in them, or a file
            // that says so.
            let place = format!("/{}", path.strip_suffix(EMPTY).unwrap_or(path).trim_end_matches('/'));
            self.ages.remove(path);
            if !path.ends_with(EMPTY) {
                self.files.remove_all(&place)?;
            }
            let mut folder = if path.ends_with(EMPTY) { Some(place.as_str()) } else { above(&place) };
            while let Some(path) = folder.filter(|path| *path != "/") {
                let is_empty = self.files.list(path).is_some_and(|names| names.is_empty());
                if !is_empty || blobs.contains_key(&format!("{}/{EMPTY}", &path[1..])) {
                    break;
                }
                self.files.remove_all(path)?;
                folder = above(path);
            }
        }
        for (path, data) in new.into_iter().filter(|(path, _)| is_outside(path)) {
            if let Some(folder) = empty_folder(&path, &data) {
                self.files.make_folders(&format!("/{folder}"))?;
                continue;
            }
            let content = self.files.put(&format!("/{path}"), Rc::unwrap_or_clone(data))?;
            self.ages.insert(path, content.changed.get());
        }
        self.blobs = blobs;
        self.empty = self.look().1;
        Ok(())
    }

    /// Makes a commit if the command changed something. False if that failed,
    /// which was reported. The `last` time nothing waits any more.
    pub fn save(&mut self, command: &str, last: bool) -> bool {
        match self.commit(command, last) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("cellsh: {}: the changes are not saved: {error}", self.at);
                false
            }
        }
    }

    pub fn commit(&mut self, message: &str, last: bool) -> Result<()> {
        let (found, empty) = self.look();
        let matters = |path: &str| last || !self.can_wait.as_ref().is_some_and(|folder| is_in(path, folder));
        let before = self.ages.iter().filter(|(path, _)| matters(path)).count();
        let mut now_there = found.iter().filter(|(path, _)| matters(path));
        let is_same = now_there.clone().count() == before
            && now_there.all(|(path, file)| self.ages.get(path) == Some(&file.changed.get()));
        if is_same && self.empty == empty {
            return Ok(());
        }
        let mut blobs = BTreeMap::new();
        let mut written = cellsh_bank::Files::new();
        let mut ages = BTreeMap::new();
        for (path, file) in found {
            let age = file.changed.get();
            ages.insert(path.clone(), age);
            if let Some(id) = self.blobs.get(&path)
                && self.ages.get(&path) == Some(&age)
            {
                blobs.insert(path, *id);
                continue;
            }
            self.add(path, Rc::new(file.bytes.borrow().clone()), &mut blobs, &mut written);
        }
        for folder in empty.iter().flatten() {
            self.add(format!("{folder}/{EMPTY}"), Rc::default(), &mut blobs, &mut written);
        }
        if blobs != self.blobs {
            let message: String = message.replace('\0', "");
            let change = Change { blobs: &blobs, before: &self.blobs, written: &written };
            self.repository.commit(&change, &message, now())?;
        }
        self.blobs = blobs;
        self.ages = ages;
        self.empty = empty;
        Ok(())
    }

    fn add(
        &self,
        path: String,
        data: Rc<Vec<u8>>,
        blobs: &mut BTreeMap<String, Id>,
        written: &mut cellsh_bank::Files,
    ) {
        let id = Objects::default().insert(Kind::Blob, Rc::clone(&data));
        if self.blobs.get(&path) != Some(&id) {
            written.insert(path.clone(), data);
        }
        blobs.insert(path, id);
    }
}
