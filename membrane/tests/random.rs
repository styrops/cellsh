//! Compares the checker with the decisions. The checker reasons about all
//! requests at once and the decision looks at one, so they share little. If
//! the checker finds nothing, no request may be both allowed and one that a
//! promise is about.

use std::collections::BTreeMap;
use std::fmt::Write;

use cellsh_membrane::{Counters, Decision, Json, Measured, Request, Rules, check, decide};

/// A small generator, so that each run is the same.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % end
    }

    fn of<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len())]
    }
}

const TEXTS: [&str; 10] = ["", "a", "b", "ab", "ba", "aab", "1", "2.5", "true", "false"];
const NUMBERS: [&str; 9] = ["-1", "0", "0.5", "1", "1.5", "2", "2.5", "3", "4"];
const PATTERNS: [&str; 7] = ["a+", "[ab]*", "a.*", ".*b", "[0-9]", "(a|b){2}", "[a-b0-1]+"];
const ENDS: [&str; 5] = ["0", "1", "1.5", "2", "3"];

fn scalar(random: &mut Random, never: bool) -> String {
    let end = random.of(&ENDS);
    match random.below(if never { 9 } else { 10 }) {
        0 => format!("number above {end}"),
        1 => format!("number at most {end}"),
        2 => format!("whole number at least {end}"),
        3 => format!("number {} to {}", random.of(&["-1", "0", "1"]), random.of(&["1", "2", "2.5"])),
        4 => format!("\"{}\"", random.of(&TEXTS[1..])),
        5 => format!("\"{}\" or \"{}\"", random.of(&TEXTS[1..]), random.of(&TEXTS[1..])),
        6 => format!("text up to {}", 1 + random.below(3)),
        7 => format!("text up to 4 like {}", random.of(&PATTERNS)),
        8 => random.of(&["yes-or-no", "yes", "no"]).to_string(),
        _ => "anything".to_string(),
    }
}

/// The lines for some fields, of which some have fields of their own.
fn fields(random: &mut Random, never: bool, deep: bool, indent: usize, text: &mut String) {
    let first = random.below(3);
    for number in 0..1 + random.below(if never { 2 } else { 3 }) {
        let name = ["a", "b", "c"][(first + number) % 3];
        let optional = if !never && random.below(3) == 0 { "optional " } else { "" };
        let space = " ".repeat(indent);
        let list = if never { "list" } else { "list up to 2" };
        let _ = match random.below(if deep { 6 } else { 3 }) {
            3 => {
                let _ = writeln!(text, "{space}{name} {optional}");
                return fields(random, never, false, indent + 2, text);
            }
            4 => {
                let _ = writeln!(text, "{space}{name} {optional}{list}");
                return fields(random, never, false, indent + 2, text);
            }
            5 => writeln!(text, "{space}{name} {optional}{list} of {}", scalar(random, never)),
            _ => writeln!(text, "{space}{name} {optional}{}", scalar(random, never)),
        };
    }
}

/// `depth` and `body` are mostly the same for a rule, a promise and the
/// requests. Otherwise they would seldom be about the same thing.
fn rule(random: &mut Random, never: bool, depth: usize, body: usize) -> String {
    let host =
        random.of(&["https://a.se", "https://a.se", "https://a.se", "https://*.a.se", "https://b.a.se"]);
    let mut path = String::new();
    let mut parts = Vec::new();
    for name in ["x", "y"].iter().take(depth) {
        match random.below(4) {
            0 => path.push_str(&format!("/{}", random.of(&["a", "b", "1"]))),
            1 => {
                path.push_str("/*");
                break;
            }
            _ => {
                path.push_str(&format!("/{{{name}}}"));
                parts.push(*name);
            }
        }
    }
    if path.is_empty() {
        path.push('/');
    }
    let word = if never { "never" } else { "allow" };
    let body = if random.below(4) == 0 { random.below(5) } else { body };
    let method = match body {
        0 => random.of(&["GET", "PUT"]),
        _ if never && random.below(3) == 0 => "any",
        _ => "PUT",
    };
    let mut text = format!("{word} {method} {host}{path}\n");
    for part in parts {
        let _ = writeln!(text, "  {part} {}", scalar(random, never));
    }
    if random.below(3) == 0 {
        text.push_str("  query\n");
        fields(random, never, false, 4, &mut text);
    }
    if random.below(4) == 0 {
        let sign = random.of(&["<", "<=", ">", ">=", "="]);
        let _ = writeln!(text, "  when heat {sign} {}", random.of(&ENDS));
    }
    match body {
        0 => {}
        1 => {
            text.push_str("  body form\n");
            fields(random, never, false, 4, &mut text);
        }
        2 => {
            let _ = writeln!(text, "  body plain {}", scalar(random, never));
        }
        _ => {
            text.push_str("  body\n");
            fields(random, never, true, 4, &mut text);
        }
    }
    text
}

fn json(random: &mut Random, depth: usize) -> String {
    match random.below(if depth > 0 { 9 } else { 6 }) {
        0..3 => random.of(&NUMBERS).to_string(),
        3..5 => format!("\"{}\"", random.of(&TEXTS)),
        5 => random.of(&["true", "false", "null"]).to_string(),
        6 => {
            let items: Vec<String> = (0..random.below(3)).map(|_| json(random, 0)).collect();
            format!("[{}]", items.join(","))
        }
        7 => format!("[{}]", object(random, 0)),
        _ => object(random, depth - 1),
    }
}

fn object(random: &mut Random, depth: usize) -> String {
    let first = random.below(3);
    let fields: Vec<String> = (0..random.below(4))
        .map(|number| format!("\"{}\":{}", ["a", "b", "c"][(first + number) % 3], json(random, depth)))
        .collect();
    format!("{{{}}}", fields.join(","))
}

fn value(random: &mut Random) -> &'static str {
    if random.below(2) == 0 { random.of(&NUMBERS) } else { random.of(&TEXTS) }
}

fn form(random: &mut Random) -> String {
    let first = random.below(3);
    let fields: Vec<String> = (0..random.below(4))
        .map(|number| format!("{}={}", ["a", "b", "c"][(first + number) % 3], value(random)))
        .collect();
    fields.join("&")
}

fn request(random: &mut Random, depth: usize, body: usize) -> Option<Request> {
    let host = random.of(&["a.se", "a.se", "a.se", "b.a.se", "www.a.se"]);
    let path: Vec<&str> = (0..if random.below(8) == 0 { random.below(4) } else { depth })
        .map(|_| if random.below(2) == 0 { random.of(&["a", "b", "1", ""]) } else { random.of(&TEXTS) })
        .collect();
    let query = if random.below(3) > 0 { String::new() } else { format!("?{}", form(random)) };
    let url = format!("https://{host}/{}{query}", path.join("/"));
    let (kind, body) = match body {
        0 => return Request::parse(&format!("GET {url}"), b"").ok(),
        1 => ("application/x-www-form-urlencoded", form(random)),
        2 => ("text/plain", value(random).to_string()),
        _ => ("application/json", object(random, 1)),
    };
    Request::parse(&format!("PUT {url}\ncontent-type: {kind}"), body.as_bytes()).ok()
}

#[test]
fn the_checker_agrees_with_the_decisions() {
    let mut random = Random(0x1234_5678_9abc_def1);
    let (mut clean, mut broken, mut unknown, mut allowed) = (0, 0, 0, 0);
    let runs = if cfg!(debug_assertions) { 3_000 } else { 40_000 };
    for _ in 0..runs {
        let (depth, body) = ([0, 0, 1, 2][random.below(4)], random.below(5));
        let common = format!(
            "reading heat number\n  GET https://a.se/\n  body.heat\n  at most 1 seconds old\n{}",
            rule(&mut random, true, depth, body)
        );
        let allow = rule(&mut random, false, depth, body);
        let files = [("common".to_string(), common.clone()), ("x".to_string(), allow.clone())];
        // Some of the rules make no sense, such as a content type for GET.
        let Ok(rules) = Rules::parse(&files) else { continue };
        let problems = check(&rules);
        if let Some(problem) = problems.first() {
            if problem.text.contains("cannot be proved") {
                unknown += 1
            } else {
                broken += 1
            }
            continue;
        }
        clean += 1;
        for _ in 0..200 {
            let Some(request) = request(&mut random, depth, body) else { continue };
            let mut readings = BTreeMap::new();
            if random.below(3) > 0 {
                let value = Json::parse(random.of(&NUMBERS)).unwrap();
                readings.insert("heat".to_string(), Measured { value, at: 0 });
            }
            match decide(&rules, "x", &request, &readings, &Counters::default(), 0) {
                Decision::Allowed(_) => allowed += 1,
                Decision::Stopped(why) => assert!(
                    !why.starts_with("a promise"),
                    "the checker missed this:\n{common}{allow}{request}\n{}\n{readings:?}",
                    request.body()
                ),
            }
        }
    }
    println!("clean {clean}, broken {broken}, not proved {unknown}, requests allowed {allowed}");
    // Otherwise the test says little.
    assert!(clean > runs / 4 && broken > runs / 50 && allowed > runs);
    assert!(unknown * 20 < broken, "too often without an answer: {unknown} of {broken}");
}

#[test]
fn no_text_makes_the_parsers_fail() {
    let mut random = Random(99);
    let good = "site a https://a.se\nallow PUT a /{x}/*\n  x text like [a-z]+\n  at most 5 per hour\n  body\n    \
                a optional list up to 2\n      b \"x\" or \"y\" # c\n    c number 0 to 5\n";
    let request = "PUT https://a.se/a%20b/?x=%26&y\ncontent-type: application/json";
    let body = r#"{"a":[{"b":"\ud83d\ude00"}],"c":-1.5e2}"#;
    let spoil = |random: &mut Random, text: &str| {
        let mut chars: Vec<char> = text.chars().collect();
        for _ in 0..1 + random.below(4) {
            if chars.is_empty() {
                break;
            }
            let at = random.below(chars.len());
            match random.below(4) {
                0 => drop(chars.remove(at)),
                1 => chars.insert(
                    at,
                    random
                        .of(&["\"", "\\", " ", "\n", "ö", "{", "%", "#", "/", "\0"])
                        .chars()
                        .next()
                        .unwrap(),
                ),
                2 => chars.truncate(at + 1),
                _ => chars[at] = chars[random.below(chars.len())],
            }
        }
        chars.into_iter().collect::<String>()
    };
    for _ in 0..20_000 {
        let text = spoil(&mut random, good);
        if let Ok(rules) = Rules::parse(&[("x".to_string(), text)]) {
            check(&rules);
        }
        let (head, body) = (spoil(&mut random, request), spoil(&mut random, body));
        if let Ok(read) = Request::parse(&head, body.as_bytes()) {
            // What is sent is understood in the same way.
            let mut again = format!("{read}");
            for (name, value) in &read.headers {
                again.push_str(&format!("\n{name}: {value}"));
            }
            again.push_str(&format!("\ncontent-type: {}", read.content_type));
            assert_eq!(Request::parse(&again, read.body().as_bytes()).as_ref(), Ok(&read), "{head}\n{body}");
        }
    }
}
