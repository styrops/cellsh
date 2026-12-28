//! What runs in a cell all the time, without a session.
#![cfg(unix)]

mod process;

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

struct Test(TempDir);

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn wait(what: &str, is_there: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_there() {
        assert!(start.elapsed() < Duration::from_secs(30), "{what} did not happen");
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
        command.stdin(Stdio::null()).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", text(&output.stderr));
        text(&output.stdout)
    }

    /// Runs a command in the cell, and gives what it shows and its exit code.
    fn work(&self, command: &str) -> (String, i32) {
        let output = self.run(&["work", "-c", command]);
        (text(&output.stdout) + &text(&output.stderr), output.status.code().unwrap())
    }

    fn does(&self, command: &str) -> String {
        let (shown, code) = self.work(command);
        assert_eq!(code, 0, "{command}: {shown}");
        shown
    }

    fn refuses(&self, command: &str) -> String {
        let (shown, code) = self.work(command);
        assert_ne!(code, 0, "{command}: {shown}");
        shown
    }

    /// Writes the file of a service in the cell.
    fn unit(&self, name: &str, service: &str) {
        self.does(&format!(
            "mkdir -p /etc/systemd/system; printf '%s\\n' '[Unit]' 'Description=About {name}' '[Service]' \
             '{service}' '[Install]' WantedBy=multi-user.target > /etc/systemd/system/{name}.service"
        ));
    }

    fn list(&self) -> String {
        self.ok(&["services", "work"])
    }

    fn journal(&self, name: &str) -> String {
        self.ok(&["services", "work", "log", name])
    }

    /// The process that looks after the services of this test.
    fn keeper(&self) -> Option<String> {
        let output = Command::new("pgrep").args(["-f", "cellsh cron run --background"]).output().unwrap();
        let place = format!("XDG_DATA_HOME={}", self.0.path().display());
        let is_ours = |id: &&str| process::has_variable(id, &place);
        text(&output.stdout).lines().find(is_ours).map(str::to_string)
    }

    fn kill_keeper(&self) {
        let keeper = self.keeper().unwrap();
        assert!(Command::new("kill").args(["-9", &keeper]).status().unwrap().success());
        wait("the end of all", || self.keeper().is_none() && !self.has_sessions());
    }

    /// Whether anything uses the cell, services too.
    fn has_sessions(&self) -> bool {
        std::fs::read_dir(self.cell("sessions")).is_ok_and(|mut all| {
            all.any(|one| {
                let file = std::fs::File::open(one.unwrap().path());
                file.is_ok_and(|file| file.try_lock_shared().is_err())
            })
        })
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        self.run(&["stop", "work"]);
    }
}

const TICK: &str = "ExecStart=while :; do echo tick $((n++)) >> /ticks; echo a line; sleep 0.1; done";

#[test]
fn a_service_runs_without_a_session() {
    let test = Test::new();
    assert!(test.list().contains("There are no services"));
    test.unit("tick", TICK);
    assert_eq!(test.work("systemctl is-active tick"), ("inactive\n".to_string(), 3));
    assert_eq!(test.does("systemctl start tick"), "");
    assert_eq!(test.does("systemctl is-active tick"), "active\n");
    // Others work in the cell meanwhile, and see what it does.
    wait("a tick", || test.does("cat /ticks").contains("tick 3\n"));
    let status = test.does("systemctl status tick.service");
    assert!(status.starts_with("● tick.service - About tick\n"), "{status}");
    assert!(status.contains("tick.service; disabled)") && status.contains("active (running) since 2"));
    assert!(status.contains("Z a line\n"), "{status}");
    assert!(test.list().starts_with("tick  active        disabled  About tick"), "{}", test.list());
    // It is nobody's session, but what it ran is in the log.
    assert!(test.ok(&["sessions", "work"]).contains("no sessions"));
    assert!(test.does("cat /var/log/commands/*").contains("\tservice\twhile :; do"));

    // Starting it again changes nothing, and restarting does.
    test.does("systemctl start tick");
    assert_eq!(test.journal("tick").matches("cellsh: started").count(), 1);
    test.unit("tick", "ExecStart=echo $COLOR in $PWD; sleep infinity\nEnvironment=\"COLOR=light blue\"");
    assert!(test.does("systemctl status tick").contains("The file was changed since it started."));
    test.does("systemctl restart tick");
    assert!(test.does("journalctl -u tick -n 2").ends_with(" light blue in /\n"), "{}", test.journal("tick"));

    test.does("systemctl stop tick");
    assert_eq!(test.work("systemctl is-active tick"), ("inactive\n".to_string(), 3));
    assert!(test.journal("tick").ends_with("cellsh: stopped\n"));
    assert!(!test.has_sessions());
    assert_eq!(test.work("systemctl status other").1, 4);
}

#[test]
fn what_fails_is_said_and_tried_again() {
    let test = Test::new();
    test.unit("wrong", "ExecStart=/not-there");
    let error = test.refuses("systemctl start wrong");
    assert!(error.contains("wrong ended with 127. `journalctl -u wrong` shows"), "{error}");
    let status = test.work("systemctl status wrong");
    assert!(status.0.contains("failed (dead)") && status.0.contains("No such file") && status.1 == 3);

    // One that did what it should is no failure.
    test.unit("once", "ExecStart=echo done > /once\nRestart=on-failure");
    test.does("systemctl start once");
    assert_eq!(test.does("cat /once"), "done\n");
    assert_eq!(test.work("systemctl is-active once").0, "inactive\n");

    // The third time it works.
    test.does(
        "printf '%s\\n' '#!/bin/bash' 'echo x >> /times; mapfile -t all < /times' \
         '(( ${#all[@]} > 2 )) || exit 7' 'sleep infinity' > /third.sh",
    );
    test.unit("third", "ExecStart=/third.sh\nRestart=on-failure\nRestartSec=200ms");
    test.refuses("systemctl start third");
    wait("the third start", || test.journal("third").matches("cellsh: started").count() == 3);
    wait("that it runs", || test.does("systemctl status third").contains("Restarts: 2"));

    // One that never works is left alone.
    test.unit("never", "ExecStart=exit 1\nRestart=always\nRestartSec=0");
    test.refuses("systemctl start never");
    wait("the last start", || test.list().contains("never  failed"));
    let journal = test.journal("never");
    assert_eq!(journal.matches("cellsh: started").count(), 5, "{journal}");
    assert!(journal.contains("5 times in 10 seconds, so it does not start again"), "{journal}");
}

#[test]
fn only_what_is_right_can_start() {
    let test = Test::new();
    assert!(test.refuses("systemctl start a").contains("there is no /etc/systemd/system/a.service"));
    test.unit("a", "ExecStart=sleep 1\nUser=root");
    for command in ["systemctl start a", "systemctl enable a", "systemctl daemon-reload"] {
        let error = test.refuses(command);
        assert!(error.contains("a.service: line 5: User is not supported in [Service]"), "{error}");
    }
    assert!(test.refuses("systemctl start a.timer").contains("`cron` runs commands"));
    for command in [
        "systemctl",
        "systemctl start",
        "systemctl mask a",
        "systemctl start --now a",
        "systemctl start ../../a",
        "systemctl start a/b",
        "journalctl",
        "journalctl -u a -n many",
        "journalctl -u nothing",
    ] {
        test.refuses(command);
    }
    test.does("printf '[Service]\\nExecStart=sleep infinity\\n' > /etc/systemd/system/a.service");
    assert!(test.refuses("systemctl enable a").contains("WantedBy=multi-user.target"));
    // A cell that is gone afterwards has none.
    let output = test.run(&["-c", "systemctl list-units"]);
    assert!(!output.status.success());

    for number in 1..=5 {
        test.unit(&format!("s{number}"), "ExecStart=sleep infinity");
        test.does(&format!("systemctl {} s{number}", if number == 1 { "enable" } else { "start" }));
    }
    assert!(test.refuses("systemctl start a").contains("5 services at most"));
    test.does("systemctl disable s1 && systemctl start a");
}

#[test]
fn a_person_can_end_them_all() {
    let test = Test::new();
    test.unit("one", "ExecStart=sleep infinity");
    test.unit("two", "ExecStart=sleep infinity");
    test.does("systemctl enable --now one && systemctl start two");
    let error = text(&test.run(&["upgrade", "work"]).stderr);
    assert!(error.contains("one.service") && error.contains("cellsh stop work"), "{error}");

    let stopped = test.ok(&["stop", "work"]);
    assert_eq!(stopped, "The services are off. To let them run again: cellsh services work on\n");
    assert!(!test.has_sessions());
    let list = test.list();
    assert!(list.contains("one  inactive      enabled") && list.contains("switched off"), "{list}");
    // Nothing in the cell can change that.
    for command in ["start one", "restart two", "enable two"] {
        let error = test.refuses(&format!("systemctl {command}"));
        assert!(error.contains("switched off from outside"), "{error}");
    }
    test.ok(&["upgrade", "work"]);

    test.ok(&["services", "work", "on"]);
    wait("the one that is enabled", || test.list().contains("one  active"));
    assert!(test.list().contains("two  inactive"));
    test.ok(&["services", "work", "off"]);
    assert!(test.list().contains("one  inactive"));
}

#[test]
fn they_start_again_with_the_computer() {
    let test = Test::new();
    test.unit("one", "ExecStart=sleep infinity");
    test.unit("two", "ExecStart=sleep infinity");
    test.does("systemctl enable --now one && systemctl start two");
    // Nothing goes on that nobody looks after.
    test.kill_keeper();
    let list = test.list();
    assert!(list.contains("one  inactive") && list.contains("NOTHING RUNS NOW"), "{list}");
    assert!(test.work("systemctl status one").0.contains("Last: was cut off"));
    test.does("systemctl stop two");
    assert!(test.list().contains("two  inactive"), "{}", test.list());
    test.does("systemctl start two");
    wait("both", || test.list().matches("  active").count() == 2);

    test.kill_keeper();
    let plan = test.cell("services/plan");
    let boot = if cfg!(target_os = "macos") {
        let output = Command::new("sysctl").args(["-n", "kern.bootsessionuuid"]).output().unwrap();
        text(&output.stdout)
    } else {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap()
    };
    let before = std::fs::read_to_string(&plan).unwrap();
    assert!(before.contains(boot.trim()));
    std::fs::write(&plan, before.replace(boot.trim(), "another")).unwrap();
    test.ok(&["cron", "start"]);
    wait("the one that is enabled", || {
        let list = test.list();
        list.contains("one  active") && list.contains("two  inactive")
    });
}

#[test]
fn a_service_has_the_rules_of_its_programs() {
    let test = Test::new();
    test.unit("send", "ExecStart=wget -q http://127.0.0.1:9/; sleep infinity");
    test.does("systemctl start send");
    wait("the request", || test.ok(&["log", "work", "--stopped"]).contains("no rules for /bin/wget"));
}

#[test]
fn the_journal_can_be_followed() {
    let test = Test::new();
    test.unit("tick", TICK);
    test.does("systemctl start tick");
    let (shown, code) = test.work("timeout 2 journalctl -fu tick -n 1");
    assert!(code == 124 && shown.lines().count() > 5, "{shown}");
}

#[test]
fn sleep_waits_and_date_tells_the_time() {
    let test = Test::new();
    let start = Instant::now();
    test.does("sleep 0.2 0.1s");
    assert!(start.elapsed() > Duration::from_millis(300));
    for wrong in ["sleep", "sleep x", "sleep -1", "sleep 1w", "date now", "date -d tomorrow", "date +%Q"] {
        test.refuses(wrong);
    }
    let shown = test.does("date -d @86400; date -ud @0 +'%F %T'; date -Id @0; date --iso-8601=seconds -d @1");
    assert_eq!(
        shown,
        "Fri Jan  2 00:00:00 UTC 1970\n1970-01-01 00:00:00\n1970-01-01\n1970-01-01T00:00:01+00:00\n"
    );
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    assert!(test.does("date +%s").trim().parse::<u64>().unwrap().abs_diff(now) < 5);
}
