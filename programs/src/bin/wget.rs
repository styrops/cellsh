//! `wget [-qS] [-O file] [option ...] url ...`

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use programs::http::{self, Answer, Failure, follow};
use programs::{Args, read, reason};

const PROGRAM: programs::Program = programs::Program {
    name: "wget",
    usage: "[-qS] [-O FILE] [--header 'NAME: VALUE'] [--spider] [--content-on-error]
            [--method METHOD] [--post-data TEXT | --post-file FILE | --body-data TEXT | --body-file FILE] URL ...",
    letters: "qSO:0123:4:5:6:7:",
    names: &[
        ("quiet", 'q'),
        ("server-response", 'S'),
        ("output-document", 'O'),
        ("spider", '0'),
        ("content-on-error", '1'),
        ("no-verbose", '2'),
        ("header", '3'),
        ("method", '4'),
        ("post-data", '5'),
        ("body-data", '5'),
        ("post-file", '6'),
        ("body-file", '6'),
        ("user-agent", '7'),
    ],
    failure: 2,
};

const MAX_REDIRECTS: usize = 20;

// The exit codes of the GNU program.
const FILE_ERROR: u8 = 3;
const NETWORK_ERROR: u8 = 4;
const SERVER_ERROR: u8 = 8;

struct Request {
    method: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn main() -> ExitCode {
    let args = match PROGRAM.start() {
        Ok(args) => args,
        Err(code) => return code,
    };
    if args.rest.is_empty() {
        return PROGRAM.wrong("an address is missing");
    }
    let request = match request(&args) {
        Ok(request) => request,
        Err(message) => return PROGRAM.wrong(&message),
    };
    let target = args.options.iter().rev().find(|(option, _)| *option == 'O').map(|(_, name)| name.as_str());
    let mut one: Option<Box<dyn Write>> = match target {
        None => None,
        Some("-") => Some(Box::new(io::stdout().lock())),
        Some(name) => match File::create(name) {
            Ok(file) => Some(Box::new(file)),
            Err(error) => {
                PROGRAM.report(name, &error);
                return ExitCode::from(FILE_ERROR);
            }
        },
    };
    let mut code = 0;
    for url in &args.rest {
        let url = if url.contains("://") { url.clone() } else { format!("https://{url}") };
        if let Err(failed) = get(&args, &request, url, one.as_deref_mut()) {
            code = failed;
        }
    }
    match one {
        Some(out) => PROGRAM.end(out, code),
        None => ExitCode::from(code),
    }
}

fn request(args: &Args) -> Result<Request, String> {
    let method = if args.has('0') { "HEAD" } else { "GET" };
    let mut request = Request { method: method.to_string(), headers: Vec::new(), body: Vec::new() };
    for (option, value) in &args.options {
        match option {
            '3' => {
                let (name, value) =
                    value.split_once(':').ok_or("--header needs a name, a colon and a value")?;
                request.headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
            }
            '7' => request.headers.push(("user-agent".to_string(), value.clone())),
            '5' | '6' => {
                request.method = "POST".to_string();
                request.body = match option {
                    '5' => value.clone().into_bytes(),
                    _ => read(value).map_err(|error| format!("{value}: {}", reason(&error)))?,
                };
            }
            _ => {}
        }
    }
    if let Some((_, method)) = args.options.iter().rev().find(|(option, _)| *option == '4') {
        request.method = method.to_ascii_uppercase();
    }
    if !request.body.is_empty() && !request.headers.iter().any(|(name, _)| name == "content-type") {
        let usual = "application/x-www-form-urlencoded";
        request.headers.push(("content-type".to_string(), usual.to_string()));
    }
    Ok(request)
}

/// The host of an address, with its port and scheme.
fn origin(url: &str) -> &str {
    let start = url.find("://").map_or(0, |at| at + 3);
    &url[..url[start..].find(['/', '?']).map_or(url.len(), |at| start + at)]
}

/// Asks, and asks again where the answer points to.
fn ask(args: &Args, request: &Request, url: &mut String) -> Result<Answer, String> {
    let mut method = request.method.as_str();
    let (mut headers, mut body) = (request.headers.clone(), request.body.as_slice());
    for _ in 0..=MAX_REDIRECTS {
        let answer = http::send(method, url, &headers, body).map_err(|failure| match failure {
            Failure::Unclear if !url.starts_with("http") && !url.starts_with("cell://") => {
                "only https, http and cell are supported".to_string()
            }
            failure => failure.to_string(),
        })?;
        if args.has('S') {
            eprintln!("  HTTP {}", answer.status);
            for (name, value) in &answer.headers {
                eprintln!("  {name}: {value}");
            }
        }
        let Some(link) = answer.header("location").filter(|_| matches!(answer.status, 301..=303 | 307 | 308))
        else {
            return Ok(answer);
        };
        let next = follow(url, link);
        if !args.has('q') {
            eprintln!("{url}: goes on to {next}");
        }
        if answer.status == 303 || answer.status < 303 && method == "POST" {
            if method != "HEAD" {
                method = "GET";
            }
            body = &[];
            headers.retain(|(name, _)| name != "content-type");
        }
        if origin(&next) != origin(url) {
            // What was meant for one host is not for another.
            headers.retain(|(name, _)| matches!(name.as_str(), "accept" | "content-type" | "user-agent"));
        }
        *url = next;
    }
    Err(format!("more than {MAX_REDIRECTS} redirects"))
}

/// A name for the file that is not taken.
fn file_name(url: &str) -> String {
    let path = &url[origin(url).len()..];
    let name = path.split('?').next().and_then(|path| path.rsplit('/').next()).unwrap_or_default();
    let name = if matches!(name, "" | "." | "..") { "index.html" } else { name };
    let mut names = std::iter::once(name.to_string()).chain((1..).map(|number| format!("{name}.{number}")));
    names.find(|name| !Path::new(name).exists()).unwrap_or_default()
}

fn get(
    args: &Args,
    request: &Request,
    mut url: String,
    one: Option<&mut (dyn Write + '_)>,
) -> Result<(), u8> {
    let first = url.clone();
    let mut answer = ask(args, request, &mut url).map_err(|error| {
        eprintln!("wget: {url}: {error}");
        NETWORK_ERROR
    })?;
    let failed = answer.status >= 400;
    if failed {
        // Another cell may say why.
        let why = answer.header("reason").filter(|_| url.starts_with("cell://"));
        let why = why.map(|why| format!(": {why}")).unwrap_or_default();
        eprintln!("wget: {url}: the server answered {}{why}", answer.status);
    }
    if args.has('0') {
        if !failed && !args.has('q') {
            eprintln!("{url}: exists");
        }
    } else if !failed || args.has('1') {
        let name = file_name(&first);
        let mut file;
        let (out, name): (&mut dyn Write, _) = match one {
            Some(out) => (out, None),
            None => {
                file = File::create(&name).map_err(|error| {
                    PROGRAM.report(&name, &error);
                    FILE_ERROR
                })?;
                (&mut file, Some(name))
            }
        };
        let size = save(&mut answer, out, &url)?;
        if let Some(name) = name.filter(|_| !args.has('q')) {
            eprintln!("{url}: saved {size} bytes in {name}");
        }
    }
    if failed { Err(SERVER_ERROR) } else { Ok(()) }
}

fn save(answer: &mut Answer, out: &mut dyn Write, url: &str) -> Result<usize, u8> {
    use std::io::Read;

    let (mut buffer, mut size) = (vec![0; 65536], 0);
    loop {
        let length = answer.body.read(&mut buffer).map_err(|_| {
            eprintln!("wget: {url}: the answer was cut off after {size} bytes");
            NETWORK_ERROR
        })?;
        if length == 0 {
            return Ok(size);
        }
        out.write_all(&buffer[..length]).map_err(|error| {
            PROGRAM.report("write error", &error);
            FILE_ERROR
        })?;
        size += length;
    }
}
