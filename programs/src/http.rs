//! What programs that load pages have in common.

pub use cellsh_cell::http::{Answer, Failure};

/// Sends a request and waits for the start of the answer.
pub fn send(method: &str, url: &str, headers: &[(String, String)], body: &[u8]) -> Result<Answer, Failure> {
    cellsh_cell::http::send(method, url, headers, body)?.answer()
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
