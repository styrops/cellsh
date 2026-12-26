//! Banks in a cell, checked with real git. `make test` builds
//! cellsh first.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const PUBLISHER: &str = "16279109b7e4a5bb2e003d185777aa4266b82edfb221dbe0ca73992a68dc8543";

struct Test(TempDir);

fn release(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bank/tests/conformance").join(name);
    path.to_str().unwrap().to_string()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl Test {
    fn new() -> Self {
        let test = Test(tempfile::tempdir().unwrap());
        std::fs::write(test.path("key"), "11".repeat(32)).unwrap();
        test
    }

    /// With the bank `rich` opened into the folder `kb`.
    fn opened() -> Self {
        let test = Test::new();
        test.ok(&["bank", "open", &release("rich-1.0.0.bank"), "kb"]);
        test
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CELLSH", "run the tests with `make test`"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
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

    /// Runs a command with the folder `kb` mounted.
    fn edit(&self, command: &str) -> String {
        self.ok(&["--mount", "kb:/kb", "-c", command])
    }

    fn git(&self, args: &[&str]) -> String {
        let mut command = Command::new("git");
        command.args(["-c", "user.name=t", "-c", "user.email=t@localhost", "-C", "kb"]).args(args);
        let output = command.current_dir(&self.0).output().unwrap();
        assert!(output.status.success(), "git {args:?}: {}", text(&output.stderr));
        text(&output.stdout)
    }

    fn is_clean(&self) {
        assert_eq!(self.git(&["status", "--porcelain"]), "");
        self.git(&["fsck", "--strict", "--full"]);
    }
}

#[test]
fn a_bank_can_be_read_but_not_changed() {
    let test = Test::new();
    let bank = format!("{}:/kb", release("rich-1.0.0.bank"));
    let run = |command: &str| {
        let output = test.run(&["--mount", &bank, "-c", command]);
        (output.status.code().unwrap(), text(&output.stdout), text(&output.stderr))
    };
    assert_eq!(run("cd /kb; ls bank.yaml; grep -c okf_version index.md").1, "bank.yaml\n1\n");
    assert_eq!(run("find /kb -type f | while read x; do echo x; done | grep -c x").1, "27\n");
    for command in [
        "echo x > /kb/new",
        "echo x > /kb/bank.yaml",
        "echo x >> /kb/bank.yaml",
        "mkdir /kb/new",
        "rm -f /kb/bank.yaml",
        "rm -r /kb/sources",
        "find /kb -name index.md -delete",
    ] {
        let (code, _, errors) = run(command);
        assert_ne!(code, 0, "{command}");
        assert!(errors.contains("Read-only file system"), "{command}: {errors}");
    }
    let before = run("find /kb; cat /kb/bank.yaml").1;
    assert_eq!(run("rm -rf /kb 2> /tmp/x; find /kb; cat /kb/bank.yaml").1, before);
    assert_eq!(run("[ -w /kb/bank.yaml ] || echo no; [ -w /home ] && echo yes").1, "no\nyes\n");
}

#[test]
fn a_bank_that_was_changed_is_not_mounted() {
    let test = Test::new();
    for name in ["bundle-byte-flipped.bank", "foreign-signature.bank", "manifest-edited.bank"] {
        let output = test.run(&["--mount", &format!("{}:/kb", release(name)), "-c", "echo ran"]);
        assert_eq!((output.status.code(), text(&output.stdout)), (Some(2), String::new()), "{name}");
        test.fails(&["bank", "open", &release(name), "kb"]);
        assert!(!test.path("kb").exists());
    }
}

#[test]
fn an_encrypted_bank_needs_its_passphrase() {
    let test = Test::new();
    let bank = format!("{}:/kb", release("encrypted-1.0.0.bank"));
    std::fs::write(test.path("right"), "conformance\n").unwrap();
    std::fs::write(test.path("wrong"), "guess\n").unwrap();
    let args = |file| ["--passphrase-file", file, "--mount", &bank, "-c", "ls /kb/bank.yaml"];
    assert_eq!(test.ok(&args("right")), "/kb/bank.yaml\n");
    assert!(test.fails(&args("wrong")).contains("cannot decrypt"));
}

#[test]
fn only_accepted_publishers() {
    let test = Test::new();
    let bank = release("valid-1.0.0.bank");
    test.ok(&["bank", "show", &bank, "--publisher", PUBLISHER]);
    assert!(test.fails(&["bank", "show", &bank, "--publisher", "00"]).contains("not an accepted publisher"));
}

#[test]
fn each_command_that_changes_files_is_a_commit() {
    let test = Test::opened();
    test.is_clean();
    assert_eq!(test.git(&["log", "--format=%s"]).lines().count(), 1);

    std::fs::write(
        test.path("script.sh"),
        "cd /kb\necho one > one.txt\ncat one.txt\nmkdir -p a/b\nfor i in 1 2 3; do echo $i > a/b/$i; done\n\
         echo one > one.txt\nrm -r a\necho two >> one.txt; echo x > other\n./tool.sh\n",
    )
    .unwrap();
    std::fs::write(test.path("kb/tool.sh"), "echo a > /kb/from-tool\necho b >> /kb/from-tool\n").unwrap();
    test.git(&["add", "."]);
    test.git(&["commit", "-qm", "tool"]);
    test.ok(&["--mount", "kb:/kb", "script.sh"]);
    let log = test.git(&["log", "--format=%s", "--reverse"]);
    let commands = [
        "tool",
        "echo one > one.txt",
        "for i in 1 2 3; do echo $i > a/b/$i; done",
        "rm -r a",
        "echo two >> one.txt; echo x > other",
        "./tool.sh",
    ];
    assert_eq!(log.lines().skip(1).collect::<Vec<_>>(), commands);
    test.is_clean();
    assert_eq!(std::fs::read_to_string(test.path("kb/one.txt")).unwrap(), "one\ntwo\n");
    assert_eq!(std::fs::read_to_string(test.path("kb/from-tool")).unwrap(), "a\nb\n");
    assert!(!test.path("kb/a").exists());
    assert_eq!(test.git(&["show", "HEAD~3:a/b/2"]), "2\n");
}

#[test]
fn a_folder_can_take_the_place_of_a_file_and_back() {
    let test = Test::opened();
    test.edit("cd /kb; echo x > thing");
    test.edit("cd /kb; rm thing; mkdir thing; echo y > thing/inside");
    test.is_clean();
    assert_eq!(std::fs::read_to_string(test.path("kb/thing/inside")).unwrap(), "y\n");
    test.edit("cd /kb; rm -r thing; echo z > thing");
    test.is_clean();
    assert_eq!(std::fs::read_to_string(test.path("kb/thing")).unwrap(), "z\n");
}

#[test]
fn it_reads_what_git_has_packed() {
    let test = Test::opened();
    for i in 0..20 {
        test.edit(&format!("echo {i} >> /kb/numbers"));
    }
    test.git(&["gc", "-q", "--aggressive", "--prune=now"]);
    assert!(!test.path("kb/.git/refs/heads/main").exists());
    test.edit("echo last >> /kb/numbers");
    test.is_clean();
    assert_eq!(test.git(&["log", "--format=%s"]).lines().count(), 22);
    assert_eq!(test.git(&["show", "HEAD:numbers"]).lines().count(), 21);
}

#[test]
fn work_of_others_is_never_overwritten() {
    let test = Test::opened();
    // Changes that are not committed.
    std::fs::write(test.path("kb/mine"), "mine").unwrap();
    assert!(test.fails(&["--mount", "kb:/kb", "-c", ":"]).contains("Commit them with git first"));
    std::fs::remove_file(test.path("kb/mine")).unwrap();

    // Another program at work.
    std::fs::write(test.path("kb/.git/index.lock"), "").unwrap();
    let error = test.fails(&["--mount", "kb:/kb", "-c", "echo x > /kb/x"]);
    assert!(error.contains("not saved: another program is using it"), "{error}");
    assert!(test.path("kb/.git/index.lock").exists() && !test.path("kb/x").exists());
    std::fs::remove_file(test.path("kb/.git/index.lock")).unwrap();

    // A change while the cell runs. It reads its input after mounting.
    let during = |change: &dyn Fn()| {
        use std::io::{BufRead, BufReader, Write};
        use std::process::Stdio;
        let mut child = Command::new(env!("CELLSH"))
            .args(["--mount", "kb:/kb", "-c", "echo ready; read x; echo cell > /kb/bank.yaml"])
            .current_dir(&test.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.as_mut().unwrap()).read_line(&mut line).unwrap();
        change();
        child.stdin.as_mut().unwrap().write_all(b"go\n").unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        text(&output.stderr)
    };
    let error = during(&|| std::fs::write(test.path("kb/bank.yaml"), "outside").unwrap());
    assert!(error.contains("was changed by another program"), "{error}");
    assert_eq!(std::fs::read_to_string(test.path("kb/bank.yaml")).unwrap(), "outside");
    test.git(&["checkout", "-q", "bank.yaml"]);
    let error = during(&|| {
        test.git(&["commit", "-q", "--allow-empty", "-m", "outside"]);
    });
    assert!(error.contains("another program made a commit"), "{error}");
    test.is_clean();
}

#[test]
#[cfg(unix)]
fn links_do_not_lead_out_of_the_folder() {
    let test = Test::opened();
    std::fs::create_dir(test.path("secret")).unwrap();
    std::fs::write(test.path("secret/file"), "secret").unwrap();
    std::os::unix::fs::symlink(test.path("secret"), test.path("kb/link")).unwrap();
    test.git(&["add", "."]);
    test.git(&["commit", "-qm", "link"]);
    assert!(test.fails(&["--mount", "kb:/kb", "-c", "ls /kb"]).contains("not an ordinary file"));
}

#[test]
fn an_edited_bank_can_be_released() {
    let test = Test::opened();
    let export = |file: &str, version: &str| {
        let args = ["bank", "export", "kb", file, "--version", version, "--key", "key"];
        test.run(&args)
    };
    assert!(text(&export("same.bank", "1.0.0").stderr).contains("was released before"));
    test.edit("printf -- '---\\ntype: Note\\n---\\nNew.\\n' > /kb/note.md");
    assert!(export("new.bank", "1.1.0").status.success());
    assert!(text(&export("again.bank", "1.1.0").stderr).contains("was released before"));
    assert!(!test.path("again.bank").exists());
    assert!(text(&export("new.bank", "1.2.0").stderr).contains("exists"));
    test.is_clean();

    let shown = test.ok(&["bank", "show", "new.bank"]);
    assert!(shown.contains("1.1.0") && shown.contains(PUBLISHER), "{shown}");
    let read = ["--mount", "new.bank:/kb", "-c", "head -n 4 /kb/note.md; grep ^version: /kb/bank.yaml"];
    assert_eq!(test.ok(&read), "---\ntype: Note\n---\nNew.\nversion: '1.1.0'\n");
    test.ok(&["bank", "open", "new.bank", "copy"]);

    // A bank that breaks the rules is not released.
    test.edit("echo no front matter > /kb/bad.md");
    assert!(text(&export("bad.bank", "1.2.0").stderr).contains("bad.md"));
    assert!(!test.path("bad.bank").exists());

    std::fs::write(test.path("pass"), "secret").unwrap();
    test.edit("rm /kb/bad.md");
    let args = ["bank", "export", "kb", "e.bank", "--version", "2.0.0", "--key", "key"];
    test.ok(&[&args[..], &["--encrypt", "--passphrase-file", "pass"]].concat());
    assert!(test.fails(&["bank", "show", "e.bank"]).contains("passphrase"));
    assert!(test.ok(&["bank", "show", "e.bank", "--passphrase-file", "pass"]).contains("2.0.0"));
}

#[test]
fn a_new_key_is_kept_private() {
    let test = Test::opened();
    let shown = test.ok(&["bank", "new-key", "mine"]);
    let publisher = shown.split_whitespace().last().unwrap();
    test.ok(&["bank", "export", "kb", "a.bank", "--version", "9.0.0", "--key", "mine"]);
    test.ok(&["bank", "show", "a.bank", "--publisher", publisher]);
    assert!(test.fails(&["bank", "new-key", "mine"]).contains("exists"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(test.path("mine")).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn a_cell_can_start_from_a_bank() {
    let test = Test::opened();
    let programs = Path::new(env!("CELLSH")).with_file_name("programs");
    std::fs::create_dir_all(test.path("kb/bin")).unwrap();
    for name in ["ls", "echo", "rm"] {
        std::fs::write(
            test.path("kb/bin").join(name),
            std::fs::read(programs.join(format!("{name}.wasm"))).unwrap(),
        )
        .unwrap();
    }
    std::fs::create_dir_all(test.path("kb/home")).unwrap();
    std::fs::write(test.path("kb/home/check.sh"), "echo checked\n").unwrap();
    test.git(&["add", "."]);
    test.git(&["commit", "-qm", "programs"]);
    test.ok(&["bank", "export", "kb", "root.bank", "--version", "3.0.0", "--key", "key"]);

    assert!(test.fails(&["--root", "root.bank", "-c", ":"]).contains("--publisher"));
    assert!(test.fails(&["--root", "root.bank", "--publisher", "00", "-c", ":"]).contains("not an accepted"));
    let run = |command: &str| {
        let output = test.run(&["--root", "root.bank", "--publisher", PUBLISHER, "-c", command]);
        text(&output.stdout) + &text(&output.stderr)
    };
    assert_eq!(run("ls /bin; ./check.sh; echo new > file; ls"), "echo\nls\nrm\nchecked\ncheck.sh\nfile\n");
    assert!(run("cat file").contains("command not found"));
    assert!(run("rm /bin/ls").contains("Read-only file system"));
    assert!(run("echo x > /bin/ls").contains("Read-only file system"));
    assert!(run("echo x > /new").contains("Read-only file system"));
}

#[test]
fn the_programs_of_cellsh_make_a_root() {
    let test = Test::new();
    let cellsh = Path::new(env!("CELLSH"));
    std::fs::create_dir(test.path("programs")).unwrap();
    // By another process. A program that this one has open for writing cannot
    // run, and the tests beside this one pass on what is open.
    assert!(Command::new("cp").arg(cellsh).arg(test.path("cellsh")).status().unwrap().success());
    for entry in std::fs::read_dir(cellsh.with_file_name("programs")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), test.path("programs").join(entry.file_name())).unwrap();
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../root/build.sh");
    let build = |key: &str, output: &str| {
        let mut command = Command::new(&script);
        let result = command.args(["./cellsh", key, "1.0.0", output]).current_dir(&test.0).output().unwrap();
        (result.status.success(), text(&result.stdout) + &text(&result.stderr))
    };
    let (made, shown) = build("key", "root.bank");
    assert!(made && !shown.contains("new key") && shown.contains(PUBLISHER), "{shown}");
    let (made, shown) = build("key", "root.bank");
    assert!(made && shown.contains("is up to date"), "{shown}");

    // A key is made once, and then used again.
    let key = || std::fs::read(test.path("new/folder/key")).unwrap();
    let (made, shown) = build("new/folder/key", "other.bank");
    assert!(made && shown.contains("Made a new key"), "{shown}");
    let first = key();
    let (made, shown) = build("new/folder/key", "third.bank");
    assert!(made && !shown.contains("new key") && key() == first, "{shown}");

    let run = |command: &str| test.ok(&["--root", "root.bank", "--publisher", PUBLISHER, "-c", command]);
    assert_eq!(
        run("ls /bin"),
        "cat\ncell\ncron\ndate\necho\nfind\ngrep\nhead\njournalctl\nls\nmailbox\nmkdir\nping\nrg\nrm\nsleep\nsystemctl\ntimeout\nvi\nvim\nwget\n"
    );
    let work =
        "mkdir -p a/b; echo one > a/b/c; cat a/b/c | grep -n one | head -n 1; find a -type f; rm -r a; ls";
    assert_eq!(run(work), "1:one\na/b/c\n");

    // A release that exists is never replaced.
    std::fs::write(test.path("programs/ls.wasm"), "changed").unwrap();
    let before = std::fs::read(test.path("root.bank")).unwrap();
    let (made, shown) = build("key", "root.bank");
    assert!(!made && shown.contains("Give a new version"), "{shown}");
    assert_eq!(std::fs::read(test.path("root.bank")).unwrap(), before);
}

#[test]
fn mounts_do_not_overlap() {
    let test = Test::opened();
    let bank = release("valid-1.0.0.bank");
    let inside = ["--mount", "kb:/kb", "--mount", &format!("{bank}:/kb/other"), "-c", ":"];
    assert!(test.fails(&inside).contains("is inside /kb"));
    let same = ["--mount", "kb:/kb", "--mount", &format!("{bank}:/kb"), "-c", ":"];
    assert!(test.fails(&same).contains("not empty"));
    assert!(test.fails(&["--mount", "kb:/bin", "-c", ":"]).contains("not empty"));
}
