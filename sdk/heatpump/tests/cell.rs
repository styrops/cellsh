//! Runs the program in a real cell, with the rules that it comes with, and
//! asks it from another one. Each test has a folder of its own.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Output, Stdio};

use tempfile::TempDir;

/// What the other cell may ask. It could ask for more than the heat pump
/// accepts.
const AGENT: &str = "allow GET cell://pump/temperature
  reply
    celsius number
    setpoint number
allow PUT cell://pump/setpoint
  body
    celsius number
  reply
    setpoint number
";

struct Test {
    folder: TempDir,
    pump: Option<Child>,
}

impl Test {
    fn new() -> Self {
        let mut test = Test { folder: tempfile::tempdir().unwrap(), pump: None };
        test.cellsh(&["network", "new", "hall"]);
        for name in ["agent", "pump"] {
            test.cellsh(&["new", name]);
            test.cellsh(&["network", "add", "hall", name]);
        }
        let rules = test.folder.path().join("data/cellsh/cells/agent/rules/wget.rules");
        std::fs::write(rules, AGENT).unwrap();
        test.cellsh(&["rules", "apply", "agent"]);

        let bank = test.folder.path().join("heatpump.bank");
        let program = concat!(env!("CARGO_MANIFEST_DIR"), "/target/wasm32-wasip1/release/heatpump.wasm");
        let package = concat!(env!("CARGO_MANIFEST_DIR"), "/package");
        let output = test
            .command(&std::env::var("PACKAGE").expect("run the tests with `make test`"))
            .args([package, "heatpump", program, "1.0.0"])
            .arg(&bank)
            .output()
            .unwrap();
        let said = String::from_utf8(output.stdout).unwrap();
        let publisher = said.split("--publisher ").nth(1).expect(&said).split_whitespace().next().unwrap();
        test.cellsh(&["install", "pump", bank.to_str().unwrap(), "--publisher", publisher, "--rules"]);
        let mut pump = test.command(&std::env::var("CELLSH").unwrap());
        test.pump = Some(pump.args(["pump", "-c", "heatpump"]).stdout(Stdio::null()).spawn().unwrap());
        test
    }

    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        for (name, folder) in [("CONFIG", "config"), ("DATA", "data"), ("STATE", "state")] {
            command.env(format!("XDG_{name}_HOME"), self.folder.path().join(folder));
        }
        command.env("XDG_RUNTIME_DIR", self.folder.path()).stdin(Stdio::null());
        command
    }

    fn cellsh(&self, args: &[&str]) -> Output {
        let output = self.command(&std::env::var("CELLSH").unwrap()).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        output
    }

    /// Sends a setpoint from the other cell.
    fn set(&self, celsius: f64) -> (String, i32) {
        let line = format!(
            "wget -qO- --method PUT --header 'content-type: application/json' \
             --body-data '{{\"celsius\":{celsius}}}' cell://pump/setpoint"
        );
        let output =
            self.command(&std::env::var("CELLSH").unwrap()).args(["agent", "-c", &line]).output().unwrap();
        (String::from_utf8(output.stdout).unwrap(), output.status.code().unwrap())
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        if let Some(mut pump) = self.pump.take() {
            let _ = pump.kill();
            let _ = pump.wait();
        }
        self.cellsh(&["network", "stop"]);
    }
}

#[test]
fn another_cell_sets_it_and_sees_it_get_warm() {
    let test = Test::new();
    let mut stream = test.command(&std::env::var("CELLSH").unwrap());
    // It answers when it is there, which can take a moment.
    let ask = "for i in {1..500}; do wget -qO- cell://pump/temperature > /dev/null 2>&1 && break; done; \
               wget -qO- 'cell://pump/temperature?follow'";
    let mut stream = stream.args(["agent", "-c", ask]).stdout(Stdio::piped()).spawn().unwrap();
    let mut lines = BufReader::new(stream.stdout.take().unwrap()).lines().map(Result::unwrap);
    assert_eq!(lines.next().unwrap(), r#"{"celsius":20,"setpoint":20}"#);

    assert_eq!(test.set(25.0), ("{\"setpoint\":25}\n".to_string(), 0));
    let warm = lines.find(|line| line.contains(r#""setpoint":25"#) && !line.contains(r#""celsius":20,"#));
    assert!(warm.is_some());
    // More than the rule of the pump lets in, whatever the other cell may send.
    assert_eq!(test.set(60.0), (String::new(), 8));
    let _ = stream.kill();
    let _ = stream.wait();
}
