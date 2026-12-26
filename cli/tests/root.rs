//! What comes with cellsh, and what happens to cells when it is another
//! cellsh. The tests have a copy of it that they can change.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

struct Test(TempDir);

impl Test {
    fn new() -> Self {
        let test = Test(tempfile::tempdir().unwrap());
        let built = PathBuf::from(env!("CELLSH", "run the tests with `make test`"));
        std::fs::create_dir_all(test.path("bin/programs")).unwrap();
        std::fs::copy(&built, test.path("bin/cellsh")).unwrap();
        for program in std::fs::read_dir(built.with_file_name("programs")).unwrap().flatten() {
            std::fs::copy(program.path(), test.path("bin/programs").join(program.file_name())).unwrap();
        }
        std::os::unix::fs::symlink(built.with_file_name("compiled"), test.path("bin/compiled")).unwrap();
        test.ok(&["new", "work"]);
        test
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    /// Gives what it says, and if that went well.
    fn run(&self, args: &[&str]) -> (String, bool) {
        let mut command = Command::new(self.path("bin/cellsh"));
        command.args(args).env("XDG_DATA_HOME", self.0.path()).env("XDG_RUNTIME_DIR", self.0.path());
        let output = command.stdin(Stdio::null()).output().unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (text(&output.stdout) + &text(&output.stderr), output.status.success())
    }

    fn ok(&self, args: &[&str]) -> String {
        let (said, is_well) = self.run(args);
        assert!(is_well, "{args:?}: {said}");
        said
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        self.run(&["stop", "work"]);
    }
}

#[test]
fn rules_that_come_with_a_program_count_when_a_person_says_so() {
    let test = Test::new();
    std::fs::write(test.path("bin/programs/wget.rules"), "allow GET cluster /pods\n").unwrap();
    let add = ["rules", "add", "work", "wget"];
    // They speak of something that only the person knows.
    let said = test.ok(&add);
    assert!(said.contains("do not fit here yet") && said.contains("no site \"cluster\""), "{said}");
    let folder = test.path("cellsh/cells/work/rules");
    std::fs::write(folder.join("common.rules"), "site cluster http://127.0.0.1:1\n  local\n").unwrap();
    test.ok(&["rules", "apply", "work"]);
    let said = test.ok(&add);
    assert!(said.contains("GET http://127.0.0.1:1/pods") && said.contains("They do not count"), "{said}");
    let get = ["work", "-c", "wget -q http://127.0.0.1:1/pods"];
    assert!(test.run(&get).0.contains("not allowed"));
    test.ok(&["rules", "add", "work", "wget", "--yes"]);
    assert!(test.run(&get).0.contains("no answer"), "{}", test.run(&get).0);
    // What the person changed stays.
    std::fs::write(folder.join("wget.rules"), "allow GET cluster /nodes\n").unwrap();
    assert!(test.ok(&["rules", "add", "work", "wget", "--yes"]).contains("stay as they are"));
    assert_eq!(std::fs::read_to_string(folder.join("wget.rules")).unwrap(), "allow GET cluster /nodes\n");
    for wrong in ["ls", "nothing", "../wget"] {
        assert!(!test.run(&["rules", "add", "work", wrong]).1, "{wrong}");
    }
}

#[test]
fn services_go_on_when_cellsh_is_replaced() {
    let test = Test::new();
    test.ok(&[
        "work",
        "-c",
        "mkdir -p /etc/systemd/system; printf '[Service]\\nExecStart=echo x >> /starts; sleep 1; exit 1\\n\
         Restart=always\\nRestartSec=1\\n' > /etc/systemd/system/a.service; systemctl start a",
    ]);
    // As an update does.
    std::fs::copy(test.path("bin/cellsh"), test.path("bin/new")).unwrap();
    std::fs::rename(test.path("bin/new"), test.path("bin/cellsh")).unwrap();
    let start = Instant::now();
    while test.ok(&["work", "-c", "cat /starts"]).lines().count() < 3 {
        assert!(start.elapsed() < Duration::from_secs(20), "{}", test.ok(&["services", "work", "log", "a"]));
        std::thread::sleep(Duration::from_millis(100));
    }
}
