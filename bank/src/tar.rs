//! The outer archive of a release: three files in a fixed order.

use crate::{Invalid, Result, invalid};

const BLOCK: usize = 512;

/// Reads the files called `names`, which must be all there is.
pub fn read<'a, const N: usize>(
    archive: &'a [u8],
    names: [&str; N],
    limits: [usize; N],
) -> Result<[&'a [u8]; N]> {
    let mut entries = [&archive[..0]; N];
    let mut rest = archive;
    for ((entry, name), limit) in entries.iter_mut().zip(names).zip(limits) {
        let mut extended = (None, None);
        *entry = loop {
            let missing = || Invalid(format!("the archive ends before {name}"));
            let (header, after) = rest.split_at_checked(BLOCK).ok_or_else(missing)?;
            check(header).ok_or_else(|| Invalid(format!("the archive is damaged before {name}")))?;
            let size = extended.1.map_or_else(|| number(&header[124..136]), Some);
            let size = size.ok_or_else(|| Invalid(format!("{name} has no size")))?;
            let data = after.get(..size).ok_or_else(|| Invalid(format!("{name} is cut short")))?;
            rest = after
                .get(size.next_multiple_of(BLOCK)..)
                .ok_or_else(|| Invalid(format!("{name} is cut short")))?;
            // A POSIX archive may give the name and the size in an entry before.
            if header[156] == b'x' && extended == (None, None) && size <= 1 << 16 {
                extended = attributes(data).ok_or_else(|| Invalid("the archive is damaged".to_string()))?;
                continue;
            }
            let found = extended.0.unwrap_or_else(|| full_name(header));
            if found != name || !matches!(header[156], b'0' | 0) {
                return invalid(format!("expected {name} in the archive, found {found:?}"));
            }
            if size > limit {
                return invalid(format!("{name} is larger than {limit} bytes"));
            }
            break data;
        };
    }
    match rest.get(..BLOCK) {
        Some(end) if end.iter().all(|&byte| byte == 0) => Ok(entries),
        None if rest.is_empty() => Ok(entries),
        _ => invalid("the archive holds more than a release, or is cut short"),
    }
}

/// Compares the checksum of a header, which counts itself as spaces.
fn check(header: &[u8]) -> Option<()> {
    let sum: usize = header.iter().map(|&byte| usize::from(byte)).sum();
    let own: usize = header[148..156].iter().map(|&byte| usize::from(byte)).sum();
    (number(&header[148..156])? == sum - own + 8 * 32).then_some(())
}

fn number(field: &[u8]) -> Option<usize> {
    let text = std::str::from_utf8(field).ok()?;
    usize::from_str_radix(text.trim_matches(['\0', ' ']), 8).ok()
}

fn text(field: &[u8]) -> String {
    let end = field.iter().position(|&byte| byte == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn full_name(header: &[u8]) -> String {
    let prefix = if &header[257..263] == b"ustar\0" { text(&header[345..500]) } else { String::new() };
    let name = text(&header[..100]);
    if prefix.is_empty() { name } else { format!("{prefix}/{name}") }
}

/// The path and the size from lines such as `16 path=some/name`.
fn attributes(data: &[u8]) -> Option<(Option<String>, Option<usize>)> {
    let mut rest = std::str::from_utf8(data).ok()?;
    let mut found = (None, None);
    while !rest.is_empty() {
        let (length, _) = rest.split_once(' ')?;
        let line = rest.get(..length.parse().ok()?)?;
        let (key, value) = line.get(length.len() + 1..)?.strip_suffix('\n')?.split_once('=')?;
        match key {
            "path" => found.0 = Some(value.to_string()),
            "size" => found.1 = Some(value.parse().ok()?),
            _ => {}
        }
        rest = &rest[line.len()..];
    }
    Some(found)
}

pub fn write(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = Vec::new();
    for (name, data) in entries {
        let mut header = [0; BLOCK];
        header[..name.len()].copy_from_slice(name.as_bytes());
        let mut put = |at: usize, text: &str| header[at..at + text.len()].copy_from_slice(text.as_bytes());
        put(100, "0000644");
        put(108, "0000000");
        put(116, "0000000");
        put(124, &format!("{:011o}", data.len()));
        put(136, "00000000000");
        put(148, "        ");
        put(156, "0");
        put(257, "ustar\x0000");
        let sum: usize = header.iter().map(|&byte| usize::from(byte)).sum();
        header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        archive.extend_from_slice(&header);
        archive.extend_from_slice(data);
        archive.resize(archive.len().next_multiple_of(BLOCK), 0);
    }
    archive.resize(archive.len() + 2 * BLOCK, 0);
    archive
}
