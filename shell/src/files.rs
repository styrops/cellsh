//! The files of a cell. They live in memory and no path leads out of them.
//! Errors are the texts that Unix programs show.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The most one file or pipe may hold.
pub const MAX_FILE: usize = 64 * 1024 * 1024;

pub type Content = Rc<FileData>;

#[derive(Default)]
pub struct FileData {
    pub bytes: RefCell<Vec<u8>>,
    /// Grows with every change, so files can be compared by age.
    pub changed: Cell<u64>,
}

impl FileData {
    pub fn touch(&self) {
        static CLOCK: AtomicU64 = AtomicU64::new(1);
        self.changed.set(CLOCK.fetch_add(1, Ordering::Relaxed));
    }
}

enum Node {
    File(Content),
    Folder(BTreeMap<String, Node>),
}

pub enum Found {
    File(Content),
    Folder,
}

struct Tree {
    root: Node,
    /// Folders that were put in place from outside, and whether what is in
    /// them can be changed.
    mounts: BTreeMap<String, bool>,
}

/// Clones are the same files.
#[derive(Clone)]
pub struct Files(Rc<RefCell<Tree>>);

impl Default for Files {
    fn default() -> Self {
        let root = Node::Folder(BTreeMap::new());
        Files(Rc::new(RefCell::new(Tree { root, mounts: BTreeMap::new() })))
    }
}

/// The absolute form of `path`, seen from `folder`.
pub fn absolute(folder: &str, path: &str) -> String {
    let joined = if path.starts_with('/') { path.to_string() } else { format!("{folder}/{path}") };
    let mut names: Vec<&str> = Vec::new();
    for name in joined.split('/') {
        match name {
            "" | "." => {}
            ".." => {
                names.pop();
            }
            _ => names.push(name),
        }
    }
    format!("/{}", names.join("/"))
}

fn names(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|name| !name.is_empty())
}

/// Splits off the last name of a path.
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

pub type Result<T> = std::result::Result<T, &'static str>;

pub const NOT_FOUND: &str = "No such file or directory";
pub const NOT_A_FOLDER: &str = "Not a directory";
pub const IS_A_FOLDER: &str = "Is a directory";
pub const EXISTS: &str = "File exists";
pub const NOT_EMPTY: &str = "Directory not empty";
pub const READ_ONLY: &str = "Read-only file system";
pub const BUSY: &str = "Device or resource busy";
pub const TOO_LARGE: &str = "File too large";

impl Tree {
    fn node(&self, path: &str) -> Option<&Node> {
        names(path).try_fold(&self.root, |node, name| match node {
            Node::Folder(children) => children.get(name),
            Node::File(_) => None,
        })
    }

    /// What is in the folder at `path`.
    fn children(&mut self, path: &str) -> Result<&mut BTreeMap<String, Node>> {
        let mut node = &mut self.root;
        for name in names(path) {
            let Node::Folder(children) = node else { return Err(NOT_A_FOLDER) };
            node = children.get_mut(name).ok_or(NOT_FOUND)?;
        }
        match node {
            Node::Folder(children) => Ok(children),
            Node::File(_) => Err(NOT_A_FOLDER),
        }
    }

    /// Creates a folder and the ones above it.
    fn make_all(&mut self, path: &str) -> Result<&mut BTreeMap<String, Node>> {
        let mut node = &mut self.root;
        for name in names(path) {
            let Node::Folder(children) = node else { return Err(NOT_A_FOLDER) };
            node = children.entry(name.to_string()).or_insert_with(|| Node::Folder(BTreeMap::new()));
        }
        match node {
            Node::Folder(children) => Ok(children),
            Node::File(_) => Err(EXISTS),
        }
    }

    /// The innermost mount around `path` decides.
    fn is_writable(&self, path: &str) -> bool {
        let inside = |mount: &str| {
            let rest = path.strip_prefix(mount.trim_end_matches('/'));
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        self.mounts.iter().rev().find(|(mount, _)| inside(mount)).is_none_or(|(_, writable)| *writable)
    }

    /// Refuses changes to a name inside a read-only folder.
    fn check(&self, path: &str) -> Result<()> {
        if self.is_writable(path) { Ok(()) } else { Err(READ_ONLY) }
    }

    fn can_remove(&self, path: &str) -> Result<()> {
        if path == "/" || self.mounts.contains_key(path) {
            return Err(BUSY);
        }
        self.check(path)
    }
}

/// All paths are absolute, as made by [`absolute`].
impl Files {
    pub fn find(&self, path: &str) -> Option<Found> {
        Some(match self.0.borrow().node(path)? {
            Node::File(content) => Found::File(Rc::clone(content)),
            Node::Folder(_) => Found::Folder,
        })
    }

    /// The names in a folder, sorted.
    pub fn list(&self, path: &str) -> Option<Vec<String>> {
        match self.0.borrow().node(path)? {
            Node::Folder(children) => Some(children.keys().cloned().collect()),
            Node::File(_) => None,
        }
    }

    pub fn is_writable(&self, path: &str) -> bool {
        self.0.borrow().is_writable(path)
    }

    /// Finds a file to write to, or creates it in a folder that exists.
    pub fn create(&self, path: &str) -> Result<Content> {
        let mut tree = self.0.borrow_mut();
        match tree.node(path) {
            Some(Node::Folder(_)) => return Err(IS_A_FOLDER),
            Some(Node::File(content)) => return tree.check(path).map(|()| Rc::clone(content)),
            None => {}
        }
        let (folder, name) = split(path);
        let writable = tree.check(path);
        let children = tree.children(folder)?;
        writable?;
        let content = Content::default();
        content.touch();
        children.insert(name.to_string(), Node::File(Rc::clone(&content)));
        Ok(content)
    }

    /// Creates one folder in a folder that exists.
    pub fn create_folder(&self, path: &str) -> Result<()> {
        let mut tree = self.0.borrow_mut();
        if tree.node(path).is_some() {
            return Err(EXISTS);
        }
        let (folder, name) = split(path);
        let writable = tree.check(path);
        let children = tree.children(folder)?;
        writable?;
        children.insert(name.to_string(), Node::Folder(BTreeMap::new()));
        Ok(())
    }

    pub fn remove_file(&self, path: &str) -> Result<()> {
        let mut tree = self.0.borrow_mut();
        match tree.node(path) {
            None => return Err(NOT_FOUND),
            Some(Node::Folder(_)) => return Err(IS_A_FOLDER),
            Some(Node::File(_)) => tree.can_remove(path)?,
        }
        let (folder, name) = split(path);
        tree.children(folder)?.remove(name);
        Ok(())
    }

    pub fn remove_folder(&self, path: &str) -> Result<()> {
        let mut tree = self.0.borrow_mut();
        match tree.node(path) {
            None => return Err(NOT_FOUND),
            Some(Node::File(_)) => return Err(NOT_A_FOLDER),
            Some(Node::Folder(children)) => {
                let empty = children.is_empty();
                tree.can_remove(path)?;
                if !empty {
                    return Err(NOT_EMPTY);
                }
            }
        }
        let (folder, name) = split(path);
        tree.children(folder)?.remove(name);
        Ok(())
    }

    /// Gives a file or a folder another place. It replaces a file there, or a
    /// folder with nothing in it.
    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        let mut tree = self.0.borrow_mut();
        let is_folder = matches!(tree.node(from).ok_or(NOT_FOUND)?, Node::Folder(_));
        let below = |path: &str, folder: &str| {
            path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        // What is in there may have other rights than the folder.
        if tree.mounts.keys().any(|mount| below(mount, from)) {
            return Err(BUSY);
        }
        tree.can_remove(from)?;
        tree.can_remove(to)?;
        if from == to {
            return Ok(());
        }
        if below(to, from) {
            return Err(BUSY);
        }
        match tree.node(to) {
            Some(Node::File(_)) if is_folder => return Err(NOT_A_FOLDER),
            Some(Node::Folder(_)) if !is_folder => return Err(IS_A_FOLDER),
            Some(Node::Folder(children)) if !children.is_empty() => return Err(NOT_EMPTY),
            _ => {}
        }
        // Before anything is taken away, since this may fail.
        tree.children(split(to).0)?;
        let node = tree.children(split(from).0)?.remove(split(from).1).ok_or(NOT_FOUND)?;
        if let Node::File(content) = &node {
            content.touch();
        }
        tree.children(split(to).0)?.insert(split(to).1.to_string(), node);
        Ok(())
    }

    /// Puts files with relative paths into the folder at `path`, which is
    /// created if needed. It must be empty.
    pub fn mount(
        &self,
        path: &str,
        files: impl IntoIterator<Item = (String, Vec<u8>)>,
        writable: bool,
    ) -> Result<()> {
        let mut tree = self.0.borrow_mut();
        if !tree.make_all(path)?.is_empty() {
            return Err(NOT_EMPTY);
        }
        for (name, bytes) in files {
            let place = format!("{path}/{name}");
            let (folder, name) = split(&place);
            let content = Content::new(FileData { bytes: RefCell::new(bytes), changed: Cell::default() });
            content.touch();
            tree.make_all(folder)?.insert(name.to_string(), Node::File(content));
        }
        tree.mounts.insert(path.to_string(), writable);
        Ok(())
    }

    /// Changes whether what is in an existing folder can be changed.
    pub fn set_writable(&self, path: &str, writable: bool) -> Result<()> {
        let mut tree = self.0.borrow_mut();
        tree.make_all(path)?;
        tree.mounts.insert(path.to_string(), writable);
        Ok(())
    }

    /// Creates a folder and the ones above it, also where a cell cannot.
    pub fn make_folders(&self, path: &str) -> Result<()> {
        self.0.borrow_mut().make_all(path).map(|_| ())
    }

    /// Gives a file new contents, also where a cell cannot. Those who have it
    /// open see them too.
    pub fn put(&self, path: &str, bytes: Vec<u8>) -> Result<Content> {
        let mut tree = self.0.borrow_mut();
        let (folder, name) = split(path);
        let node = tree.make_all(folder)?.entry(name.to_string());
        let Node::File(content) = node.or_insert_with(|| Node::File(Content::default())) else {
            return Err(IS_A_FOLDER);
        };
        *content.bytes.borrow_mut() = bytes;
        content.touch();
        Ok(Rc::clone(content))
    }

    /// Removes a file or a folder with all that is in it, also where a cell
    /// cannot.
    pub fn remove_all(&self, path: &str) -> Result<()> {
        let (folder, name) = split(path);
        self.0.borrow_mut().children(folder)?.remove(name).map(|_| ()).ok_or(NOT_FOUND)
    }

    /// The folders below a folder that have nothing in them, with their paths
    /// from there.
    pub fn empty_below(&self, path: &str) -> Vec<String> {
        let tree = self.0.borrow();
        let mut empty = Vec::new();
        let mut folders: Vec<(String, &Node)> =
            tree.node(path).map(|node| (String::new(), node)).into_iter().collect();
        while let Some((prefix, node)) = folders.pop() {
            let Node::Folder(children) = node else { continue };
            for (name, child) in children {
                match child {
                    Node::Folder(inside) if inside.is_empty() => empty.push(format!("{prefix}{name}")),
                    Node::Folder(_) => folders.push((format!("{prefix}{name}/"), child)),
                    Node::File(_) => {}
                }
            }
        }
        empty
    }

    /// All files below a folder, with their paths from there.
    pub fn below(&self, path: &str) -> Vec<(String, Content)> {
        let tree = self.0.borrow();
        let mut files = Vec::new();
        let mut folders: Vec<(String, &Node)> =
            tree.node(path).map(|node| (String::new(), node)).into_iter().collect();
        while let Some((prefix, node)) = folders.pop() {
            let Node::Folder(children) = node else { continue };
            for (name, child) in children {
                match child {
                    Node::File(content) => files.push((format!("{prefix}{name}"), Rc::clone(content))),
                    Node::Folder(_) => folders.push((format!("{prefix}{name}/"), child)),
                }
            }
        }
        files
    }
}
