//! Runs the program in a real cell, with the rules that it comes with. The
//! belt is made up: a small server on this machine. Each test has a folder of
//! its own, so no test can reach the cells or the equipment of a person.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use tempfile::TempDir;

struct Test {
    folder: TempDir,
    /// What arrived at the belt.
    arrived: Arc<Mutex<Vec<String>>>,
}

fn machine(arrived: Arc<Mutex<Vec<String>>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut head, mut length) = (Vec::new(), 0);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                head.push(line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let request = head[0].replace(" HTTP/1.1\r\n", "");
            let request = format!("{request} {}", String::from_utf8_lossy(&body));
            arrived.lock().unwrap().push(request.trim().to_string());
            let answer = r#"{"percent": 40, "vibration": 3.1}"#;
            let length = answer.len();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{answer}"
            )
            .unwrap();
        }
    });
    port
}

impl Test {
    fn new() -> Self {
        let test = Test { folder: tempfile::tempdir().unwrap(), arrived: Arc::default() };
        let address = format!("http://127.0.0.1:{}", machine(Arc::clone(&test.arrived)));
        test.cellsh(&["new", "work"]);
        let cell = test.folder.path().join("data/cellsh/cells/work");
        std::fs::write(cell.join("rules/common.rules"), format!("site belt {address}\n  local\n")).unwrap();
        test.cellsh(&["rules", "apply", "work"]);

        let bank = test.folder.path().join("belt.bank");
        let program = concat!(env!("CARGO_MANIFEST_DIR"), "/target/wasm32-wasip1/release/belt.wasm");
        let package = concat!(env!("CARGO_MANIFEST_DIR"), "/package");
        let output = test
            .command(&std::env::var("PACKAGE").expect("run the tests with `make test`"))
            .args([package, "belt", program, "1.0.0"])
            .arg(&bank)
            .output()
            .unwrap();
        let said = String::from_utf8(output.stdout).unwrap();
        let publisher = said.split("--publisher ").nth(1).expect(&said).split_whitespace().next().unwrap();
        test.cellsh(&["install", "work", bank.to_str().unwrap(), "--publisher", publisher, "--rules"]);
        test.run(&format!("mkdir -p /etc; echo {address} > /etc/belt"));
        test
    }

    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        for (name, folder) in [("CONFIG", "config"), ("DATA", "data"), ("STATE", "state")] {
            command.env(format!("XDG_{name}_HOME"), self.folder.path().join(folder));
        }
        command.env("XDG_RUNTIME_DIR", self.folder.path());
        command
    }

    fn cellsh(&self, args: &[&str]) {
        let output = self.command(&std::env::var("CELLSH").unwrap()).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    }

    /// Runs a command line in the cell.
    fn run(&self, line: &str) -> Output {
        self.command(&std::env::var("CELLSH").unwrap()).args(["work", "-c", line]).output().unwrap()
    }

    /// What it writes, its errors after that, and its exit code.
    fn says(&self, line: &str) -> (String, i32) {
        let output = self.run(line);
        let text = [output.stdout, output.stderr].concat();
        (String::from_utf8(text).unwrap(), output.status.code().unwrap())
    }

    fn arrived(&self) -> Vec<String> {
        std::mem::take(&mut self.arrived.lock().unwrap())
    }
}

#[test]
fn it_shows_and_sets_the_speed() {
    let test = Test::new();
    assert_eq!(test.says("belt status"), ("speed      40 %\nvibration  3.1 mm/s\n".to_string(), 0));
    assert_eq!(test.says("belt speed 60"), ("ok: 60 %\n".to_string(), 0));
    assert_eq!(test.arrived(), ["GET /status", r#"PUT /speed {"percent":60}"#]);
}

#[test]
fn what_no_rule_allows_does_not_arrive() {
    let test = Test::new();
    let (text, code) = test.says("belt speed 95");
    assert!(text.contains("not allowed from here") && code == 1, "{text}");
    assert_eq!(test.arrived(), Vec::<String>::new());
}

#[test]
fn wrong_words_are_an_error() {
    let test = Test::new();
    for line in ["belt", "belt speed", "belt speed fast", "belt speed -5"] {
        let (text, code) = test.says(line);
        assert!(text.starts_with("belt: ") && code == 1, "{line}: {text}");
    }
    assert_eq!(test.arrived(), Vec::<String>::new());
}
