//! A git repository with its files checked out, in a folder of the machine.
//! Reads and writes it directly: nothing in its settings can start a program.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub use cellsh_bank::Files;
use cellsh_bank::git::{Id, Kind, Objects, id_from_hex, index, loose};
use cellsh_bank::{Release, hex};

pub type Result<T> = std::result::Result<T, String>;

/// Stands for a folder that has nothing in it, which git cannot keep.
pub const EMPTY: &str = ".cellsh-empty-folder";

pub struct Repository {
    folder: PathBuf,
    git: PathBuf,
    /// Whether folders with nothing in them are kept, with an `EMPTY` file.
    keeps_folders: bool,
    /// The full name of the branch that is checked out.
    branch: String,
    /// The newest commit, unless there is none yet.
    pub head: Option<Id>,
}

/// What a commit changes in the folder.
pub struct Change<'a> {
    /// All files after the change.
    pub blobs: &'a BTreeMap<String, Id>,
    /// All files before it.
    pub before: &'a BTreeMap<String, Id>,
    /// The new and changed files.
    pub written: &'a Files,
}

fn at(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

/// Removes the lock of the repository when the work is done or has failed.
struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        // It is gone already if the work was done.
        let _ = fs::remove_file(&self.0);
    }
}

/// Puts a file in place at once, so nobody sees half of it. It is written in
/// the folder of git first, where a leftover does no harm.
pub fn replace(folder: &Path, path: &Path, data: &[u8]) -> Result<()> {
    let temporary = folder.join(format!("cellsh-{}.tmp", std::process::id()));
    let write = || {
        let mut file = File::create(&temporary)?;
        file.write_all(data)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    };
    write().map_err(|error| {
        // The first error is the one that matters.
        let _ = fs::remove_file(&temporary);
        at(path)(error)
    })
}

impl Repository {
    pub fn open(folder: &Path) -> Result<Self> {
        Repository::open_at(folder, &folder.join(".git"), false)
    }

    /// Opens a repository that is not in the folder with its files.
    pub fn open_apart(folder: &Path, git: &Path) -> Result<Self> {
        Repository::open_at(folder, git, true)
    }

    fn open_at(folder: &Path, git: &Path, keeps_folders: bool) -> Result<Self> {
        let head = fs::read_to_string(git.join("HEAD"))
            .map_err(|_| format!("{} is not a git repository", folder.display()))?;
        let branch = head.trim().strip_prefix("ref: ").filter(|name| name.starts_with("refs/heads/"));
        let Some(branch) = branch.filter(|name| !name.contains("..")) else {
            return Err(format!("{}: no branch is checked out", folder.display()));
        };
        let config = fs::read_to_string(git.join("config")).unwrap_or_default().to_lowercase();
        if config.contains("sha256") || config.contains("reftable") {
            return Err(format!(
                "{}: only git repositories with SHA-1 and plain files are supported",
                folder.display()
            ));
        }
        if git.join("MERGE_HEAD").exists() {
            return Err(format!("{}: a merge is not finished", folder.display()));
        }
        let mut repository = Repository {
            folder: folder.to_path_buf(),
            git: git.to_path_buf(),
            keeps_folders,
            branch: branch.to_string(),
            head: None,
        };
        repository.head = repository.resolve(&repository.branch)?;
        Ok(repository)
    }

    /// Makes a repository that holds a release and has its files checked out.
    pub fn create(folder: &Path, release: &Release) -> Result<()> {
        fs::create_dir_all(folder).map_err(at(folder))?;
        if fs::read_dir(folder).map_err(at(folder))?.next().is_some() {
            return Err(format!("{} is not empty", folder.display()));
        }
        let git = folder.join(".git");
        let mut repository = Repository::prepare(folder, &git, "")?;
        let mut blobs = BTreeMap::new();
        for (path, data) in &release.files {
            blobs.insert(path.clone(), Objects::default().insert(Kind::Blob, Rc::clone(data)));
            repository.write(path, data)?;
        }
        repository.store(&release.objects)?;
        repository.tag(&release.manifest.release.tag, &release.commit)?;
        repository.move_head(&release.commit)?;
        replace(&git, &git.join("index"), &index(&blobs))?;
        // Only now it is a repository.
        replace(&git, &git.join("HEAD"), b"ref: refs/heads/main\n")
    }

    /// Makes a repository without commits, next to the folder with its files.
    pub fn create_apart(folder: &Path, git: &Path) -> Result<Self> {
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        let mut repository = Repository::prepare(folder, git, &format!("\tworktree = ../{name}\n"))?;
        repository.keeps_folders = true;
        fs::create_dir_all(folder).map_err(at(folder))?;
        replace(git, &git.join("HEAD"), b"ref: refs/heads/main\n")?;
        Ok(repository)
    }

    /// Makes all of a repository but its `HEAD`.
    fn prepare(folder: &Path, git: &Path, settings: &str) -> Result<Self> {
        for inside in ["objects", "refs/heads", "refs/tags"] {
            let path = git.join(inside);
            fs::create_dir_all(&path).map_err(at(&path))?;
        }
        let config =
            format!("[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n{settings}");
        replace(git, &git.join("config"), config.as_bytes())?;
        Ok(Repository {
            folder: folder.to_path_buf(),
            git: git.to_path_buf(),
            keeps_folders: false,
            branch: "refs/heads/main".to_string(),
            head: None,
        })
    }

    fn git(&self, name: &str) -> PathBuf {
        self.git.join(name)
    }

    fn resolve(&self, name: &str) -> Result<Option<Id>> {
        let path = self.git(name);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                // `git gc` moves the names into one file.
                let packed = fs::read_to_string(self.git("packed-refs")).unwrap_or_default();
                let found =
                    packed.lines().filter_map(|line| line.split_once(' ')).find(|(_, other)| *other == name);
                match found {
                    Some((id, _)) => id.to_string(),
                    None => return Ok(None),
                }
            }
            Err(error) => return Err(at(&path)(error)),
        };
        id_from_hex(text.trim()).map(Some).ok_or(format!("{}: not the name of a commit", path.display()))
    }

    fn object(&self, id: &Id) -> PathBuf {
        let name = hex(id);
        self.git("objects").join(&name[..2]).join(&name[2..])
    }

    /// Reads an object of the repository, unless it was read before.
    fn load(&self, id: &Id, objects: &mut Objects) -> Result<()> {
        if objects.contains(id) {
            return Ok(());
        }
        if let Ok(file) = fs::read(self.object(id)) {
            return objects.add_loose(id, &file).map_err(|error| error.to_string());
        }
        // What `git gc` has packed.
        for entry in fs::read_dir(self.git("objects/pack")).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|end| end == "pack") {
                let pack = fs::read(&path).map_err(at(&path))?;
                objects.add_pack(&pack).map_err(|error| format!("{}: {error}", path.display()))?;
                if objects.contains(id) {
                    return Ok(());
                }
            }
        }
        Err(format!("{}: the object {} is missing", self.git.display(), hex(id)))
    }

    /// Goes to the last commit, if somebody else made one, and gives what is
    /// in it with the data of the files that `known` does not have. After an
    /// error all is as before, so nothing can be committed on top.
    pub fn catch_up(
        &mut self,
        known: &BTreeMap<String, Id>,
    ) -> Result<Option<(BTreeMap<String, Id>, Files)>> {
        let head = self.resolve(&self.branch)?;
        if head == self.head {
            return Ok(None);
        }
        let before = std::mem::replace(&mut self.head, head);
        let read = || {
            let blobs = self.committed()?;
            let new = blobs.iter().filter(|(path, id)| known.get(*path) != Some(id));
            let files =
                new.map(|(path, id)| Ok((path.clone(), self.blob(id)?))).collect::<Result<Files>>()?;
            Ok(Some((blobs, files)))
        };
        read().inspect_err(|_| self.head = before)
    }

    pub fn blob(&self, id: &Id) -> Result<Rc<Vec<u8>>> {
        let mut objects = Objects::default();
        self.load(id, &mut objects)?;
        objects.blob(id).map_err(|error| error.to_string())
    }

    /// The files in the last commit.
    pub fn committed(&self) -> Result<BTreeMap<String, Id>> {
        let text = |error: cellsh_bank::Invalid| error.to_string();
        let mut blobs = BTreeMap::new();
        let Some(head) = &self.head else { return Ok(blobs) };
        let mut objects = Objects::default();
        self.load(head, &mut objects)?;
        let mut folders = vec![(String::new(), objects.commit(head).map_err(text)?.tree)];
        while let Some((prefix, id)) = folders.pop() {
            self.load(&id, &mut objects)?;
            for (mode, name, id) in objects.tree(&id).map_err(text)? {
                if mode == "40000" {
                    folders.push((format!("{prefix}{name}/"), id));
                } else {
                    blobs.insert(format!("{prefix}{name}"), id);
                }
            }
        }
        Ok(blobs)
    }

    /// The files in the folder.
    pub fn found(&self) -> Result<(Files, BTreeMap<String, Id>)> {
        let mut files = Files::new();
        self.read(&self.folder, "", &mut files)?;
        let blob = |(path, data): (&String, &Rc<Vec<u8>>)| {
            (path.clone(), Objects::default().insert(Kind::Blob, Rc::clone(data)))
        };
        let blobs = files.iter().map(blob).collect();
        Ok((files, blobs))
    }

    /// The files in the folder, which must be the ones in the last commit.
    pub fn files(&self) -> Result<(Files, BTreeMap<String, Id>)> {
        let (files, blobs) = self.found()?;
        if blobs != self.committed()? {
            let folder = self.folder.display();
            return Err(format!(
                "{folder}: the files are not the ones in the last commit. Commit them with git first"
            ));
        }
        Ok((files, blobs))
    }

    fn read(&self, folder: &Path, prefix: &str, files: &mut Files) -> Result<()> {
        let before = files.len();
        for entry in fs::read_dir(folder).map_err(at(folder))? {
            let entry = entry.map_err(at(folder))?;
            let path = entry.path();
            let name =
                entry.file_name().into_string().map_err(|_| format!("{path:?}: the name is not UTF-8"))?;
            if prefix.is_empty() && name == ".git" {
                continue;
            }
            // Does not follow links, which could lead out of the folder.
            let found = fs::symlink_metadata(&path).map_err(at(&path))?;
            let inside = format!("{prefix}{name}");
            if found.is_dir() {
                self.read(&path, &format!("{inside}/"), files)?;
            } else if !found.is_file() || is_executable(&found) {
                let reason = "not an ordinary file. Links and files marked as executable are not supported";
                return Err(format!("{}: {reason}", path.display()));
            } else {
                files.insert(inside, Rc::new(fs::read(&path).map_err(at(&path))?));
            }
        }
        if self.keeps_folders && files.len() == before {
            files.insert(format!("{prefix}{EMPTY}"), Rc::default());
        }
        Ok(())
    }

    /// Where a file of the bank is. Its folders must be real ones.
    fn place(&self, path: &str) -> Result<PathBuf> {
        let mut place = self.folder.clone();
        let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
        for folder in folders.split('/').filter(|folder| !folder.is_empty()) {
            place.push(folder);
            if fs::symlink_metadata(&place).is_ok_and(|found| !found.is_dir()) {
                return Err(format!("{} is not a folder", place.display()));
            }
        }
        Ok(place.join(name))
    }

    fn write(&self, path: &str, data: &[u8]) -> Result<()> {
        let place = self.place(path)?;
        if let Some(folder) = place.parent() {
            fs::create_dir_all(folder).map_err(at(folder))?;
        }
        replace(&self.git, &place, data)
    }

    fn store(&self, objects: &Objects) -> Result<()> {
        for (id, kind, data) in objects.iter() {
            let path = self.object(id);
            if path.exists() {
                continue;
            }
            if let Some(folder) = path.parent() {
                fs::create_dir_all(folder).map_err(at(folder))?;
            }
            replace(&self.git, &path, &loose(kind, data))?;
        }
        Ok(())
    }

    fn move_head(&mut self, commit: &Id) -> Result<()> {
        let path = self.git(&self.branch);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(at(folder))?;
        }
        replace(&self.git, &path, format!("{}\n", hex(commit)).as_bytes())?;
        self.head = Some(*commit);
        Ok(())
    }

    pub fn has_tag(&self, tag: &str) -> Result<bool> {
        Ok(self.resolve(&format!("refs/tags/{tag}"))?.is_some())
    }

    fn tag(&self, tag: &str, commit: &Id) -> Result<()> {
        let path = self.git("refs/tags").join(tag);
        fs::create_dir_all(self.git("refs/tags")).map_err(at(&path))?;
        let mut file = OpenOptions::new().write(true).create_new(true).open(&path).map_err(at(&path))?;
        file.write_all(format!("{}\n", hex(commit)).as_bytes()).map_err(at(&path))
    }

    /// Remembers what was released under which version.
    pub fn add_release(&self, release: &Release) -> Result<()> {
        self.store(&release.objects)?;
        self.tag(&release.manifest.release.tag, &release.commit)
    }

    /// Makes one commit, and brings the files in the folder up to date.
    pub fn commit(&mut self, change: &Change, message: &str, time: u64) -> Result<()> {
        // Git uses the same lock.
        let path = self.git("index.lock");
        let mut file = OpenOptions::new().write(true).create_new(true).open(&path).map_err(|error| {
            match error.kind() {
                ErrorKind::AlreadyExists => {
                    format!("another program is using it ({} exists)", path.display())
                }
                _ => at(&path)(error),
            }
        })?;
        let lock = Lock(path);
        if self.resolve(&self.branch)? != self.head {
            return Err("another program made a commit since it was mounted. Start cellsh again".to_string());
        }
        let removed: Vec<&String> =
            change.before.keys().filter(|path| !change.blobs.contains_key(*path)).collect();
        for path in change.written.keys().chain(removed.iter().copied()) {
            self.check_untouched(path, change)?;
        }

        let mut objects = Objects::default();
        for data in change.written.values() {
            objects.insert(Kind::Blob, Rc::clone(data));
        }
        let tree = objects.add_tree(change.blobs).map_err(|error| error.to_string())?;
        let commit = objects.add_commit(&tree, self.head.as_slice(), time, message);
        self.store(&objects)?;
        for path in removed {
            let place = self.place(path)?;
            match fs::remove_file(&place) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(at(&place)(error)),
                _ => {}
            }
            // Git keeps no empty folders. The first one that is not empty stays.
            let folders = place.ancestors().skip(1).take_while(|folder| *folder != self.folder);
            let _ = folders.map(fs::remove_dir).take_while(|result| result.is_ok()).count();
        }
        for (path, data) in change.written {
            self.write(path, data)?;
        }
        self.move_head(&commit)?;
        file.write_all(&index(change.blobs)).map_err(at(&lock.0))?;
        fs::rename(&lock.0, self.git("index")).map_err(at(&lock.0))
    }

    /// Refuses to overwrite what somebody else changed in the folder.
    fn check_untouched(&self, path: &str, change: &Change) -> Result<()> {
        // A file that is removed may have the name of a folder that is new.
        let is_removed = |folder| change.before.contains_key(folder) && !change.blobs.contains_key(folder);
        if path.match_indices('/').any(|(end, _)| is_removed(&path[..end])) {
            return Ok(());
        }
        let place = self.place(path)?;
        let found = match fs::read(&place) {
            Ok(data) => Some(Objects::default().insert(Kind::Blob, Rc::new(data))),
            Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => None,
            Err(_) if place.is_dir() => None,
            Err(error) => return Err(at(&place)(error)),
        };
        // The second is the case after an attempt that failed halfway.
        if found.as_ref() == change.before.get(path) || found.as_ref() == change.blobs.get(path) {
            return Ok(());
        }
        Err(format!("{} was changed by another program", place.display()))
    }
}

#[cfg(unix)]
fn is_executable(found: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    found.permissions().mode() & 0o100 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &fs::Metadata) -> bool {
    false
}
