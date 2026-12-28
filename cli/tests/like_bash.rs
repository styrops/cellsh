//! Runs each script in `scripts` in both cellsh and real Bash 5.2, and
//! compares the output and the exit code. `make test` builds cellsh first.

use std::path::Path;
use std::process::{Command, Output};

fn run(mut command: Command, script: &Path) -> Output {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path();
    let error = "could not run";
    command.arg(script).current_dir(home).env_clear().env("LC_ALL", "C.UTF-8").env("HOME", home);
    command.output().expect(error)
}

/// The one of macOS is from 2007, and differs too much to compare with. `BASH_5`
/// names another one.
fn bash() -> Option<String> {
    let bash = std::env::var("BASH_5").unwrap_or("/bin/bash".to_string());
    let output = Command::new(&bash).args(["-c", "echo ${BASH_VERSINFO[0]}"]).output().unwrap();
    let version: u32 = String::from_utf8_lossy(&output.stdout).trim().parse().unwrap();
    (version >= 5).then_some(bash)
}

#[test]
fn scripts_give_the_same_result_as_in_bash() {
    let Some(bash) = bash() else {
        if cfg!(not(target_os = "macos")) {
            panic!("this needs Bash 5");
        }
        eprintln!("not compared: there is no Bash 5. Name one with BASH_5");
        return;
    };
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/scripts");
    let mut failed = Vec::new();
    let mut count = 0;
    for entry in std::fs::read_dir(folder).unwrap() {
        let script = entry.unwrap().path();
        let mut bash = Command::new(&bash);
        bash.arg("--norc");
        let wanted = run(bash, &script);
        let found = run(Command::new(env!("CELLSH", "run the tests with `make test`")), &script);
        count += 1;
        let name = script.file_name().unwrap().display();
        if wanted.status.code() != found.status.code() {
            failed.push(format!(
                "{name}: exit code {:?}, Bash {:?}",
                found.status.code(),
                wanted.status.code()
            ));
        }
        let (wanted, output) =
            (String::from_utf8_lossy(&wanted.stdout), String::from_utf8_lossy(&found.stdout));
        let mut different = 0;
        let (mut left, mut right) = (output.lines(), wanted.lines());
        for line in 1.. {
            let pair = (left.next(), right.next());
            if pair == (None, None) || different >= 8 {
                break;
            }
            if pair.0 != pair.1 {
                different += 1;
                failed.push(format!("{name}:{line}\n  cellsh {:?}\n  bash   {:?}", pair.0, pair.1));
            }
        }
    }
    assert!(count > 0, "no scripts found");
    assert!(failed.is_empty(), "\n{}", failed.join("\n"));
}
