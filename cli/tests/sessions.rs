//! Sessions that terminals leave and come back to.
#![cfg(unix)]

mod person;

use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

use person::Person;
use tempfile::TempDir;

struct Test(TempDir);

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl Test {
    /// With the cell `work`.
    fn new() -> Self {
        let test = Test(tempfile::tempdir().unwrap());
        assert!(test.run(&["new", "work"]).status.success());
        test
    }

    fn data(&self) -> &str {
        self.0.path().to_str().unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CELLSH", "run the tests with `make test`"));
        command.args(args).env("XDG_DATA_HOME", self.data()).env("XDG_RUNTIME_DIR", self.data());
        command.stdin(std::process::Stdio::null()).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", text(&output.stderr));
        text(&output.stdout)
    }

    fn person(&self, args: &[&str]) -> Person {
        Person::new(args, &[("XDG_DATA_HOME", self.data())])
    }

    /// The log on the machine, which others in the cell only see once it is
    /// in a commit.
    fn log(&self, session: u32) -> String {
        let folder = self.0.path().join("cellsh/cells/work/tree/var/log/commands");
        let end = format!("-{session}.log");
        let mut files = std::fs::read_dir(folder).unwrap().flatten().map(|entry| entry.path());
        std::fs::read_to_string(files.find(|path| path.to_str().unwrap().ends_with(&end)).unwrap()).unwrap()
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        self.run(&["stop", "work"]);
    }
}

#[test]
fn a_session_goes_on_without_a_terminal() {
    let test = Test::new();
    let mut person = test.person(&["work"]);
    person.at_prompt("");
    person.press("cd /tmp; x=kept\r");
    person.at_prompt("");
    person.press("detach\r");
    person.see("Session 1 goes on. Come back with: cellsh attach work 1");
    assert_eq!(person.leaves(), 0);

    assert!(test.ok(&["sessions", "work"]).starts_with("   1  since "));
    let mut person = test.person(&["attach", "work"]);
    // What was on the screen is there again.
    person.see("cd /tmp; x=kept");
    person.at_prompt("");
    person.press("echo \"$x in $PWD\"\r");
    person.see("kept in /tmp");
    person.at_prompt("");
    person.press("exit 7\r");
    assert_eq!(person.leaves(), 7);
    assert!(test.ok(&["sessions", "work"]).contains("no sessions"));
    let error = text(&test.run(&["attach", "work", "1"]).stderr);
    assert!(error.contains("no session 1"), "{error}");
}

#[test]
fn a_closed_terminal_ends_nothing() {
    let test = Test::new();
    let mut person = test.person(&["work"]);
    person.at_prompt("");
    person.press("read y; echo \"$y\" > y\r");
    person.wait("the command", |screen| screen.cursor_position().1 == 0);
    person.is_cut_off();
    let mut person = test.person(&["attach", "work", "1"]);
    person.see("read y;");
    person.press("still here\r");
    person.at_prompt("");
    assert_eq!(test.ok(&["work", "-c", "cat /y"]), "still here\n");
}

#[test]
fn all_terminals_show_the_same() {
    let test = Test::new();
    let mut first = test.person(&["--name", "both", "work"]);
    first.at_prompt("");
    let mut second = test.person(&["attach", "work", "both"]);
    second.at_prompt("");
    first.press("echo from");
    second.at_prompt("echo from");
    // Everybody can type, also in the same line.
    second.press(" two\r");
    for person in [&mut first, &mut second] {
        person.wait("the output", |screen| screen.contents().lines().any(|line| line == "from two"));
        person.at_prompt("");
    }
    // Only the terminal where it was typed leaves.
    second.press("detach\r");
    assert_eq!(second.leaves(), 0);
    first.at_prompt("");

    // One that watches sees it, but cannot type.
    let mut watcher = test.person(&["attach", "work", "both", "--watch"]);
    watcher.see("from two");
    watcher.press("echo no\r");
    first.press("echo yes\r");
    watcher.wait("the output", |screen| screen.contents().lines().any(|line| line == "yes"));
    assert!(!watcher.text().contains("echo no"), "{}", watcher.text());
    watcher.press("\x03");
    assert_eq!(watcher.leaves(), 0);
    first.at_prompt("");
    // Everybody is told when it ends.
    let mut third = test.person(&["attach", "work", "both"]);
    third.at_prompt("");
    first.press("exit 3\r");
    assert_eq!((first.leaves(), third.leaves()), (3, 3));
}

#[test]
fn the_smallest_terminal_decides_the_size() {
    let test = Test::new();
    let mut large = test.person(&["work"]);
    large.at_prompt("");
    large.press("vim a\r");
    large.wait("the editor", |screen| screen.contents().lines().filter(|line| *line == "~").count() > 15);
    let mut small = test.person(&["attach", "work"]);
    small.resize(12, 40);
    let rows = |screen: &vt100::Screen| screen.contents().lines().filter(|line| *line == "~").count();
    large.wait("fewer lines", |screen| (5..12).contains(&rows(screen)));
    small.wait("fewer lines", |screen| (5..12).contains(&rows(screen)));
    small.is_cut_off();
    large.wait("all lines", |screen| rows(screen) > 15);
    large.press(":q\r");
    large.at_prompt("");
}

#[test]
fn an_editor_does_not_keep_others_out() {
    let test = Test::new();
    let mut person = test.person(&["work"]);
    person.at_prompt("");
    person.press("vim a\r");
    person.wait("the editor", |screen| screen.contents().contains('~'));
    assert_eq!(test.ok(&["work", "-c", "echo 1 > b; cat b"]), "1\n");
    // From outside, while a program has the keyboard.
    test.ok(&["detach", "work", "1"]);
    person.see("Session 1 goes on");
    assert_eq!(person.leaves(), 0);
    let mut person = test.person(&["attach", "work", "1"]);
    person.wait("the editor", |screen| screen.contents().contains('~'));
    person.press("ihello\x1b:wq\r");
    person.at_prompt("");
    assert_eq!(test.ok(&["work", "-c", "cat a b"]), "hello\n1\n");
}

#[test]
fn stop_ends_all_that_runs() {
    let test = Test::new();
    let mut waits = test.person(&["work"]);
    waits.at_prompt("");
    let mut works = test.person(&["work"]);
    works.at_prompt("");
    works.press("echo x > done\r");
    works.at_prompt("");
    works.press("while :; do :; done\r");
    works.wait("the command", |screen| screen.cursor_position().1 == 0);
    assert_eq!(test.ok(&["stop", "work"]), "Ended session 1\nEnded session 2\n");
    waits.leaves();
    works.leaves();
    assert!(test.ok(&["sessions", "work"]).contains("no sessions"));
    assert_eq!(test.ok(&["work", "-c", "cat done"]), "x\n");
}

#[test]
fn the_log_says_where_it_was_typed() {
    let test = Test::new();
    let mut first = test.person(&["work"]);
    first.at_prompt("");
    let mut second = test.person(&["attach", "work"]);
    second.at_prompt("");
    let [one, two] = [&first, &second].map(|person| person.name());
    first.press("echo a\r");
    first.see("\na\n");
    first.at_prompt("");
    second.press("echo b\r");
    second.see("\nb\n");
    second.at_prompt("");
    let log = test.log(1);
    assert!(log.contains(&format!("\t{one}\techo a\t0")), "{log}");
    assert!(log.contains(&format!("\t{two}\techo b\t0")), "{log}");
}

#[test]
fn programs_cannot_control_the_terminal() {
    let test = Test::new();
    let mut person = test.person(&["work"]);
    person.at_prompt("");
    // A title, the clipboard, a question that the terminal would answer.
    person.press("printf '\\e]0;TITLE\\a\\e]52;c;eA==\\a\\e[c\\e[6n\\e[31mred\\e[0m\\n'\r");
    person.wait("the output", |screen| screen.contents().lines().any(|line| line == "red"));
    person.at_prompt("");
    let all = text(&person.received);
    assert!(!all.contains("\x1b]") && !all.contains("\x1b[c") && !all.contains("\x1b[6n"));
    assert!(all.contains("\x1b[31m"));
}

#[test]
fn long_output_stays_where_one_can_scroll_to() {
    let test = Test::new();
    let mut person = test.person(&["work"]);
    person.at_prompt("");
    person.press("for ((i = 1000; i < 1400; i++)); do echo \"n$i\"; done\r");
    person.see("n1399");
    person.at_prompt("");
    let lines = person.history();
    let numbers: Vec<&String> = lines.iter().filter(|line| line.starts_with("n1")).collect();
    let expected: Vec<String> = (1000..1400).map(|i| format!("n{i}")).collect();
    assert_eq!(numbers, expected.iter().collect::<Vec<_>>());
}

#[test]
fn only_the_user_can_open_the_socket() {
    let test = Test::new();
    let mut person = test.person(&["work"]);
    person.at_prompt("");
    // The folder for sockets is the one for data here.
    let socket = std::fs::read_dir(test.0.path().join("cellsh"))
        .unwrap()
        .flatten()
        .find(|entry| entry.file_name().to_str().unwrap().ends_with("-1"))
        .unwrap();
    assert_eq!(socket.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    // Others cannot even look into it.
    let folder = test.0.path().join("cellsh");
    assert_eq!(folder.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    let error = text(&test.run(&["detach", "work", "1"]).stderr);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(error.contains("only you can open"), "{error}");
}
