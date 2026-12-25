//! The rules for the files in a bank: the Open Knowledge Bank profile
//! (`OKB-SPEC.md`) and the Open Knowledge Format it builds on.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_yaml_ng::{Mapping, Value};
use sha2::{Digest, Sha256};

use crate::{Files, Invalid, Result, hex, invalid};

pub const REGISTRY: &str = "bank.yaml";

const TYPES: [&str; 8] =
    ["reference", "source", "memory", "workspace", "investigation", "app", "protocol", "expert"];
const MAX_PART: usize = 1 << 20;

#[derive(Deserialize)]
pub struct Registry {
    pub okb_version: String,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub profile: String,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub information_level: String,
    #[serde(default)]
    pub license: String,
}

/// What a bank says about itself, and the version of OKF it uses.
pub fn open(files: &Files) -> Result<(Registry, String)> {
    let Some(registry) = files.get(REGISTRY) else { return invalid("there is no bank.yaml") };
    let registry: Registry =
        serde_yaml_ng::from_slice(registry).map_err(|error| Invalid(format!("bank.yaml: {error}")))?;
    if !registry.okb_version.starts_with("0.") {
        return invalid(format!("bank.yaml: OKB version {:?} is not supported", registry.okb_version));
    }
    if registry.id.is_empty() || registry.name.is_empty() {
        return invalid("bank.yaml: a bank needs an id and a name");
    }
    let Some(index) = files.get("index.md") else { return invalid("there is no index.md") };
    let (front, _) = front_matter(text("index.md", index)?)
        .map_err(|error| Invalid(format!("index.md: {error}")))?
        .ok_or_else(|| Invalid("index.md: okf_version is missing".to_string()))?;
    match front.get("okf_version").and_then(Value::as_str) {
        Some(version) => Ok((registry, version.to_string())),
        None => invalid("index.md: okf_version is missing"),
    }
}

/// `bank.yaml` with another version. Everything else stays as it was written.
pub fn with_version(registry: &[u8], version: &str) -> Result<Vec<u8>> {
    let before = text(REGISTRY, registry)?;
    let line = format!("version: '{version}'\n");
    let mut after = String::new();
    let mut found = false;
    for old in before.split_inclusive('\n') {
        if old.starts_with("version:") && !found {
            after.push_str(&line);
            found = true;
        } else {
            after.push_str(old);
        }
    }
    if !found {
        if !after.ends_with('\n') {
            after.push('\n');
        }
        after.push_str(&line);
    }
    let read = |text: &str| -> Result<Mapping> {
        let mut values: Mapping =
            serde_yaml_ng::from_str(text).map_err(|error| Invalid(format!("bank.yaml: {error}")))?;
        values.remove("version");
        Ok(values)
    };
    if read(before)? != read(&after)? {
        return invalid("bank.yaml: write the version on one line, as in `version: 1.0.0`");
    }
    Ok(after.into_bytes())
}

fn text<'a>(path: &str, data: &'a [u8]) -> Result<&'a str> {
    std::str::from_utf8(data).map_err(|_| Invalid(format!("{path}: not UTF-8")))
}

/// Splits a document into its front matter and its body.
fn front_matter(text: &str) -> std::result::Result<Option<(Mapping, &str)>, String> {
    let mut lines = text.split_inclusive('\n');
    if lines.next().is_none_or(|line| line.trim_end() != "---") {
        return Ok(None);
    }
    let start = text.find('\n').map_or(text.len(), |at| at + 1);
    let mut end = start;
    for line in lines {
        if line.trim_end() == "---" {
            let front = match serde_yaml_ng::from_str(&text[start..end]) {
                Ok(Value::Mapping(front)) => front,
                Ok(Value::Null) => Mapping::new(),
                Ok(_) => return Err("the front matter is not a list of keys".to_string()),
                Err(error) => return Err(error.to_string()),
            };
            return Ok(Some((front, &text[end + line.len()..])));
        }
        end += line.len();
    }
    Err("the front matter does not end".to_string())
}

/// The lines of a document that are not code.
fn prose(body: &str) -> impl Iterator<Item = &str> {
    let mut fence: Option<(char, usize)> = None;
    body.lines().filter(move |line| {
        let start = line.trim_start();
        let mark = start.chars().next().filter(|&c| c == '`' || c == '~');
        let length = mark.map_or(0, |mark| start.chars().take_while(|&c| c == mark).count());
        match (fence, mark) {
            (None, Some(mark)) if length >= 3 => fence = Some((mark, length)),
            (None, _) => return true,
            (Some((open, least)), Some(mark))
                if open == mark && length >= least && start[length..].trim().is_empty() =>
            {
                fence = None;
            }
            _ => {}
        }
        false
    })
}

/// Checks a bank against all rules (OKB 9, OKF 11).
pub fn check(files: &Files) -> Result<()> {
    let (registry, _) = open(files)?;
    if !registry.kind.is_empty() && !TYPES.contains(&registry.kind.as_str()) {
        return invalid(format!("bank.yaml: there is no bank type {:?}", registry.kind));
    }
    let mut documents = BTreeMap::new();
    for (path, data) in files {
        let name = path.rsplit('/').next().unwrap_or(path);
        if !name.ends_with(".md") {
            continue;
        }
        let text = text(path, data)?;
        let parsed = front_matter(text).map_err(|error| Invalid(format!("{path}: {error}")))?;
        let result = match name {
            "index.md" => check_index(path, parsed, text),
            "log.md" => check_log(text),
            _ => match parsed {
                Some((front, body)) if filled(&front, "type") => {
                    documents.insert(path.as_str(), (front, body));
                    Ok(())
                }
                _ => Err("a document starts with front matter that has a `type`".to_string()),
            },
        };
        result.map_err(|error| Invalid(format!("{path}: {error}")))?;
    }

    let sources: BTreeSet<&str> = files
        .keys()
        .filter_map(|path| path.strip_prefix("sources/")?.split_once('/'))
        .map(|(name, _)| name)
        .collect();
    for source in sources {
        Source::check(files, &documents, source)?;
    }
    for (path, (front, _)) in &documents {
        let layer = layer(path);
        if layer > 0 && !filled(front, "okb_kind") {
            return invalid(format!("{path}: okb_kind is missing"));
        }
        for (list, key) in
            [("sources", "resource"), ("okb_derived_from", "item"), ("okb_relations", "target")]
        {
            for item in items(front.get(list)) {
                let target = item.get(key).and_then(Value::as_str).unwrap_or_default();
                if target.starts_with('/') && self::layer(&target[1..]) > layer {
                    return invalid(format!("{path}: {list} points to {target}, in a higher layer"));
                }
            }
        }
    }
    if let Some(image) = files.get("artwork.png")
        && (image.len() > 1 << 20 || !image.starts_with(b"\x89PNG\r\n\x1a\n"))
    {
        return invalid("artwork.png: not a PNG image of at most 1 MiB");
    }
    Ok(())
}

/// 0 for sources, 1 for knowledge and 2 for domains.
fn layer(path: &str) -> usize {
    ["knowledge/", "domain/"].iter().position(|start| path.starts_with(start)).map_or(0, |at| at + 1)
}

fn filled(front: &Mapping, key: &str) -> bool {
    front.get(key).and_then(Value::as_str).is_some_and(|text| !text.trim().is_empty())
}

fn items(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_sequence).map_or(&[], Vec::as_slice)
}

type Checked = std::result::Result<(), String>;

fn check_index(path: &str, parsed: Option<(Mapping, &str)>, text: &str) -> Checked {
    let body = match parsed {
        None => text,
        Some((front, body)) if path == "index.md" && front.keys().all(|key| key == "okf_version") => body,
        Some(_) => {
            return Err("an index has no front matter, but `okf_version` in the first folder".to_string());
        }
    };
    for line in prose(body) {
        let entry = line.strip_prefix("* ").or_else(|| line.strip_prefix("- "));
        if entry.is_some_and(|entry| !entry.trim_start().starts_with('[') || !entry.contains("](")) {
            return Err(format!("the entry {line:?} is not a link"));
        }
    }
    Ok(())
}

fn check_log(text: &str) -> Checked {
    for line in prose(text) {
        let Some(date) = line.strip_prefix("## ") else { continue };
        let digits: Vec<&str> = date.trim().split('-').collect();
        let numbers: Vec<u32> = digits.iter().filter_map(|part| part.parse().ok()).collect();
        let lengths: Vec<usize> = digits.iter().map(|part| part.len()).collect();
        if lengths != [4, 2, 2]
            || numbers.len() != 3
            || !(1..=12).contains(&numbers[1])
            || !(1..=31).contains(&numbers[2])
        {
            return Err(format!("the heading {:?} is not a date such as 2026-05-22", date.trim()));
        }
    }
    Ok(())
}

/// One folder below `sources/`.
struct Source<'a> {
    files: &'a Files,
    folder: String,
    is_image: bool,
    /// The names of the sheets, if they are stored.
    sheets: BTreeSet<&'a str>,
}

impl<'a> Source<'a> {
    fn check(files: &'a Files, documents: &'a BTreeMap<&str, (Mapping, &str)>, name: &str) -> Result<()> {
        let folder = format!("sources/{name}/");
        let record = format!("{folder}source.md");
        let Some((front, _)) = documents.get(record.as_str()) else {
            return invalid(format!("{record} is missing"));
        };
        let kind = front.get("okb_source_kind").and_then(Value::as_str).unwrap_or_default();
        if front.get("type").and_then(Value::as_str) != Some("Source") || kind.is_empty() {
            return invalid(format!("{record}: needs `type: Source` and an okb_source_kind"));
        }
        let mut source = Source { files, folder, is_image: kind == "image", sheets: BTreeSet::new() };
        source.check_record(front, kind).map_err(|error| Invalid(format!("{record}: {error}")))?;

        for (path, data) in
            files.range(source.folder.clone()..).take_while(|(path, _)| path.starts_with(&source.folder))
        {
            let inside = &path[source.folder.len()..];
            let result = if let Some(name) = inside.strip_prefix("data/") {
                check_table(name, data)
            } else if let Some(name) = inside.strip_prefix("statistics/") {
                source.check_statistics(name, data)
            } else {
                match documents.get(path.as_str()) {
                    Some((front, body)) if inside != "source.md" => source.check_part(inside, front, body),
                    _ => Ok(()),
                }
            };
            result.map_err(|error| Invalid(format!("{path}: {error}")))?;
        }
        Ok(())
    }

    fn check_record(&mut self, front: &'a Mapping, kind: &str) -> Checked {
        match front.get("okb_file") {
            Some(file) => self.check_file("", file)?,
            None if kind == "authored" => {}
            None => return Err("okb_file is missing".to_string()),
        }
        if let Some(rendering) = front.get("okb_rendering") {
            self.check_file("", rendering)?;
        }
        for sheet in items(front.get("okb_sheets")) {
            self.check_file("sheets/", sheet)?;
            let name = sheet.get("sheet").and_then(Value::as_str).unwrap_or_default();
            if name.is_empty() || !self.sheets.insert(name) {
                return Err(format!("the sheet name {name:?} is empty or used twice"));
            }
        }
        Ok(())
    }

    fn check_file(&self, below: &str, file: &Value) -> Checked {
        let name = file.get("name").and_then(Value::as_str).unwrap_or_default();
        let data = self.files.get(&format!("{}{below}{name}", self.folder)).filter(|_| !name.contains('/'));
        let Some(data) = data else { return Err(format!("the file {below}{name} is missing")) };
        let sum = file.get("sha256").and_then(Value::as_str).unwrap_or_default();
        if sum != hex(&Sha256::digest(&**data)) {
            return Err(format!("{below}{name} has changed: its sha256 is another one"));
        }
        match file.get("size") {
            Some(size) if size.as_u64() != Some(data.len() as u64) => {
                Err(format!("{below}{name} has changed: its size is another one"))
            }
            _ => Ok(()),
        }
    }

    fn check_part(&self, inside: &str, front: &Mapping, body: &str) -> Checked {
        let kind = front.get("type").and_then(Value::as_str);
        if inside.contains('/') || !matches!(kind, Some("Source Document" | "Evidence Transcript")) {
            return Err("only parts may lie here, with the type `Source Document`".to_string());
        }
        if body.len() > MAX_PART {
            return Err("a part can hold 1 MiB of text".to_string());
        }
        let mut anchors = BTreeSet::new();
        for line in prose(body) {
            let heading = line.trim_start_matches('#').len() < line.len();
            let section =
                line.trim_end().strip_suffix('}').and_then(|line| line.rsplit_once("{#")).filter(|_| heading);
            let marks = line.split("<a id=\"").skip(1).filter_map(|rest| rest.split_once('"'));
            for anchor in section.map(|(_, anchor)| anchor).into_iter().chain(marks.map(|(anchor, _)| anchor))
            {
                if !anchors.insert(anchor) {
                    return Err(format!("the anchor {anchor} is there twice"));
                }
            }
        }
        if let Some(figures) = front.get("okb_figures").and_then(Value::as_mapping) {
            for (anchor, figure) in figures {
                let anchor = anchor.as_str().unwrap_or_default();
                if !anchors.contains(anchor) {
                    return Err(format!("the figure {anchor:?} is not in the text"));
                }
                self.check_figure(figure).map_err(|error| format!("the figure {anchor}: {error}"))?;
            }
        }
        self.check_positions(items(front.get("okb_text_map")), body.chars().count() as u64)
    }

    fn check_figure(&self, figure: &Value) -> Checked {
        let image = figure.get("image").and_then(Value::as_str).unwrap_or_default();
        let known =
            image.starts_with("figures/") && self.files.contains_key(&format!("{}{image}", self.folder));
        if !image.is_empty() && !known || image.is_empty() && !self.is_image {
            return Err(format!("the image {image:?} is missing"));
        }
        let Some(region) = figure.get("region") else { return Ok(()) };
        let corners =
            region.as_sequence().filter(|corners| corners.len() == 4 && corners.iter().all(Value::is_number));
        let space = figure.get("region_space").and_then(Value::as_str).unwrap_or_default();
        if corners.is_none() || space.is_empty() {
            return Err("a region has four coordinates and a region_space".to_string());
        }
        if !self.is_image && figure.get("page").and_then(Value::as_u64).unwrap_or(0) == 0 {
            return Err("a region needs a page".to_string());
        }
        Ok(())
    }

    fn check_positions(&self, map: &[Value], length: u64) -> Checked {
        let mut last = 0;
        for entry in map {
            let at = |key| entry.get(key).and_then(Value::as_u64);
            let (Some(start), Some(end)) = (at("start"), at("end")) else {
                return Err("an entry of okb_text_map has no start or end".to_string());
            };
            if start < last || end <= start || end > length {
                return Err(format!(
                    "okb_text_map: {start} to {end} overlaps, is out of order or is outside the text, which has \
                     {length} characters"
                ));
            }
            last = end;
            let kinds =
                ["page", "sheet", "time", "line"].iter().filter(|key| entry.get(**key).is_some()).count();
            if kinds != 1 {
                return Err(format!("okb_text_map: {start} to {end} needs one position"));
            }
            if let Some(sheet) = entry.get("sheet").and_then(Value::as_str)
                && !self.sheets.is_empty()
                && !self.sheets.contains(sheet)
            {
                return Err(format!("okb_text_map: there is no sheet {sheet:?}"));
            }
        }
        Ok(())
    }

    fn check_statistics(&self, name: &str, data: &[u8]) -> Checked {
        let value: serde_json::Value = serde_json::from_slice(data).map_err(|error| error.to_string())?;
        if value.get("method").and_then(|method| method.as_str()).is_none_or(str::is_empty) {
            return Err("the statistics have no method".to_string());
        }
        if self.files.contains_key(&format!("{}data/{name}", self.folder)) {
            Ok(())
        } else {
            Err(format!("there is no table data/{name}"))
        }
    }
}

fn check_table(name: &str, data: &[u8]) -> Checked {
    #[derive(Deserialize)]
    struct Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    }
    if !name.ends_with(".json") || name.contains('/') {
        return Err("a table is a .json file".to_string());
    }
    let table: Table = serde_json::from_slice(data).map_err(|error| error.to_string())?;
    match table.rows.iter().position(|row| row.len() != table.columns.len()) {
        Some(row) => Err(format!("row {} does not have {} cells", row + 1, table.columns.len())),
        None => Ok(()),
    }
}
