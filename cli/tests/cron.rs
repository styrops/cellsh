//! What a cell does by itself, and the history of what a person decided.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

struct Test(TempDir);

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn wait(what: &str, seconds: u64, is_there: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_there() {
        assert!(start.elapsed() < Duration::from_secs(seconds), "{what} did not happen");
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Test {
    fn new() -> Self {
        let test = Test(tempfile::tempdir().unwrap());
        test.ok(&["new", "work"]);
        test
    }

    fn cell(&self, path: &str) -> PathBuf {
        self.0.path().join("cellsh/cells/work").join(path)
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CELLSH", "run the tests with `make test`"));
        command.args(args).env("XDG_DATA_HOME", self.0.path()).env("XDG_RUNTIME_DIR", self.0.path());
        command.env("TZ", "Europe/Stockholm").stdin(Stdio::null()).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", text(&output.stderr));
        text(&output.stdout)
    }

    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{args:?}: {}", text(&output.stdout));
        text(&output.stderr)
    }

    fn write(&self, schedule: &str) {
        std::fs::write(self.cell("schedule"), schedule).unwrap();
    }

    fn list(&self) -> String {
        self.ok(&["cron", "list", "work"])
    }

    fn git(&self, args: &[&str]) -> String {
        let mut command = Command::new("git");
        command.arg("--git-dir").arg(self.cell("applied-git"));
        command.arg("--work-tree").arg(self.cell("applied")).args(args);
        let output = command.output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", text(&output.stderr));
        text(&output.stdout)
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        self.run(&["stop", "work"]);
    }
}

#[test]
fn decisions_have_a_history() {
    let test = Test::new();
    std::fs::write(test.cell("rules/wget.rules"), "allow GET https://example.com/a\n").unwrap();
    test.ok(&["rules", "check", "work"]);
    assert_eq!(test.git(&["log", "--format=%s"]), "cellsh new work\n");
    test.ok(&["rules", "apply", "work"]);
    // Nothing new is no commit.
    test.ok(&["rules", "apply", "work"]);
    std::fs::write(test.cell("rules/wget.rules"), "allow GET https://example.com/b\n").unwrap();
    test.ok(&["rules", "apply", "work"]);
    std::fs::remove_file(test.cell("rules/wget.rules")).unwrap();
    test.write("0 6 * * * :\n");
    test.ok(&["cron", "apply", "work"]);
    test.ok(&["rules", "apply", "work"]);
    test.ok(&["cron", "off", "work"]);
    let expected = "cellsh cron off work\ncellsh rules apply work\ncellsh cron apply work\n\
        cellsh rules apply work\ncellsh rules apply work\ncellsh new work\n";
    assert_eq!(test.git(&["log", "--format=%s"]), expected);
    let change = test.git(&["show", "HEAD~3"]);
    assert!(
        change.contains("-allow GET https://example.com/a\n+allow GET https://example.com/b"),
        "{change}"
    );
    assert!(change.contains("Terminal: "), "{change}");
    assert_eq!(test.git(&["ls-files"]), "rules/common.rules\n");
    assert_eq!(test.git(&["status", "--porcelain"]), "");
    test.git(&["fsck", "--strict"]);
}

#[test]
fn a_schedule_is_checked_and_switched_on() {
    let test = Test::new();
    assert!(test.fails(&["cron", "check", "work"]).contains("has no schedule"));
    test.write("0 25 * * * :\n");
    assert!(test.fails(&["cron", "apply", "work"]).contains("schedule, line 1: \"25\" is not an hour"));
    test.write("0 0 31 2 * :\n");
    assert!(test.fails(&["cron", "apply", "work"]).contains("job 1 never runs"));
    assert!(test.list().contains("is off"));

    test.write("0 6 * * 1 echo a\n  at most 5 minutes\n");
    let checked = test.ok(&["cron", "check", "work"]);
    assert!(checked.contains(" 06:00, ") && checked.contains("5 min"), "{checked}");
    assert!(checked.contains("Times are in Europe/Stockholm"), "{checked}");
    assert!(test.list().contains("is off"));
    test.ok(&["cron", "apply", "work"]);
    assert!(test.ok(&["cron", "check", "work"]).contains("This schedule counts."));
    let list = test.list();
    assert!(list.contains("echo a") && !list.contains("NOTHING RUNS") && !list.contains("last:"), "{list}");
    // What is only written does not count.
    test.write("0 6 * * 1 echo b\n");
    let list = test.list();
    assert!(list.contains("echo a") && list.contains("was changed since then"), "{list}");
    test.ok(&["cron", "off", "work"]);
    assert!(test.ok(&["cron", "off", "work"]).contains("was off"));
    assert!(test.fails(&["cron", "now", "work", "1"]).contains("is off"));
}

#[test]
fn programs_have_a_short_list_of_their_own() {
    let test = Test::new();
    let cron = |words: &str| {
        let output = test.run(&["work", "-c", &format!("cron {words}")]);
        (output.status.success(), text(&output.stdout) + &text(&output.stderr))
    };
    let refused = |words: &str| {
        let (went_well, shown) = cron(words);
        assert!(!went_well, "{words}: {shown}");
        shown
    };
    for often in ["* * * * *", "*/9 * * * *", "0,5 6 * * *", "0 0 * * * *"] {
        refused(&format!("add '{often}' /a.sh"));
    }
    assert!(refused("add '*/5 * * * *' /a.sh").contains("every 10 min at most"));
    refused("add '0 6 * * *' $'/a.sh\\n* * * * * /b.sh'");
    assert!(test.list().contains("is off"));
    assert_eq!(cron("list"), (true, String::new()));

    // It counts at once, also without a schedule by the person.
    assert!(cron("add '*/10 * * * *' 'echo it # ran'").1.contains("first time"));
    assert!(refused("add '0 6 * * *' 'echo it # ran'").contains("already"));
    test.write("0 6 * * * echo person\n");
    test.ok(&["cron", "apply", "work"]);
    let list = test.list();
    assert!(list.contains("  1  0 6 * * *  echo person\n     next:"), "{list}");
    assert!(list.contains("  2  */10 * * * *  echo it # ran\n     by a program in the cell"), "{list}");
    test.ok(&["cron", "now", "work", "2"]);
    wait("the job", 10, || test.list().contains("went well"));
    // In the cell there are neither the person's jobs nor places outside.
    let list = cron("list").1;
    assert!(list.contains("  1  */10") && list.contains("went well"), "{list}");
    assert!(!list.contains("person") && !list.contains("output"), "{list}");

    for number in 0..4 {
        assert!(cron(&format!("add @daily 'echo {number}'")).0);
    }
    assert!(refused("add @daily 'echo 5'").contains("5 jobs at most"));
    assert!(refused("drop 6").contains("no program planned a job 6"));
    assert!(test.fails(&["cron", "drop", "work", "1"]).contains("no program planned"));
    assert!(cron("drop 1").1.contains("echo it"));
    assert!(test.ok(&["cron", "drop", "work", "2"]).contains("echo 0"));
    let list = test.list();
    assert!(!list.contains("echo 0") && list.contains("echo person") && list.contains("echo 3"), "{list}");
    assert!(test.git(&["log", "--format=%s"]).starts_with("cellsh cron drop work\n"));
    // What stops the person's jobs stops these too.
    test.ok(&["stop", "work"]);
    assert!(test.list().contains("is off"));
}

#[test]
fn a_cell_cannot_see_its_schedule() {
    let test = Test::new();
    test.write("0 6 * * * echo secret-job\n");
    test.ok(&["cron", "apply", "work"]);
    // The pattern does not find itself in the log.
    assert_eq!(test.run(&["work", "-c", "grep -r secret-jo[b] /"]).stdout, b"");
}

#[test]
fn jobs_run_and_tell_how_they_went() {
    let test = Test::new();
    test.write(
        "0 0 1 1 * echo hello > /made; echo a line\n0 0 1 1 * echo wrong; exit 7\n\
         0 0 1 1 * while :; do :; done\n  at most 1 second\n",
    );
    test.ok(&["cron", "apply", "work"]);
    assert!(test.fails(&["cron", "now", "work", "4"]).contains("there is no job 4"));
    test.ok(&["cron", "now", "work", "1"]);
    wait("job 1", 30, || test.list().contains("went well"));
    assert_eq!(test.ok(&["work", "-c", "cat /made"]), "hello\n");
    assert_eq!(std::fs::read_to_string(test.cell("cron/output/1.txt")).unwrap(), "a line\n");

    test.ok(&["cron", "now", "work", "2"]);
    wait("job 2", 30, || test.list().contains("FAILED with 7"));

    test.ok(&["cron", "now", "work", "3"]);
    // It still runs.
    assert!(test.list().contains("runs in session"), "{}", test.list());
    assert!(test.fails(&["cron", "now", "work", "3"]).contains("still runs"));
    wait("job 3", 30, || test.list().contains("which was too long"));

    let log = test.ok(&["work", "-c", "cat /var/log/commands/*"]);
    assert!(log.contains("\tcron\techo hello > /made; echo a line\t0"), "{log}");
}

#[test]
fn stop_also_stops_the_schedule() {
    let test = Test::new();
    test.write("* * * * * while :; do :; done\n");
    test.ok(&["cron", "apply", "work"]);
    test.ok(&["cron", "now", "work", "1"]);
    let stopped = test.ok(&["stop", "work"]);
    assert!(stopped.contains("The schedule is off"), "{stopped}");
    assert!(test.list().contains("is off"));
    assert!(!test.ok(&["sessions", "work"]).contains("cron-"));
}

/// Takes up to a minute, since that is how cron counts.
#[test]
fn the_clock_starts_jobs() {
    let test = Test::new();
    test.write("* * * * * echo tick >> /ticks\n");
    test.ok(&["cron", "apply", "work"]);
    wait("the job", 90, || test.list().contains("went well"));
    assert_eq!(test.ok(&["work", "-c", "cat /ticks"]), "tick\n");
}
