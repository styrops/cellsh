//! `belt status` and `belt speed PERCENT`

use std::io::Read;
use std::process::ExitCode;

use cellsh_cell::http;
use serde_json::{Value, json};

const USAGE: &str = "usage: belt status
       belt speed PERCENT";

fn main() -> ExitCode {
    // A program starts in `/`. The folder of the shell is in PWD, and relative
    // paths need it.
    if let Ok(folder) = std::env::var("PWD") {
        let _ = std::env::set_current_dir(folder);
    }
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let result = match words[..] {
        ["status"] => status(),
        ["speed", percent] => speed(percent),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("belt: {error}");
            ExitCode::FAILURE
        }
    }
}

fn status() -> Result<String, String> {
    let status = ask("GET", "/status", None)?;
    let number = |name: &str| status[name].as_f64().ok_or(format!("the belt does not say its {name}"));
    Ok(format!("speed      {} %\nvibration  {} mm/s", number("percent")?, number("vibration")?))
}

fn speed(percent: &str) -> Result<String, String> {
    // The limit is in the rules, where nothing in the cell can change it.
    let percent: u32 = percent.parse().map_err(|_| format!("{percent} is not a whole number"))?;
    ask("PUT", "/speed", Some(json!({ "percent": percent })))?;
    Ok(format!("ok: {percent} %"))
}

fn ask(method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let address = std::fs::read_to_string("/etc/belt")
        .map_err(|_| "write the address of the belt in /etc/belt, such as http://10.0.0.5")?;
    let url = format!("{}{path}", address.trim());
    let (mut headers, mut bytes) = (Vec::new(), Vec::new());
    if let Some(body) = body {
        headers.push(("content-type".to_string(), "application/json".to_string()));
        bytes = body.to_string().into_bytes();
    }
    // If no rule allows this, nothing is sent, and the program is only told so.
    let answer = http::send(method, &url, &headers, &bytes).and_then(|sent| sent.answer());
    let mut answer = answer.map_err(|failure| format!("{url}: {failure}"))?;
    let mut text = String::new();
    answer.body.read_to_string(&mut text).map_err(|error| format!("{url}: {error}"))?;
    if answer.status != 200 {
        return Err(format!("{url}: status {}", answer.status));
    }
    serde_json::from_str(&text).map_err(|error| format!("{url}: {error}"))
}
