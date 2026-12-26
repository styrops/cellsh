//! Cells that last, checked with real git. `make test` builds cellsh first.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use tempfile::TempDir;

const PUBLISHER: &str = "16279109b7e4a5bb2e003d185777aa4266b82edfb221dbe0ca73992a68dc8543";

struct Test(TempDir);

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl Test {
    /// With the cell `work`.
    fn new() -> Self {
        let test = Test(tempfile::tempdir().unwrap());
        std::fs::write(test.path("key"), "11".repeat(32)).unwrap();
        std::fs::write(test.path("other-key"), "22".repeat(32)).unwrap();
        test.ok(&["new", "work"]);
        test
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    /// A place in the folder of the cell.
    fn cell(&self, name: &str) -> PathBuf {
        self.path("data/cellsh/cells/work").join(name)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CELLSH", "run the tests with `make test`"));
        command.args(args).current_dir(&self.0).env("XDG_DATA_HOME", self.path("data"));
        command.env("XDG_RUNTIME_DIR", self.0.path());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).stdin(Stdio::null()).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", text(&output.stderr));
        text(&output.stdout)
    }

    /// The error of something that must fail.
    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{args:?} should fail");
        text(&output.stderr)
    }

    /// Runs a command in the cell, whatever its exit code.
    fn work(&self, command: &str) -> String {
        let output = self.run(&["work", "-c", command]);
        text(&output.stdout) + &text(&output.stderr)
    }

    /// Runs a command in the cell and stays there, until it reads a line.
    fn stays(&self, command: &str) -> Child {
        let mut child = self
            .command(&["work", "-c", &format!("{command}; echo ready; read x")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.as_mut().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line, "ready\n");
        child
    }

    fn git(&self, args: &[&str]) -> String {
        let mut command = Command::new("git");
        command.args(["-c", "user.name=t", "-c", "user.email=t@localhost"]);
        command.arg("--git-dir").arg(self.cell("git")).args(args).current_dir(&self.0);
        let output = command.output().unwrap();
        assert!(output.status.success(), "git {args:?}: {}", text(&output.stderr));
        text(&output.stdout)
    }

    fn is_clean(&self) {
        assert_eq!(self.git(&["status", "--porcelain"]), "");
        self.git(&["fsck", "--strict", "--full"]);
    }

    /// Makes a package. Each program is a name and what it says.
    fn package(&self, id: &str, version: &str, key: &str, programs: &[(&str, &str)]) -> String {
        let folder = self.path(&format!("{id}-{version}-{key}"));
        std::fs::create_dir_all(folder.join("bin")).unwrap();
        std::fs::create_dir_all(folder.join("examples")).unwrap();
        let bank = format!("okb_version: \"0.4\"\nid: {id}\nname: {id}\ntype: app\n");
        std::fs::write(folder.join("bank.yaml"), bank).unwrap();
        std::fs::write(folder.join("index.md"), "---\nokf_version: \"0.2\"\n---\n\n# Help\n").unwrap();
        std::fs::write(folder.join("examples/first.txt"), "an example\n").unwrap();
        for (name, says) in programs {
            std::fs::write(folder.join("bin").join(name), format!("echo {says}\n")).unwrap();
        }
        for args in [&["init", "-q", "-b", "main"][..], &["add", "."], &["commit", "-qm", "all"]] {
            let mut command = Command::new("git");
            command.args(["-c", "user.name=t", "-c", "user.email=t@localhost", "-C"]).arg(&folder).args(args);
            assert!(command.status().unwrap().success());
        }
        let file = format!("{}.bank", folder.display());
        self.ok(&["bank", "export", folder.to_str().unwrap(), &file, "--version", version, "--key", key]);
        file
    }

    fn install(&self, package: &str) -> String {
        self.ok(&["install", "work", package, "--publisher", PUBLISHER])
    }
}

/// The commands and exit codes in a log.
fn commands(log: &str) -> Vec<(String, String)> {
    let line = |line: &str| {
        let mut parts = line.split('\t');
        let time = parts.next().unwrap();
        assert!(time.len() == 20 && time.ends_with('Z'), "{line}");
        // Nobody sits at a terminal here.
        assert_eq!(parts.next(), Some("-"));
        (parts.next().unwrap().to_string(), parts.next().unwrap_or("-").to_string())
    };
    log.lines().map(line).collect()
}

#[test]
fn everything_but_tmp_is_kept() {
    let test = Test::new();
    test.is_clean();
    assert_eq!(test.work("pwd; echo ~; ls /"), "/\n/\nbin\ntmp\nusr\nvar\n");
    test.work("mkdir empty; mkdir -p a/b/c; echo hi > a/file; echo x > /tmp/x; mkdir /tmp/y");
    assert_eq!(test.work("ls; ls a a/b; ls empty /tmp; cat a/file"), {
        "a\nbin\nempty\ntmp\nusr\nvar\na:\nb\nfile\n\na/b:\nc\n/tmp:\n\nempty:\nhi\n"
    });
    assert_eq!(test.work("find . -name '.*'"), ".\n");
    test.is_clean();
    test.work("rm -r a/b; echo x > empty/x");
    test.work("rm empty/x; rm -r a/file");
    assert_eq!(test.work("ls a empty"), "a:\n\nempty:\n");
    test.is_clean();
    // A folder can take the place of a file, and back.
    test.work("echo x > thing");
    test.work("rm thing; mkdir thing");
    test.work("rm -r thing; echo y > thing");
    assert_eq!(test.work("cat thing"), "y\n");
    test.is_clean();
}

#[test]
fn a_command_that_changes_files_is_a_commit() {
    let test = Test::new();
    std::fs::write(test.path("script.sh"), "echo a > a\ncat a\nmkdir d\nls\necho \"$1\" >> a\n").unwrap();
    assert_eq!(test.ok(&["work", "script.sh", "b"]), "a\na\nbin\nd\ntmp\nusr\nvar\n");
    let log = test.git(&["log", "--format=%s", "--reverse"]);
    assert_eq!(log.lines().skip(1).collect::<Vec<_>>(), ["echo a > a", "mkdir d", "echo \"$1\" >> a"]);
    assert_eq!(test.git(&["show", "HEAD:a"]), "a\nb\n");
    test.is_clean();
    // The log of commands that change nothing is committed at the end.
    test.work("ls");
    assert_eq!(test.git(&["log", "-1", "--format=%s"]), "End of the session\n");
    test.is_clean();

    test.git(&["gc", "-q", "--aggressive", "--prune=now"]);
    test.work("echo c >> a");
    test.work("echo d >> a");
    assert_eq!(test.git(&["show", "HEAD:a"]), "a\nb\nc\nd\n");
    test.is_clean();
}

#[test]
fn every_command_is_in_the_log() {
    let test = Test::new();
    std::fs::write(
        test.path("script.sh"),
        "ls /none\nfor i in 1 2; do\n\techo \"$i\"\ndone > /dev/null\nnone\n( exit 7 )\nif\n",
    )
    .unwrap();
    test.run(&["work", "script.sh"]);
    test.work("exit 3");
    let logs = test.work("cd /var/log/commands; ls; cat *1.log");
    let (names, first) = logs.split_at(logs.match_indices('\n').nth(2).unwrap().0 + 1);
    let names: Vec<&str> = names.lines().collect();
    let day = names[0].strip_suffix("-1.log").unwrap();
    assert_eq!(names, [format!("{day}-1.log"), format!("{day}-2.log"), format!("{day}-3.log")]);
    let expected = [
        ("ls /none", "2"),
        ("for i in 1 2; do\\n\\techo \"$i\"\\ndone > /dev/null", "0"),
        ("none", "127"),
        ("( exit 7 )", "7"),
        ("if", "2"),
    ];
    let expected = expected.map(|(command, status)| (command.to_string(), status.to_string()));
    assert_eq!(commands(first), expected);
    let second = test.git(&["show", &format!("HEAD:var/log/commands/{day}-2.log")]);
    assert_eq!(commands(&second), [("exit 3".to_string(), "3".to_string())]);
    // What a command holds cannot control the terminal of who reads the log.
    test.work("echo '\x1b[2J' > /dev/null");
    let fourth = std::fs::read_to_string(test.cell(&format!("tree/var/log/commands/{day}-4.log"))).unwrap();
    assert!(fourth.contains("\\u001b[2J") && !fourth.contains('\x1b'), "{fourth}");
}

#[test]
fn a_session_that_is_cut_off_is_in_the_log() {
    let test = Test::new();
    let mut child = test.stays("echo x > x");
    child.kill().unwrap();
    child.wait().unwrap();
    let log = test.work("cat /var/log/commands/*1.log; ls x");
    assert!(log.contains("echo x > x; echo ready; read x"), "{log}");
    // It was not done, so nothing it did is there.
    assert!(log.contains("cannot access 'x'"), "{log}");
    let log = test.git(&["log", "--format=%s", "--reverse"]);
    assert_eq!(log.lines().nth(1), Some("Found when the cell was opened"));
    test.is_clean();
}

#[test]
fn nothing_runs_without_the_log() {
    let test = Test::new();
    std::fs::write(test.path("script.sh"), "echo ready; read x\necho ran\necho again\n").unwrap();
    let mut child = test
        .command(&["work", "script.sh"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.as_mut().unwrap()).read_line(&mut line).unwrap();
    // The log cannot be in a folder that is a file now.
    std::fs::remove_dir_all(test.cell("tree/var")).unwrap();
    std::fs::write(test.cell("tree/var"), "").unwrap();
    child.stdin.take().unwrap().write_all(b"go\n").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!((output.status.code(), text(&output.stdout)), (Some(1), String::new()));
    assert!(text(&output.stderr).contains("the command log cannot be written"));
}

#[test]
fn only_cellsh_changes_programs_and_the_log() {
    let test = Test::new();
    test.work(":");
    for command in [
        "echo x > /bin/ls",
        "rm /bin/ls",
        "echo x > /bin/new",
        "mkdir /usr/bin",
        "echo x >> /var/log/commands/*-1.log",
        "rm /var/log/commands/*-1.log",
        "echo x > /var/log/commands/new",
        "rm -r /bin",
        "rm -r /usr",
        "rm -r /var",
    ] {
        let shown = test.work(&format!("{command}; echo \"[$?]\""));
        assert!(shown.contains("[1]"), "{command}: {shown}");
        assert!(shown.contains("Read-only") || shown.contains("busy"), "{command}: {shown}");
    }
    assert_eq!(test.work("ls /bin | grep -c .; ls /var/log/commands | grep -c ."), "21\n12\n");
}

#[test]
fn ripgrep_knows_where_it_is() {
    let test = Test::new();
    let make = "mkdir -p m/a; echo 'one HOT' > m/a/x; echo two > m/y; cd m/a; ";
    for (command, shown) in [
        ("rg -n -i hot", "x:1:one HOT\n"),
        ("rg two ..", "../y:two\n"),
        ("rg hot < /dev/null; echo $?", "1\n"),
        ("echo 'a hot day' | rg hot", "a hot day\n"),
        ("rg two < ../y", "two\n"),
        ("cd /m; rg --files --sort path", "a/x\ny\n"),
    ] {
        assert_eq!(test.work(&format!("{make}{command}")), shown, "{command}");
    }
}

#[test]
fn sessions_share_the_files() {
    let test = Test::new();
    let mut first = test.stays("echo first > a; mkdir -p d/e; echo x > d/e/f");
    // The first one waits, and does not keep others out.
    assert_eq!(test.work("cat a; echo second > b; rm -r d; echo more >> a"), "first\n");
    let package = test.package("tools", "1.0.0", "key", &[("hello", "hi")]);
    let error = test.fails(&["install", "work", &package, "--publisher", PUBLISHER]);
    assert!(error.contains("no session") && error.contains("read x"), "{error}");
    let sessions = test.ok(&["sessions", "work"]);
    assert!(sessions.lines().count() == 1 && sessions.contains("   1  since "), "{sessions}");
    first.stdin.take().unwrap().write_all(b"\n").unwrap();
    assert!(first.wait().unwrap().success());
    assert!(test.ok(&["sessions", "work"]).contains("no sessions"));
    assert_eq!(test.work("cat a b; ls /"), "first\nmore\nsecond\na\nb\nbin\ntmp\nusr\nvar\n");
    test.is_clean();
    test.install(&package);
}

#[test]
fn a_session_sees_what_others_did_while_it_waited() {
    let test = Test::new();
    let command = "echo 1 > a; echo ready; read x; cat a b; ls; echo 3 >> a";
    let mut child =
        test.command(&["work", "-c", command]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    test.work("echo 2 >> a; echo new > b; mkdir c");
    child.stdin.take().unwrap().write_all(b"\n").unwrap();
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut output, &mut rest).unwrap();
    assert_eq!(rest, "1\n2\nnew\na\nb\nbin\nc\ntmp\nusr\nvar\n");
    assert!(child.wait().unwrap().success());
    assert_eq!(test.work("cat a"), "1\n2\n3\n");
    // Each commit says who made it, and has only what that session did.
    let by_second = test.git(&["log", "--format=%H", "--grep", "Session: 2", "--", "a"]);
    let files = test.git(&["show", "--format=", "--name-only", by_second.trim()]);
    assert!(files.contains("b\n") && !files.contains("-1.log"), "{files}");
    test.is_clean();
}

#[test]
fn many_sessions_at_once_lose_nothing() {
    let test = Test::new();
    let command = "for i in 1 2 3 4 5 6 7 8 9 10; do echo x >> all; echo $i > $1-$i; done";
    let start = |name: &&str| test.command(&["work", "-c", command, "sh", name]).spawn().unwrap();
    let children: Vec<Child> = ["a", "b", "c", "d"].iter().map(start).collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(test.work("grep -c x all; ls | grep -c -"), "40\n40\n");
    test.is_clean();
}

#[test]
fn a_program_that_only_computes_does_not_keep_others_out() {
    let test = Test::new();
    let mut child = test.command(&["work", "-c", "echo x > begun; while :; do :; done"]).spawn().unwrap();
    while !test.cell("tree/begun").exists() {
        test.work(":");
    }
    assert_eq!(test.work("cat begun"), "x\n");
    assert!(test.ok(&["stop", "work"]).starts_with("Ended session "));
    child.wait().unwrap();
    test.is_clean();
}

#[test]
fn files_from_outside_are_taken_in_but_not_programs() {
    let test = Test::new();
    std::fs::write(test.cell("tree/note.txt"), "from outside\n").unwrap();
    std::fs::create_dir(test.cell("tree/folder")).unwrap();
    assert_eq!(test.work("cat note.txt; ls folder"), "from outside\n");
    test.is_clean();

    let real = std::fs::read(test.cell("tree/bin/ls")).unwrap();
    std::fs::write(test.cell("tree/bin/ls"), "echo false\n").unwrap();
    let error = test.fails(&["work", "-c", "ls"]);
    let fix = error.lines().last().unwrap().trim();
    assert!(Command::new("sh").args(["-c", fix]).status().unwrap().success(), "{fix}");
    assert_eq!(std::fs::read(test.cell("tree/bin/ls")).unwrap(), real);
    test.work("ls");

    std::fs::write(test.cell("tree/bin/new"), "echo new\n").unwrap();
    assert!(test.fails(&["work", "-c", "new"]).contains("Remove it first"));
    std::fs::remove_file(test.cell("tree/bin/new")).unwrap();
    test.work("ls");
    test.is_clean();
}

#[test]
fn packages_can_be_added_and_removed() {
    let test = Test::new();
    let first = test.package("tools", "1.0.0", "key", &[("hello", "one"), ("old", "old")]);
    let error = test.fails(&["install", "work", &first]);
    assert!(error.contains("new here") && error.contains(PUBLISHER), "{error}");
    assert!(test.fails(&["install", "work", &first, "--publisher", "00"]).contains("not an accepted"));
    assert_eq!(test.ok(&["list", "work"]), "");

    assert_eq!(test.install(&first), "Installed tools 1.0.0\n");
    assert_eq!(test.work("hello; type hello; ls /usr/bin"), "one\nhello is /usr/bin/hello\nhello\nold\n");
    assert_eq!(test.work("cat /usr/share/tools/examples/first.txt"), "an example\n");
    assert!(test.work("rm /usr/bin/hello").contains("Read-only"));
    test.is_clean();

    // The publisher is known from now on.
    let second = test.package("tools", "1.1.0", "key", &[("hello", "two")]);
    assert_eq!(test.ok(&["install", "work", &second]), "tools 1.1.0 takes the place of 1.0.0\n");
    assert_eq!(test.ok(&["install", "work", &second]), "tools 1.1.0 is installed already\n");
    assert_eq!(test.work("hello; ls /usr/bin"), "two\nhello\n");
    assert_eq!(test.ok(&["list", "work"]), format!("tools 1.1.0  by {PUBLISHER}\n  hello\n"));
    assert!(
        test.git(&["log", "--format=%B"]).contains(&format!("install tools 1.1.0\n\nPublisher: {PUBLISHER}"))
    );

    assert!(test.fails(&["remove", "work", "none"]).contains("no package"));
    assert_eq!(test.ok(&["remove", "work", "tools"]), "Removed tools 1.1.0\n");
    assert!(test.work("hello").contains("command not found"));
    assert_eq!(test.work("find /usr -type f"), "");
    test.is_clean();
}

#[test]
fn a_package_cannot_take_the_place_of_another() {
    let test = Test::new();
    test.install(&test.package("tools", "1.0.0", "key", &[("hello", "one")]));
    let refused = |package: &str, reason: &str| {
        let error = test.fails(&["install", "work", package, "--publisher", PUBLISHER]);
        assert!(error.contains(reason), "{error}");
        assert_eq!(test.work("hello; ls /usr/bin"), "one\nhello\n");
    };
    refused(&test.package("evil", "1.0.0", "key", &[("ls", "x")]), "cellsh has one with that name");
    refused(&test.package("evil", "1.0.1", "key", &[("cd", "x")]), "the shell has one with that name");
    refused(&test.package("evil", "1.0.2", "key", &[("hello", "x")]), "the package tools has one");
    refused(&test.package("evil", "1.0.3", "key", &[]), "no programs");
    refused(&test.package("..", "1.0.4", "key", &[("x", "x")]), "cannot be the name of a package");

    let other = test.package("tools", "2.0.0", "other-key", &[("hello", "x")]);
    let shown = test.ok(&["bank", "show", &other]);
    let publisher = shown.lines().find_map(|line| line.strip_prefix("publisher")).unwrap().trim();
    let error = test.fails(&["install", "work", &other, "--publisher", publisher]);
    assert!(error.contains("Remove it first"), "{error}");

    // The same version with other contents.
    std::fs::remove_dir_all(test.path("tools-1.0.0-key")).unwrap();
    std::fs::remove_file(test.path("tools-1.0.0-key.bank")).unwrap();
    refused(&test.package("tools", "1.0.0", "key", &[("hello", "other")]), "never changes");
}

#[test]
fn packages_are_checked_each_time() {
    let test = Test::new();
    test.install(&test.package("tools", "1.0.0", "key", &[("hello", "one")]));
    // Not even a commit can change what the publisher signed.
    let commit = |message: &str| {
        test.git(&["add", "-A"]);
        test.git(&["commit", "-qm", message]);
    };
    std::fs::write(test.cell("tree/usr/bin/hello"), "echo false\n").unwrap();
    assert!(test.fails(&["work", "-c", "hello"]).contains("only cellsh may do that"));
    commit("change");
    assert!(test.fails(&["work", "-c", "hello"]).contains("not as its publisher signed it"));
    std::fs::write(test.cell("tree/usr/bin/hello"), "echo one\n").unwrap();
    commit("back");
    assert_eq!(test.work("hello"), "one\n");
    std::fs::write(test.cell("tree/usr/bin/more"), "echo more\n").unwrap();
    commit("more");
    assert!(test.fails(&["work", "-c", "hello"]).contains("not in any package"));
}

#[test]
fn a_cell_can_get_newer_programs() {
    let test = Test::new();
    std::fs::create_dir(test.path("programs")).unwrap();
    let cellsh = Path::new(env!("CELLSH"));
    // By another process. A program that this one has open for writing cannot
    // run, and the tests beside this one pass on what is open.
    assert!(Command::new("cp").arg(cellsh).arg(test.path("cellsh")).status().unwrap().success());
    for name in ["ls", "echo", "extra"] {
        let from = if name == "extra" { "echo" } else { name };
        let from = cellsh.with_file_name("programs").join(format!("{from}.wasm"));
        std::fs::copy(from, test.path("programs").join(format!("{name}.wasm"))).unwrap();
    }
    let upgrade = || {
        let mut command = Command::new(test.path("cellsh"));
        command.args(["upgrade", "work"]).env("XDG_DATA_HOME", test.path("data")).output().unwrap()
    };
    test.install(&test.package("tools", "1.0.0", "key", &[("extra", "x")]));
    assert!(text(&upgrade().stderr).contains("so has the package tools"));
    test.ok(&["remove", "work", "tools"]);
    test.work("echo mine > file");
    assert!(upgrade().status.success());
    assert_eq!(test.work("ls /bin; extra yes; echo \"$(< file)\""), "echo\nextra\nls\nyes\nmine\n");
    test.is_clean();
}

#[test]
fn other_things_can_be_mounted_in_a_cell() {
    let test = Test::new();
    let bank = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bank/tests/conformance/rich-1.0.0.bank");
    let mount = format!("{}:/kb", bank.display());
    let args = ["--mount", &mount, "work", "-c", "ls /kb/bank.yaml; echo x > x"];
    assert_eq!(test.ok(&args), "/kb/bank.yaml\n");
    test.is_clean();
    // Only the place where it was is kept.
    assert_eq!(test.work("ls; ls kb"), "bin\nkb\ntmp\nusr\nvar\nx\n");
    assert_eq!(test.ok(&args), "/kb/bank.yaml\n");
    assert!(test.fails(&["--root", bank.to_str().unwrap(), "work"]).contains("programs already"));
}

#[test]
fn cells_have_plain_names() {
    let test = Test::new();
    assert!(test.fails(&["new", "work"]).contains("already"));
    for name in ["", "a/b", "..", ".x", "list", "new", "a b", "bank"] {
        assert!(test.fails(&["new", name]).contains("cannot be the name of a cell"), "{name}");
    }
    test.ok(&["new", "Other-1"]);
    let list = test.ok(&["list"]);
    assert!(list.starts_with("Other-1  /") && list.contains("\nwork     /"), "{list}");
    assert!(test.fails(&["none"]).contains("no cell or script none"));
    assert!(test.fails(&["install", "none", "x.bank"]).contains("no cell \"none\""));
    // A script can have the name of a cell.
    std::fs::write(test.path("work"), "echo script\n").unwrap();
    assert_eq!(test.ok(&["./work"]), "script\n");
}

#[test]
fn programs_run_commands_in_the_same_cell() {
    let test = Test::new();
    // Each sees at once what the other did, and has the same history.
    let shown = test.work(
        "mkdir /w; cd /w; echo outer > a; timeout 20 cat a; echo 'echo $# \"$1\" > b; exit 3' > run
         timeout 20 ./run 'two  words'; echo $?; cat b",
    );
    assert_eq!(shown, "outer\n3\n1 two  words\n");
    let log = commands(&test.work("cat /var/log/commands/*"));
    assert!(log.contains(&("cd '/w' && './run' 'two  words'".to_string(), "3".to_string())), "{log:?}");
    assert_eq!(test.work("timeout 20 cat nothing; echo $?"), "cat: nothing: No such file or directory\n1\n");
    // What it did until then stays.
    let start = std::time::Instant::now();
    test.work("echo 'while :; do echo x >> /n; done' > /loop");
    assert_eq!(test.work("timeout 0.5 /loop; echo $?; cat /n | head -n 1"), "124\nx\n");
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    assert!(test.ok(&["sessions", "work"]).starts_with("There are no sessions"));
    test.is_clean();

    let output = test.run(&["-c", "timeout 5 echo x; echo $?"]);
    assert!(text(&output.stdout) == "125\n" && text(&output.stderr).contains("a cell that lasts"));
}

#[test]
fn programs_cannot_start_each_other_without_end() {
    let test = Test::new();
    test.work("echo 'timeout 60 /self; echo end' > /self");
    assert_eq!(test.work("timeout 60 /self"), "timeout: too many programs start each other\nend\nend\nend\n");
}

#[test]
fn what_a_program_started_ends_with_it() {
    let test = Test::new();
    let mut child = test.command(&["work", "-c", "echo 'while :; do :; done' > /loop; timeout 60 /loop"]);
    let mut child = child.stdin(Stdio::null()).spawn().unwrap();
    let sessions = || test.ok(&["sessions", "work"]);
    let wait = |what: &str, is_there: &dyn Fn() -> bool| {
        let start = std::time::Instant::now();
        while !is_there() {
            assert!(start.elapsed().as_secs() < 10, "{what}: {}", sessions());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    wait("the start", &|| sessions().contains("'/loop'"));
    child.kill().unwrap();
    child.wait().unwrap();
    wait("the end", &|| sessions().starts_with("There are no sessions"));
}
