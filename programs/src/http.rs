//! Requests to the world outside. Only cellsh has these functions, and it
//! decides what is sent. Elsewhere everything is stopped.

use std::fmt;
use std::fs::File;

/// Why there is no answer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Failure {
    Stopped,
    Silent,
    Unclear,
    Broken,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Failure::Stopped => "this is not allowed from here",
            Failure::Silent => "no answer",
            Failure::Unclear => "this is not a clear request",
            Failure::Broken => "the request could not be made",
        })
    }
}

pub struct Answer {
    pub status: u16,
    /// Names in small letters.
    pub headers: Vec<(String, String)>,
    /// Reads like a file while it comes.
    pub body: File,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
    }
}

#[cfg(target_arch = "wasm32")]
mod cell {
    #[link(wasm_import_module = "cellsh")]
    unsafe extern "C" {
        pub fn http_send(
            head: *const u8,
            head_length: usize,
            body: *const u8,
            body_length: usize,
            number: *mut u32,
        ) -> i32;
        pub fn http_head(number: u32, at: *mut u8, size: usize, length: *mut u32) -> i32;
    }
}

/// Sends a request and waits for the start of the answer.
#[cfg(target_arch = "wasm32")]
pub fn send(method: &str, url: &str, headers: &[(String, String)], body: &[u8]) -> Result<Answer, Failure> {
    use std::os::fd::FromRawFd;

    let mut head = format!("{method} {url}");
    for (name, value) in headers {
        // Otherwise one header could be two.
        if name.contains('\n') || value.contains('\n') {
            return Err(Failure::Unclear);
        }
        head.push_str(&format!("\n{name}: {value}"));
    }
    let mut number = 0;
    // SAFETY: the function reads the two texts and writes one number.
    let error = unsafe { cell::http_send(head.as_ptr(), head.len(), body.as_ptr(), body.len(), &mut number) };
    match error {
        0 => {}
        1 => return Err(Failure::Stopped),
        2 => return Err(Failure::Silent),
        3 => return Err(Failure::Unclear),
        _ => return Err(Failure::Broken),
    }
    // SAFETY: the number was opened just now, and nothing else has it.
    let body = unsafe { File::from_raw_fd(number as i32) };
    let mut text = vec![0; 4096];
    loop {
        let mut length = 0;
        // SAFETY: the function writes no more than there is room for.
        let error = unsafe { cell::http_head(number, text.as_mut_ptr(), text.len(), &mut length) };
        if error != 0 {
            return Err(Failure::Broken);
        }
        let fits = length as usize <= text.len();
        text.resize(length as usize, 0);
        if fits {
            break;
        }
    }
    let text = String::from_utf8_lossy(&text);
    let mut lines = text.lines();
    let status = lines.next().and_then(|line| line.parse().ok()).ok_or(Failure::Broken)?;
    let headers = lines.filter_map(|line| line.split_once(": "));
    let headers = headers.map(|(name, value)| (name.to_string(), value.to_string())).collect();
    Ok(Answer { status, headers, body })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn send(_: &str, _: &str, _: &[(String, String)], _: &[u8]) -> Result<Answer, Failure> {
    Err(Failure::Stopped)
}

/// The address that a link on a page stands for. The part after `#` is not
/// for the server and is left out.
pub fn follow(page: &str, link: &str) -> String {
    let link = link.split('#').next().unwrap_or_default().replace(' ', "%20");
    let (scheme, rest) = page.split_once("://").unwrap_or(("https", page));
    let is_scheme = |text: &str| {
        text.starts_with(|c: char| c.is_ascii_alphabetic())
            && text.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    };
    if link.split_once(':').is_some_and(|(before, _)| is_scheme(before)) {
        return link;
    }
    if let Some(link) = link.strip_prefix("//") {
        return format!("{scheme}://{link}");
    }
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, place) = rest.split_at(end);
    let place = place.split('?').next().unwrap_or_default();
    let (path, query) =
        link.split_once('?').map_or((link.as_str(), None), |(path, query)| (path, Some(query)));
    let path = if path.is_empty() {
        place.to_string()
    } else if path.starts_with('/') {
        path.to_string()
    } else {
        format!("{}/{path}", place.rsplit_once('/').map_or("", |(folder, _)| folder))
    };
    // `.` and `..` mean the folder and the one above it.
    let mut parts: Vec<&str> = Vec::new();
    let mut given = path.trim_start_matches('/').split('/').peekable();
    while let Some(part) = given.next() {
        let is_last = given.peek().is_none();
        match part {
            ".." | "." => {
                if part == ".." {
                    parts.pop();
                }
                if is_last {
                    parts.push("");
                }
            }
            part => parts.push(part),
        }
    }
    let query = query.map_or(String::new(), |query| format!("?{query}"));
    format!("{scheme}://{host}/{}{query}", parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_followed() {
        let page = "https://a.se/x/y?q=1";
        for (link, address) in [
            ("https://b.se/z", "https://b.se/z"),
            ("//b.se/z", "https://b.se/z"),
            ("/z", "https://a.se/z"),
            ("z", "https://a.se/x/z"),
            ("z/?a=b/../c", "https://a.se/x/z/?a=b/../c"),
            ("../z", "https://a.se/z"),
            ("../../../z/.", "https://a.se/z/"),
            ("..", "https://a.se/"),
            ("?q=2", "https://a.se/x/y?q=2"),
            ("a b#part", "https://a.se/x/a%20b"),
            ("ftp://b.se/", "ftp://b.se/"),
        ] {
            assert_eq!(follow(page, link), address, "{link}");
        }
        assert_eq!(follow("https://a.se", "z"), "https://a.se/z");
    }
}
