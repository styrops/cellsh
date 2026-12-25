//! Git objects, packs and bundles, for repositories with SHA-1 names.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Write};
use std::rc::Rc;

use flate2::Compression;
use flate2::bufread::ZlibDecoder;
use flate2::write::ZlibEncoder;
use sha1::{Digest, Sha1};

use crate::{Files, Result, from_hex, hex, invalid};

pub type Id = [u8; 20];

/// The most that the objects of one bank may hold together when unpacked.
/// Without it a small file could fill the memory.
pub const MAX_UNPACKED: usize = 1 << 30;

/// The most files and folders in one bank.
pub const MAX_FILES: usize = 200_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Commit = 1,
    Tree = 2,
    Blob = 3,
    Tag = 4,
}

const KINDS: [(Kind, &str); 4] =
    [(Kind::Commit, "commit"), (Kind::Tree, "tree"), (Kind::Blob, "blob"), (Kind::Tag, "tag")];

impl Kind {
    fn name(self) -> &'static str {
        KINDS[self as usize - 1].1
    }
}

pub fn id_from_hex(text: &str) -> Option<Id> {
    let lowercase = !text.bytes().any(|byte| byte.is_ascii_uppercase());
    from_hex(text).filter(|_| lowercase)?.try_into().ok()
}

/// A set of git objects in memory.
#[derive(Default)]
pub struct Objects {
    objects: HashMap<Id, (Kind, Rc<Vec<u8>>)>,
    unpacked: usize,
}

impl Objects {
    pub fn insert(&mut self, kind: Kind, data: Rc<Vec<u8>>) -> Id {
        let mut hash = Sha1::new();
        hash.update(format!("{} {}\0", kind.name(), data.len()));
        hash.update(&*data);
        let id = hash.finalize().into();
        self.objects.insert(id, (kind, data));
        id
    }

    pub fn contains(&self, id: &Id) -> bool {
        self.objects.contains_key(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Id, Kind, &Rc<Vec<u8>>)> {
        self.objects.iter().map(|(id, (kind, data))| (id, *kind, data))
    }

    fn get(&self, id: &Id, kind: Kind) -> Result<&Rc<Vec<u8>>> {
        match self.objects.get(id) {
            Some((found, data)) if *found == kind => Ok(data),
            _ => invalid(format!("the {} {} is missing", kind.name(), hex(id))),
        }
    }

    fn count(&mut self, bytes: usize) -> Result<()> {
        self.unpacked += bytes;
        if self.unpacked > MAX_UNPACKED {
            return invalid(format!("holds more than {} MiB when unpacked", MAX_UNPACKED >> 20));
        }
        Ok(())
    }

    /// Unpacks what `data` starts with. Returns it and the bytes it took.
    fn inflate(&mut self, data: &[u8], size: usize) -> Result<(Vec<u8>, usize)> {
        self.count(size)?;
        let mut decoder = ZlibDecoder::new(data);
        let mut bytes = Vec::new();
        // One byte more shows that the data ends, and lets its checksum be read.
        match (&mut decoder).take(size as u64 + 1).read_to_end(&mut bytes) {
            Ok(length) if length == size => Ok((bytes, decoder.total_in() as usize)),
            _ => invalid("an object is damaged"),
        }
    }

    /// Reads a loose object, as git stores it in a file of its own.
    pub fn add_loose(&mut self, id: &Id, file: &[u8]) -> Result<()> {
        let mut start = Vec::new();
        // An error here is an error again below.
        let _ = ZlibDecoder::new(file).take(32).read_to_end(&mut start);
        let end = start.iter().position(|&byte| byte == 0);
        let header = end.and_then(|end| std::str::from_utf8(&start[..end]).ok());
        let parts = header.and_then(|text| text.split_once(' ')).and_then(|(name, size)| {
            let kind = KINDS.iter().find(|(_, known)| *known == name)?.0;
            Some((kind, size.parse::<usize>().ok()?))
        });
        let (Some(end), Some((kind, size))) = (end, parts) else { return invalid("an object is damaged") };
        let (mut data, _) = self.inflate(file, size.saturating_add(end + 1))?;
        data.drain(..=end);
        if self.insert(kind, Rc::new(data)) != *id {
            return invalid(format!("the object {} is damaged", hex(id)));
        }
        Ok(())
    }

    /// Reads all objects of a pack. Every object it builds on must be in it.
    pub fn add_pack(&mut self, pack: &[u8]) -> Result<()> {
        let Some((body, checksum)) = pack.split_last_chunk::<20>() else {
            return invalid("the pack is cut short");
        };
        if Sha1::digest(body).as_slice() != checksum {
            return invalid("the pack is damaged");
        }
        if body.len() < 12 || &body[..4] != b"PACK" || !matches!(body[4..8], [0, 0, 0, 2 | 3]) {
            return invalid("not a git pack");
        }
        let count = u32::from_be_bytes([body[8], body[9], body[10], body[11]]);

        // Objects stored as changes wait here for the object they change.
        let mut waiting: HashMap<Base, Vec<(usize, Vec<u8>)>> = HashMap::new();
        let mut ready: Vec<(usize, Id)> = Vec::new();
        let mut ids: HashMap<usize, Id> = HashMap::new();
        let mut at = 12;
        for _ in 0..count {
            let start = at;
            let mut next = || {
                let byte = body.get(at).copied();
                at += 1;
                byte.map_or_else(|| invalid("the pack is cut short"), Ok)
            };
            let mut byte = next()?;
            let number = byte >> 4 & 7;
            let mut size = usize::from(byte & 15);
            let mut shift = 4;
            while byte & 128 != 0 {
                byte = next()?;
                if shift > 25 {
                    return invalid("an object is too large");
                }
                size |= usize::from(byte & 127) << shift;
                shift += 7;
            }
            let base = match number {
                6 => {
                    byte = next()?;
                    let mut distance = u64::from(byte & 127);
                    while byte & 128 != 0 {
                        byte = next()?;
                        if distance > 1 << 40 {
                            return invalid("the pack is damaged");
                        }
                        distance = (distance + 1) << 7 | u64::from(byte & 127);
                    }
                    match usize::try_from(distance).ok().and_then(|distance| start.checked_sub(distance)) {
                        Some(offset) if distance > 0 => Some(Base::At(offset)),
                        _ => return invalid("the pack is damaged"),
                    }
                }
                7 => {
                    let mut id = [0; 20];
                    for part in &mut id {
                        *part = next()?;
                    }
                    Some(Base::Id(id))
                }
                _ => None,
            };
            let (data, length) = self.inflate(&body[at..], size)?;
            at += length;
            if let Some(base) = base {
                waiting.entry(base).or_default().push((start, data));
                continue;
            }
            let Some((kind, _)) = KINDS.iter().find(|(kind, _)| *kind as u8 == number) else {
                return invalid("the pack holds an object of an unknown kind");
            };
            let id = self.insert(*kind, Rc::new(data));
            ids.insert(start, id);
            ready.push((start, id));
        }
        if at != body.len() {
            return invalid("the pack holds more than its objects");
        }
        // A change may also build on an object that was here before.
        let earlier = waiting.keys().filter_map(|base| match base {
            Base::Id(id) if self.contains(id) => Some((usize::MAX, *id)),
            _ => None,
        });
        ready.extend(earlier.collect::<Vec<_>>());

        while let Some((offset, id)) = ready.pop() {
            for base in [Base::At(offset), Base::Id(id)] {
                for (start, change) in waiting.remove(&base).unwrap_or_default() {
                    let (kind, data) = self.objects[&id].clone();
                    let result = self.apply(&data, &change)?;
                    ready.push((start, self.insert(kind, Rc::new(result))));
                }
            }
        }
        if waiting.is_empty() { Ok(()) } else { invalid("the pack builds on objects that are not in it") }
    }

    /// Applies a git delta to `base`.
    fn apply(&mut self, base: &[u8], change: &[u8]) -> Result<Vec<u8>> {
        let mut bytes = change.iter().copied();
        let damaged = || crate::Invalid("a change in the pack is damaged".to_string());
        let mut size = || {
            let (mut size, mut shift) = (0usize, 0);
            loop {
                let byte = bytes.next().filter(|_| shift <= 28).ok_or_else(damaged)?;
                size |= usize::from(byte & 127) << shift;
                shift += 7;
                if byte & 128 == 0 {
                    return Ok(size);
                }
            }
        };
        let (before, after) = (size()?, size()?);
        if before != base.len() {
            return Err(damaged());
        }
        self.count(after)?;
        let mut result = Vec::new();
        while let Some(order) = bytes.next() {
            if order & 128 != 0 {
                let mut part = |bits: std::ops::Range<u8>| {
                    let mut value = 0usize;
                    for (place, bit) in bits.enumerate() {
                        if order & 1 << bit != 0 {
                            value |= usize::from(bytes.next().ok_or_else(damaged)?) << (8 * place);
                        }
                    }
                    Ok::<_, crate::Invalid>(value)
                };
                let start = part(0..4)?;
                let length = match part(4..7)? {
                    0 => 0x10000,
                    length => length,
                };
                result.extend_from_slice(base.get(start..start + length).ok_or_else(damaged)?);
            } else if order > 0 {
                for _ in 0..order {
                    result.push(bytes.next().ok_or_else(damaged)?);
                }
            } else {
                return Err(damaged());
            }
            if result.len() > after {
                return Err(damaged());
            }
        }
        if result.len() == after { Ok(result) } else { Err(damaged()) }
    }

    pub fn blob(&self, id: &Id) -> Result<Rc<Vec<u8>>> {
        self.get(id, Kind::Blob).cloned()
    }

    pub fn commit(&self, id: &Id) -> Result<Commit> {
        let data = self.get(id, Kind::Commit)?;
        let mut commit = Commit::default();
        for (number, line) in
            data.split(|&byte| byte == b'\n').take_while(|line| !line.is_empty()).enumerate()
        {
            let line = std::str::from_utf8(line).unwrap_or_default();
            let target = line.split_once(' ').and_then(|(name, id)| Some((name, id_from_hex(id)?)));
            match target {
                Some(("tree", id)) if number == 0 => commit.tree = id,
                Some(("parent", id)) => commit.parents.push(id),
                _ if number == 0 => return invalid(format!("the commit {} is damaged", hex(id))),
                _ => {}
            }
        }
        Ok(commit)
    }

    /// The entries of a tree: mode, name and object.
    pub fn tree(&self, id: &Id) -> Result<Vec<(String, String, Id)>> {
        let mut data = self.get(id, Kind::Tree)?.as_slice();
        let mut entries = Vec::new();
        while !data.is_empty() {
            let end = data.iter().position(|&byte| byte == 0);
            let parts = end.and_then(|end| {
                let id = data.get(end + 1..end + 21)?.try_into().ok()?;
                Some((std::str::from_utf8(&data[..end]), id, end + 21))
            });
            let Some((start, id, length)) = parts else { return invalid("a folder of the bank is damaged") };
            let Ok(start) = start else { return invalid("a file name is not UTF-8") };
            let Some((mode, name)) = start.split_once(' ') else {
                return invalid("a folder of the bank is damaged");
            };
            entries.push((mode.to_string(), name.to_string(), id));
            data = &data[length..];
        }
        Ok(entries)
    }

    /// All files below a tree. Refuses everything but ordinary files.
    pub fn files(&self, tree: &Id) -> Result<Files> {
        let mut files = Files::new();
        let mut folders = vec![(String::new(), *tree)];
        let mut entries = 0;
        while let Some((prefix, id)) = folders.pop() {
            let mut names = BTreeSet::new();
            for (mode, name, id) in self.tree(&id)? {
                let path = format!("{prefix}{name}");
                check_name(&name)?;
                entries += 1;
                if entries > MAX_FILES * 2 || files.len() > MAX_FILES {
                    return invalid(format!("holds more than {MAX_FILES} files"));
                }
                match mode.as_str() {
                    "40000" => folders.push((format!("{path}/"), id)),
                    "100644" => {
                        files.insert(path.clone(), Rc::clone(self.get(&id, Kind::Blob)?));
                    }
                    _ => return invalid(format!("{path} is not an ordinary file")),
                }
                if !names.insert(name) {
                    return invalid(format!("{path} is there twice"));
                }
            }
        }
        if files.len() > MAX_FILES {
            return invalid(format!("holds more than {MAX_FILES} files"));
        }
        Ok(files)
    }

    /// Stores files with the folders they are in. Returns the tree.
    pub fn add_files(&mut self, files: &Files) -> Result<Id> {
        let blob =
            |(path, data): (&String, &Rc<Vec<u8>>)| (path.clone(), self.insert(Kind::Blob, Rc::clone(data)));
        let blobs = files.iter().map(blob).collect();
        self.add_tree(&blobs)
    }

    /// Stores the folders for files that are stored already.
    pub fn add_tree(&mut self, blobs: &BTreeMap<String, Id>) -> Result<Id> {
        let blobs: Vec<(&str, Id)> = blobs.iter().map(|(path, id)| (path.as_str(), *id)).collect();
        for (path, _) in &blobs {
            for name in path.split('/') {
                check_name(name)?;
            }
        }
        Ok(self.add_folder(&blobs, 0))
    }

    /// `files` are in the same folder, whose path is `start` bytes long.
    fn add_folder(&mut self, files: &[(&str, Id)], start: usize) -> Id {
        let mut entries = Vec::new();
        let mut rest = files;
        while let Some((path, id)) = rest.first() {
            let Some((folder, _)) = path[start..].split_once('/') else {
                entries.push((path[start..].to_string(), "100644", *id));
                rest = &rest[1..];
                continue;
            };
            let end = start + folder.len() + 1;
            let inside = rest.iter().take_while(|(other, _)| other.starts_with(&path[..end])).count();
            entries.push((format!("{folder}/"), "40000", self.add_folder(&rest[..inside], end)));
            rest = &rest[inside..];
        }
        // Git sorts a folder as if its name ended with a slash.
        entries.sort();
        let mut tree = Vec::new();
        for (name, mode, id) in &entries {
            tree.extend_from_slice(format!("{mode} {}\0", name.trim_end_matches('/')).as_bytes());
            tree.extend_from_slice(id);
        }
        self.insert(Kind::Tree, Rc::new(tree))
    }

    /// Stores a commit made by cellsh at `time`, in seconds since 1970.
    pub fn add_commit(&mut self, tree: &Id, parents: &[Id], time: u64, message: &str) -> Id {
        let mut text = format!("tree {}\n", hex(tree));
        for parent in parents {
            text.push_str(&format!("parent {}\n", hex(parent)));
        }
        for role in ["author", "committer"] {
            text.push_str(&format!("{role} cellsh <cellsh@localhost> {time} +0000\n"));
        }
        text.push_str(&format!("\n{}\n", message.trim_end()));
        self.insert(Kind::Commit, Rc::new(text.into_bytes()))
    }

    /// A git bundle with everything a commit without parents reaches.
    pub fn bundle(&self, commit: &Id, reference: &str) -> Result<Vec<u8>> {
        let mut ids = vec![*commit];
        let mut seen = BTreeSet::from([*commit]);
        let mut trees = vec![self.commit(commit)?.tree];
        while let Some(tree) = trees.pop() {
            if !seen.insert(tree) {
                continue;
            }
            ids.push(tree);
            for (mode, _, id) in self.tree(&tree)? {
                if mode == "40000" {
                    trees.push(id);
                } else if seen.insert(id) {
                    ids.push(id);
                }
            }
        }
        let mut pack = b"PACK\0\0\0\x02".to_vec();
        pack.extend_from_slice(&(ids.len() as u32).to_be_bytes());
        for id in &ids {
            let (kind, data) = &self.objects[id];
            let mut size = data.len() >> 4;
            let mut byte = (*kind as u8) << 4 | (data.len() & 15) as u8;
            while size > 0 {
                pack.push(byte | 128);
                byte = (size & 127) as u8;
                size >>= 7;
            }
            pack.push(byte);
            pack.extend_from_slice(&deflate(data));
        }
        let checksum = Sha1::digest(&pack);
        pack.extend_from_slice(&checksum);
        let mut bundle = format!("{BUNDLE}{} {reference}\n\n", hex(commit)).into_bytes();
        bundle.extend_from_slice(&pack);
        Ok(bundle)
    }
}

#[derive(PartialEq, Eq, Hash)]
enum Base {
    At(usize),
    Id(Id),
}

#[derive(Default)]
pub struct Commit {
    pub tree: Id,
    pub parents: Vec<Id>,
}

const BUNDLE: &str = "# v2 git bundle\n";

/// Reads a bundle that stands on its own: its objects, its commit and the one
/// reference it names.
pub fn read_bundle(bundle: &[u8]) -> Result<(Objects, Id, String)> {
    let end = bundle.windows(2).position(|pair| pair == b"\n\n");
    let header = end.and_then(|end| std::str::from_utf8(&bundle[..end + 1]).ok());
    let (Some(end), Some(header)) = (end, header) else { return invalid("not a git bundle") };
    let Some(lines) = header.strip_prefix(BUNDLE) else { return invalid("not a git bundle of version 2") };
    let named = lines.trim_end().split_once(' ').filter(|(_, reference)| !reference.contains('\n'));
    let Some((commit, reference)) = named.and_then(|(id, name)| Some((id_from_hex(id)?, name))) else {
        return invalid("the git bundle must name one commit and build on nothing else");
    };
    let mut objects = Objects::default();
    objects.add_pack(&bundle[end + 2..])?;
    Ok((objects, commit, reference.to_string()))
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).and_then(|()| encoder.finish()).expect("writing to memory cannot fail")
}

/// An object as git stores it in a file of its own.
pub fn loose(kind: Kind, data: &[u8]) -> Vec<u8> {
    let mut whole = format!("{} {}\0", kind.name(), data.len()).into_bytes();
    whole.extend_from_slice(data);
    deflate(&whole)
}

/// The index of a git folder in which these files are checked out.
pub fn index(blobs: &BTreeMap<String, Id>) -> Vec<u8> {
    let mut index = b"DIRC\0\0\0\x02".to_vec();
    index.extend_from_slice(&(blobs.len() as u32).to_be_bytes());
    for (path, id) in blobs {
        let start = index.len();
        // Without dates and sizes, git looks at the files itself.
        index.extend_from_slice(&[0; 24]);
        index.extend_from_slice(&0o100644u32.to_be_bytes());
        index.extend_from_slice(&[0; 12]);
        index.extend_from_slice(id);
        index.extend_from_slice(&(path.len().min(0xfff) as u16).to_be_bytes());
        index.extend_from_slice(path.as_bytes());
        let length = index.len() - start;
        index.resize(start + (length / 8 + 1) * 8, 0);
    }
    let checksum = Sha1::digest(&index);
    index.extend_from_slice(&checksum);
    index
}

/// Refuses names that mean something else than a file, here or in git.
fn check_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.eq_ignore_ascii_case(".git")
        || name.contains(['/', '\\', '\0'])
    {
        return invalid(format!("{name:?} cannot be a file name here"));
    }
    Ok(())
}
