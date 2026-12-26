//! A request in its only form. What could mean different things to the
//! membrane and to the other side is refused here, before any rule is read,
//! and what is sent is written from this and not from what the program gave.

use std::collections::HashSet;
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};

use crate::json::{Json, shorten};

/// A long conversation with a language model has some of these.
pub const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_HEAD: usize = 64 * 1024;

/// Headers that say how a request is sent. Those are cellsh's own business.
const NOT_FROM_PROGRAMS: [&str; 11] = [
    "accept-encoding",
    "connection",
    "content-encoding",
    "content-length",
    "expect",
    "host",
    "keep-alive",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// The name of a header that can be sent, in small letters.
pub fn header_name(text: &str) -> Result<String, String> {
    let name = text.to_ascii_lowercase();
    if is_token(&name) && !is_reserved(&name) && name != "content-type" {
        Ok(name)
    } else {
        Err(format!("{} cannot be the name of a header here", shorten(text)))
    }
}

pub fn is_reserved(header: &str) -> bool {
    NOT_FROM_PROGRAMS.contains(&header) || header.starts_with("proxy-") || header.starts_with("sec-")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub method: String,
    pub url: Url,
    /// In small letters, each only once.
    pub headers: Vec<(String, String)>,
    /// Empty without a body.
    pub content_type: String,
    pub body: Body,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Http,
    Https,
    /// Another cell. The host is its name, and there is no port.
    Cell,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Url {
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
    /// Decoded. The path `/` is one empty part.
    pub path: Vec<String>,
    pub query: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Empty,
    Json(Json),
    Form(Vec<(String, String)>),
    Plain(String),
}

/// `None` if a `%` is not followed by two digits, or the result is no text.
fn decode(text: &str, plus_is_space: bool) -> Option<String> {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        bytes.push(match byte {
            b'%' => {
                let (digits, after) = rest.split_at_checked(2)?;
                rest = after;
                let digit = |byte: u8| (byte as char).to_digit(16);
                (digit(digits[0])? * 16 + digit(digits[1])?) as u8
            }
            b'+' if plus_is_space => b' ',
            byte => byte,
        });
    }
    String::from_utf8(bytes).ok()
}

fn encode(text: &str, also: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => encoded.push(byte as char),
            byte if also.as_bytes().contains(&byte) => encoded.push(byte as char),
            byte => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// Whether servers agree on what one part of a path means. Some decode twice,
/// some take `\` for `/`.
pub fn is_segment(text: &str) -> bool {
    !matches!(text, "" | "." | "..") && !text.contains(['/', '\\', '%']) && !text.contains(is_control)
}

/// The characters below the space. Tabs and new lines are used in texts.
pub fn is_control(c: char) -> bool {
    c < ' ' || c == '\u{7f}'
}

/// A host in small letters, or as a plain address.
pub fn read_host(text: &str) -> Result<String, String> {
    let wrong = || format!("{} is not a host name", shorten(text));
    if let Some(address) = text.strip_prefix('[').and_then(|text| text.strip_suffix(']')) {
        let address: Ipv6Addr = address.parse().map_err(|_| wrong())?;
        return Ok(format!("[{address}]"));
    }
    let host = text.to_ascii_lowercase();
    let is_label = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    if host.len() > 253 || !host.split('.').all(is_label) {
        return Err(wrong());
    }
    // Some would read `127.1` or `0x7f000001` as an address.
    let last = host.rsplit('.').next().unwrap_or_default();
    if last.starts_with(|c: char| c.is_ascii_digit()) && host.parse::<Ipv4Addr>().is_err() {
        return Err(wrong());
    }
    Ok(host)
}

/// Scheme, host and port, and what comes after them.
pub fn read_start(text: &str) -> Result<(Scheme, &str, u16, &str), String> {
    let (scheme, rest) = if let Some(rest) = text.strip_prefix("https://") {
        (Scheme::Https, rest)
    } else if let Some(rest) = text.strip_prefix("http://") {
        (Scheme::Http, rest)
    } else if let Some(rest) = text.strip_prefix("cell://") {
        (Scheme::Cell, rest)
    } else {
        return Err(format!("{} does not begin with https://, http:// or cell://", shorten(text)));
    };
    let (place, after) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    if place.contains('@') {
        return Err("an address cannot hold a login".to_string());
    }
    if scheme == Scheme::Cell {
        return Ok((scheme, place, 0, after));
    }
    let is_port = |text: &str| !text.contains(']');
    let (host, port) = match place.rsplit_once(':').filter(|(_, port)| is_port(port)) {
        Some((host, port)) => {
            let digits = !port.starts_with('0') && port.bytes().all(|byte| byte.is_ascii_digit());
            let port = port.parse().ok().filter(|_| digits);
            (host, port.ok_or_else(|| format!("{} has no valid port", shorten(place)))?)
        }
        None => (place, if scheme == Scheme::Https { 443 } else { 80 }),
    };
    Ok((scheme, host, port, after))
}

pub fn write_start(scheme: Scheme, host: &str, port: u16) -> String {
    let (scheme, usual) = match scheme {
        Scheme::Https => ("https", 443),
        Scheme::Http => ("http", 80),
        Scheme::Cell => ("cell", 0),
    };
    if port == usual { format!("{scheme}://{host}") } else { format!("{scheme}://{host}:{port}") }
}

fn read_form(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut names = HashSet::new();
    for part in text.split('&').filter(|_| !text.is_empty()) {
        let (name, value) = part.split_once('=').unwrap_or((part, ""));
        let read = |text| decode(text, true).ok_or_else(|| format!("{} is not encoded right", shorten(part)));
        let (name, value) = (read(name)?, read(value)?);
        if name.is_empty() {
            return Err("a value without a name".to_string());
        }
        if !names.insert(name.clone()) {
            return Err(format!("{} is there twice", shorten(&name)));
        }
        fields.push((name, value));
    }
    Ok(fields)
}

fn write_form(fields: &[(String, String)]) -> String {
    let fields = fields.iter().map(|(name, value)| format!("{}={}", encode(name, ""), encode(value, "")));
    fields.collect::<Vec<_>>().join("&")
}

impl Url {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.contains(|c: char| c.is_whitespace() || c.is_control()) {
            return Err("an address cannot have spaces".to_string());
        }
        let (scheme, host, port, rest) = read_start(text)?;
        let host = read_host(host)?;
        if rest.contains('#') {
            return Err("the part after # is not for the server".to_string());
        }
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let path = path.strip_prefix('/').unwrap_or(path);
        let count = path.split('/').count();
        let mut parts = Vec::new();
        for (number, part) in path.split('/').enumerate() {
            let decoded = decode(part, false).filter(|part| {
                // Only the last one is empty, as in `/news/`.
                is_segment(part) || part.is_empty() && number + 1 == count
            });
            parts.push(decoded.ok_or_else(|| format!("the path has an unclear part, {}", shorten(part)))?);
        }
        Ok(Url { scheme, host, port, path: parts, query: read_form(query)? })
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&write_start(self.scheme, &self.host, self.port))?;
        for part in &self.path {
            write!(f, "/{}", encode(part, ":@=,+!$&'()*"))?;
        }
        if !self.query.is_empty() {
            write!(f, "?{}", write_form(&self.query))?;
        }
        Ok(())
    }
}

pub fn is_token(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

/// Which kind of body a content type stands for.
pub fn is_json(content_type: &str) -> bool {
    content_type == "application/json"
        || content_type.starts_with("application/") && content_type.ends_with("+json")
}

pub const FORM: &str = "application/x-www-form-urlencoded";
pub const PLAIN: &str = "text/plain";

fn read_body(content_type: &str, body: &[u8]) -> Result<(String, Body), String> {
    let (kind, parameter) = content_type.split_once(';').unwrap_or((content_type, ""));
    let kind = kind.trim().to_ascii_lowercase();
    let parameter = parameter.trim().to_ascii_lowercase();
    if !matches!(parameter.as_str(), "" | "charset=utf-8" | "charset=\"utf-8\"") {
        return Err(format!("the body has the unknown parameter {}", shorten(&parameter)));
    }
    let text = std::str::from_utf8(body).map_err(|_| "the body is not text in UTF-8")?;
    let body = match kind.as_str() {
        "" => return Err("the body has no content type".to_string()),
        FORM => Body::Form(read_form(text).map_err(|error| format!("in the form, {error}"))?),
        PLAIN => Body::Plain(text.to_string()),
        kind if is_json(kind) => Body::Json(Json::parse(text)?),
        kind => return Err(format!("bodies of the type {} are not supported", shorten(kind))),
    };
    Ok((kind, body))
}

impl Request {
    /// Reads what a program asks for. The first line of the head is the
    /// method and the address, with a space between. The other lines are
    /// headers.
    pub fn parse(head: &str, body: &[u8]) -> Result<Self, String> {
        if head.len() > MAX_HEAD || body.len() > MAX_BODY {
            return Err("the request is too large".to_string());
        }
        let mut lines = head.strip_suffix('\n').unwrap_or(head).split('\n');
        let first = lines.next().unwrap_or_default();
        let (method, url) = first.split_once(' ').ok_or("the first line is not a method and an address")?;
        let is_method = !method.is_empty()
            && method.len() <= 20
            && method.bytes().all(|byte| byte.is_ascii_uppercase())
            && !matches!(method, "CONNECT" | "TRACE");
        if !is_method {
            return Err(format!("{} is not a method for programs", shorten(method)));
        }
        let url = Url::parse(url)?;
        let mut headers: Vec<(String, String)> = Vec::new();
        for line in lines {
            let (name, value) = line.split_once(':').ok_or("a header without a colon")?;
            let (name, value) = (name.to_ascii_lowercase(), value.trim_matches(' ').to_string());
            if !is_token(&name) || !value.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
                return Err(format!("the header {} is not valid", shorten(&name)));
            }
            if is_reserved(&name) {
                return Err(format!("a program cannot set the header {name}"));
            }
            if headers.iter().any(|(known, _)| *known == name) {
                return Err(format!("the header {name} is there twice"));
            }
            headers.push((name, value));
        }
        let given = headers.iter().position(|(name, _)| name == "content-type");
        let given = given.map_or(String::new(), |at| headers.remove(at).1);
        let (content_type, body) = match body {
            [] => (String::new(), Body::Empty),
            _ if matches!(method, "GET" | "HEAD") => return Err(format!("{method} cannot have a body")),
            body => read_body(&given, body)?,
        };
        Ok(Request { method: method.to_string(), url, headers, content_type, body })
    }

    /// The body to send.
    pub fn body(&self) -> String {
        match &self.body {
            Body::Empty => String::new(),
            Body::Json(json) => json.to_string(),
            Body::Form(fields) => write_form(fields),
            Body::Plain(text) => text.clone(),
        }
    }
}

impl fmt::Display for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.method, self.url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_have_one_form() {
        for (text, written) in [
            ("https://www.Example.com", "https://www.example.com/"),
            ("https://example.com:443/a/b/", "https://example.com/a/b/"),
            ("http://example.com:8080?x=1", "http://example.com:8080/?x=1"),
            ("https://a.se/%61%20b/ö;c", "https://a.se/a%20b/%C3%B6%3Bc"),
            ("https://a.se/?q=a+b&c=%26&flag", "https://a.se/?q=a%20b&c=%26&flag="),
            ("http://127.0.0.1/", "http://127.0.0.1/"),
            ("http://[::1]:81/", "http://[::1]:81/"),
            ("https://a.se/x?", "https://a.se/x"),
            ("cell://heat-pump/temperature?follow", "cell://heat-pump/temperature?follow="),
        ] {
            let url = Url::parse(text).unwrap();
            assert_eq!(url.to_string(), written, "{text}");
            assert_eq!(Url::parse(written).unwrap(), url, "{text}");
        }
    }

    #[test]
    fn unclear_addresses_are_refused() {
        for text in [
            "www.example.com",
            "ftp://a.se",
            "HTTPS://a.se/",
            "https://",
            "https:///a",
            "https://a.se@b.se/",
            "https://a..se",
            "https://a.se./",
            "https://a_b.se",
            "https://-a.se",
            "https://å.se",
            "https://a.se:/",
            "https://a.se:0/",
            "https://a.se:99999/",
            "https://a.se:+1/",
            "https://a.se:080/",
            "http://127.1/",
            "http://0x7f000001/",
            "http://2130706433/",
            "http://127.0.0.01/",
            "http://[::1",
            "http://[fe80::1%25eth0]/",
            "https://a.se\\b.se/",
            "https://a.se/../b",
            "https://a.se/%2e%2e/b",
            "https://a.se/a%2Fb",
            "https://a.se/a%5Cb",
            "https://a.se/%252e%252e/",
            "https://a.se/a//b",
            "https://a.se//b",
            "https://a.se/%",
            "https://a.se/%zz",
            "https://a.se/%ff",
            "https://a.se/%00",
            "https://a.se/a b",
            "https://a.se/#x",
            "https://a.se/?a=1&a=2",
            "https://a.se/?a=1&%61=2",
            "https://a.se/?=1",
            "https://a.se/?a=1&&b=2",
            "https://a.se/?a=%f",
            "https://a.se/a\nb",
            "cell://heat_pump/x",
            "cell://pump:80/x",
            "cell:///x",
        ] {
            assert!(Url::parse(text).is_err(), "{text}: {:?}", Url::parse(text));
        }
    }

    #[test]
    fn unclear_requests_are_refused() {
        let json = "POST https://a.se/\ncontent-type: application/json";
        for (head, body) in [
            ("", ""),
            ("get https://a.se/", ""),
            ("GET", ""),
            ("CONNECT https://a.se/", ""),
            ("GET https://a.se/", "x"),
            ("GET https://a.se/\nHost: b.se", ""),
            ("GET https://a.se/\nContent-Length: 5", ""),
            ("GET https://a.se/\nTransfer-Encoding: chunked", ""),
            ("GET https://a.se/\nProxy-Authorization: x", ""),
            ("GET https://a.se/\nAccept: a\nACCEPT: b", ""),
            ("GET https://a.se/\nX: a\rHost: b", ""),
            ("GET https://a.se/\nX : a", ""),
            ("GET https://a.se/\n folded", ""),
            ("GET https://a.se/\n\nx: y", ""),
            ("GET https://a.se/ HTTP/1.1", ""),
            ("POST https://a.se/", "x"),
            ("POST https://a.se/\ncontent-type: image/png", "x"),
            ("POST https://a.se/\ncontent-type: application/json; charset=utf-7", "1"),
            (json, "{"),
            (json, r#"{"percent":60,"percent":100}"#),
            ("POST https://a.se/\ncontent-type: application/x-www-form-urlencoded", "a=1&a=2"),
        ] {
            assert!(Request::parse(head, body.as_bytes()).is_err(), "{head:?} {body:?}");
        }
        assert!(Request::parse("POST https://a.se/\ncontent-type: text/plain", b"\xff").is_err());
        assert!(Request::parse(json, &vec![b' '; MAX_BODY + 1]).is_err());
    }

    #[test]
    fn what_is_sent_is_what_was_read() {
        let head = "PUT https://a.se/speed\nAccept: */*\nContent-Type: application/json; charset=UTF-8\n";
        let request = Request::parse(head, br#" { "\u0070ercent" : 6.0e1 } "#).unwrap();
        assert_eq!(request.body(), r#"{"percent":60}"#);
        assert_eq!(request.content_type, "application/json");
        assert_eq!(request.headers, [("accept".to_string(), "*/*".to_string())]);
        assert_eq!(request.to_string(), "PUT https://a.se/speed");
    }
}
