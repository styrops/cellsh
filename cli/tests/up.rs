//! Several cells from one file: what `cellsh up` makes, what it leaves alone,
//! and that no secret comes into a cell.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

const CELLS: &str = "\
network: hall
cells:
  agent:
    purpose: Looks after the hall
    files:
      settings.toml: /etc/settings.toml
      notes: /notes
    rules: [wget.rules]
  pump:
    purpose: Controls the heat pump
    files:
      setpoint.sh: /setpoint.sh
      pump.sh: /pump.sh
      pump.service: /etc/systemd/system/pump.service
    services: [pump]
    rules: [common.rules, mailbox.rules]
";

const ALLOW: &str = "allow GET cell://pump/temperature
  reply
    celsius number
allow PUT cell://pump/setpoint
  body
    celsius number 15 to 25
  reply
    ok yes
";

const ACCEPT: &str = "accept PUT agent /setpoint
  body
    celsius number 15 to 25
  reply
    ok yes
  run /setpoint.sh
";

const TELL: &str = "accept GET agent /temperature
  reply
    celsius number
";

const SERVICE: &str = "[Unit]\nDescription=Tells the temperature\n[Service]\nExecStart=/pump.sh\n\
                       [Install]\nWantedBy=multi-user.target\n";

/// Says it again and again, as values are only in memory.
const PUMP: &str = "echo began\nwhile true; do mailbox set temperature '{\"celsius\":21.4}'; sleep 1; done\n";

struct Test(TempDir);

impl Test {
    /// With a hall of two cells that are not made yet.
    fn new() -> Self {
        let test = Test(tempfile::tempdir().unwrap());
        for (path, text) in [
            ("cells.yaml", CELLS),
            ("agent/settings.toml", "model = 1\n"),
            ("agent/notes/a/b.md", "first\n"),
            ("agent/wget.rules", ALLOW),
            ("pump/setpoint.sh", "cat > /setpoint; echo '{\"ok\":true}'\n"),
            ("pump/pump.sh", PUMP),
            ("pump/pump.service", SERVICE),
            ("pump/common.rules", ACCEPT),
            ("pump/mailbox.rules", TELL),
        ] {
            test.write(path, text);
        }
        test
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join("hall").join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn in_cell(&self, cell: &str, path: &str) -> PathBuf {
        self.0.path().join("data/cellsh/cells").join(cell).join(path)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CELLSH", "run the tests with `make test`"));
        command.args(args).current_dir(self.path("")).stdin(Stdio::null());
        command.env("XDG_DATA_HOME", self.0.path().join("data")).env("XDG_RUNTIME_DIR", self.0.path());
        command.env("HOME", self.0.path());
        command
    }

    fn run(&self, args: &[&str]) -> (String, bool) {
        let output = self.command(args).output().unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (text(&output.stdout) + &text(&output.stderr), output.status.success())
    }

    fn ok(&self, args: &[&str]) -> String {
        let (said, is_well) = self.run(args);
        assert!(is_well, "{args:?}: {said}");
        said
    }

    fn fails(&self, args: &[&str]) -> String {
        let (said, is_well) = self.run(args);
        assert!(!is_well, "{args:?}: {said}");
        said
    }

    fn temperature(&self) -> String {
        self.run(&["hall-agent", "-c", "wget -qO- cell://pump/temperature"]).0
    }

    fn until(&self, what: &str, is_so: impl Fn() -> bool) {
        let start = Instant::now();
        while !is_so() {
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        self.run(&["down"]);
        self.run(&["network", "stop"]);
    }
}

#[test]
fn all_cells_come_up_at_once() {
    let test = Test::new();
    let said = test.ok(&["up", "--check"]);
    assert!(said.contains("agent: new\n  writes /etc/settings.toml\n  writes /notes/a/b.md\n"), "{said}");
    assert!(said.contains("PUT cell://pump/setpoint") && said.contains("starts the service pump"), "{said}");
    assert!(!said.contains("Perhaps"), "{said}");
    // Nobody said yes to the rules yet.
    assert!(test.fails(&["up", "-d"]).contains("cellsh up --yes"));
    assert!(test.ok(&["list"]).contains("no cells"));
    assert!(test.ok(&["ps"]).contains("not made yet"));

    let said = test.ok(&["up", "-d", "--yes"]);
    assert!(said.ends_with("All cells are up: hall-agent, hall-pump\n"), "{said}");
    test.until("no temperature", || test.temperature() == "{\"celsius\":21.4}\n");
    let send = "wget -qO- --method PUT --header 'content-type: application/json' --body-data";
    let send = |celsius: u32| format!("{send} '{{\"celsius\":{celsius}}}' cell://pump/setpoint");
    test.ok(&["hall-agent", "-c", &send(21)]);
    assert!(!test.run(&["hall-agent", "-c", &send(90)]).1);
    assert_eq!(test.ok(&["hall-pump", "-c", "cat /setpoint"]), "{\"celsius\":21}\n");
    assert!(test.ok(&["hall-agent", "-c", "cell list"]).contains("Controls the heat pump"));
    let shown = test.ok(&["ps"]);
    assert!(
        shown.contains("hall-pump   up\n  pump  active        enabled   Tells the temperature"),
        "{shown}"
    );

    // Again changes nothing, and asks nothing.
    let said = test.ok(&["up", "-d"]);
    assert_eq!(said, "agent: nothing new\npump: nothing new\nEverything is as it should be.\n");
    let began = || test.ok(&["services", "hall-pump", "log", "pump"]).matches(" began").count();
    assert_eq!(began(), 1);
}

#[test]
fn only_what_is_new_is_done() {
    let test = Test::new();
    test.ok(&["up", "-d", "--yes"]);
    test.ok(&["hall-agent", "-c", "echo mine > /etc/settings.toml; mkdir /memory; echo hi > /memory/a"]);
    test.write("agent/settings.toml", "model = 2\n");
    test.write("agent/notes/a/b.md", "second\n");
    test.write("pump/pump.sh", &PUMP.replace("21.4", "30"));
    // The rules are the same, so nobody has to say yes.
    let said = test.ok(&["up", "-d"]);
    assert!(said.contains("leaves /etc/settings.toml as it is"), "{said}");
    assert!(said.contains("writes /notes/a/b.md") && said.contains("starts the service pump"), "{said}");
    let shown = test.ok(&["hall-agent", "-c", "cat /etc/settings.toml /memory/a /notes/a/b.md"]);
    assert_eq!(shown, "mine\nhi\nsecond\n");
    test.write("cells.yaml", &CELLS.replace("the heat pump", "two heat pumps"));
    assert!(test.ok(&["up", "-d"]).contains("is there for: Controls two heat pumps"));
    assert!(test.ok(&["hall-agent", "-c", "cell list"]).contains("Controls two heat pumps"));
    // As after a restart of the computer.
    test.ok(&["network", "stop"]);
    test.ok(&["up", "-d"]);
    test.until("the old temperature", || test.temperature() == "{\"celsius\":30}\n");
    test.ok(&["hall-agent", "-c", "rm /etc/settings.toml"]);
    test.ok(&["up", "-d"]);
    assert_eq!(test.ok(&["hall-agent", "-c", "cat /etc/settings.toml"]), "model = 2\n");

    // More rights need a yes, and until then the old rules count.
    test.write("agent/wget.rules", &format!("{ALLOW}allow GET http://127.0.0.1:1/a\n"));
    assert!(test.fails(&["up", "-d"]).contains("cellsh up --yes"));
    let get = ["hall-agent", "-c", "wget -q http://127.0.0.1:1/a"];
    assert!(test.run(&get).0.contains("not allowed"));
    test.ok(&["up", "-d", "--yes"]);
    assert!(test.run(&get).0.contains("no answer"));

    // Fewer files with rules, and no service any more.
    test.write(
        "cells.yaml",
        &CELLS.replace("    rules: [wget.rules]\n", "").replace("    services: [pump]\n", ""),
    );
    assert!(test.ok(&["up", "--check"]).contains("ends the service pump"));
    test.ok(&["up", "-d", "--yes"]);
    assert!(test.run(&get).0.contains("not allowed"));
    assert!(test.ok(&["ps"]).contains("pump  inactive      disabled"));
}

#[test]
fn cells_can_share_a_file() {
    let test = Test::new();
    test.write("shared.toml", "model = 1\n");
    let share = "    files:\n      ../shared.toml: /etc/shared.toml\n";
    test.write("cells.yaml", &CELLS.replace("    files:\n", share));
    test.ok(&["up", "-d", "--yes"]);
    let holds = |text: &str| {
        ["hall-agent", "hall-pump"].iter().all(|cell| test.ok(&[cell, "-c", "cat /etc/shared.toml"]) == text)
    };
    assert!(holds("model = 1\n"));
    test.write("shared.toml", "model = 2\n");
    test.ok(&["up", "-d"]);
    assert!(holds("model = 2\n"));
}

#[test]
fn down_ends_all_and_keeps_all() {
    let test = Test::new();
    test.write("pump/schedule", "* * * * *  echo tick >> /ticks\n");
    test.write("cells.yaml", &format!("{CELLS}    schedule: schedule\n"));
    assert!(test.ok(&["up", "--check"]).contains("* * * * *  echo tick >> /ticks"));
    test.ok(&["up", "-d", "--yes"]);
    test.until("no temperature", || test.temperature() == "{\"celsius\":21.4}\n");
    assert!(test.ok(&["cron", "list", "hall-pump"]).contains("echo tick"));

    let said = test.ok(&["down"]);
    assert!(said.contains("hall-agent is down\nhall-pump is down\n"), "{said}");
    assert!(test.ok(&["ps"]).contains("hall-pump   down\n  pump  inactive"));
    assert!(!test.ok(&["cron", "list", "hall-pump"]).contains("echo tick"));
    // Nobody can start anything in it from another cell.
    assert!(!test.run(&["hall-agent", "-c", "wget -qO- cell://pump/temperature"]).1);

    // The person said yes to all of it before.
    let said = test.ok(&["up", "-d"]);
    assert!(said.contains("pump: is down now, and comes up"), "{said}");
    test.until("no temperature", || test.temperature() == "{\"celsius\":21.4}\n");
    assert!(test.ok(&["cron", "list", "hall-pump"]).contains("echo tick"));
}

#[test]
fn in_the_foreground_it_shows_what_happens() {
    let test = Test::new();
    test.write("pump/pump.sh", &PUMP.replace("echo began", "echo 'began \u{1b}[31m'"));
    let shown = test.path("shown");
    let start = |output: Stdio| test.command(&["up", "--yes"]).stdout(output).spawn().unwrap();
    let end = |up: &mut std::process::Child| {
        let id = rustix::process::Pid::from_child(up);
        rustix::process::kill_process(id, rustix::process::Signal::INT).unwrap();
        assert!(up.wait().unwrap().success());
    };
    let mut up = start(std::fs::File::create(&shown).unwrap().into());
    let text = || std::fs::read_to_string(&shown).unwrap();
    let shows = |what: &str| test.until(&format!("{what}: {}", text()), || text().contains(what));
    shows("All cells are up: hall-agent, hall-pump\nCtrl-C ends them");
    // Also what was before it began to look.
    shows("pump   pump.service: started\n");
    shows("pump   pump.service: began  [31m\n");
    test.until("no temperature", || test.temperature() == "{\"celsius\":21.4}\n");
    shows("agent  $ wget -qO- cell://pump/temperature\n");
    shows("agent  GET cell://pump/temperature: 200, ");
    test.run(&["hall-agent", "-c", "wget -q cell://pump/other"]);
    shows("agent  STOPPED GET cell://pump/other by /bin/wget: ");
    shows("agent  ended with ");
    // Others can work with the cells meanwhile.
    test.ok(&["up", "-d"]);
    end(&mut up);
    assert!(text().contains("hall-agent is down\nhall-pump is down\n"), "{}", text());
    assert!(text().ends_with("pump   pump.service: stopped\n"), "{}", text());
    assert!(test.ok(&["ps"]).contains("hall-pump   down\n  pump  inactive"));

    // Only what is new, and it ends when somebody else ends the cells.
    let mut up = start(std::fs::File::create(&shown).unwrap().into());
    shows("pump   pump.service: started\n");
    assert!(!text().contains("STOPPED"), "{}", text());
    test.ok(&["down"]);
    assert!(up.wait().unwrap().success());
    assert!(text().contains("All cells were ended."), "{}", text());

    // The terminal is gone.
    let mut up = start(Stdio::piped());
    let mut lines = BufReader::new(up.stdout.take().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap().starts_with("All cells are up")));
    drop(lines);
    test.run(&["hall-agent", "-c", "true"]);
    up.wait().unwrap();
    assert!(test.ok(&["ps"]).contains("hall-pump   down\n  pump  inactive"));
}

#[test]
fn verbose_shows_all_that_is_said() {
    let test = Test::new();
    std::fs::write(test.0.path().join("outside.md"), "not of this cell\n").unwrap();
    let prompt = "Looks after the hall\n    prompt: |\n      You look after the hall.\n      Be polite.\n";
    test.write("cells.yaml", &CELLS.replacen("Looks after the hall\n", prompt, 1));
    assert!(test.fails(&["up", "-d", "--verbose"]).contains("nothing is shown"));
    let shown = test.path("shown");
    let output = std::fs::File::create(&shown).unwrap();
    let mut up = test.command(&["up", "--yes", "--verbose"]).stdout(output).spawn().unwrap();
    let text = || std::fs::read_to_string(&shown).unwrap();
    test.until("not up", || text().contains("All cells are up"));
    assert_eq!(
        test.ok(&["hall-agent", "-c", "cat /etc/prompt.md"]),
        "You look after the hall.\nBe polite.\n"
    );
    let long = "x".repeat(1000);
    let talk = format!("mkdir -p /transcripts; printf '## Person\\n\\nhello {long}\\n' > /transcripts/a.md");
    test.ok(&["hall-agent", "-c", &talk]);
    let send = "wget -qO- --method PUT --header 'content-type: application/json' --body-data";
    test.ok(&["hall-agent", "-c", &format!("{send} '{{\"celsius\":21}}' cell://pump/setpoint")]);
    let link = test.in_cell("hall-agent", "tree/transcripts/b.md");
    std::os::unix::fs::symlink(test.0.path().join("outside.md"), link).unwrap();
    test.until("no body", || text().contains("PUT cell://pump/setpoint with {\"celsius\":21}: 200"));
    test.until("no talk", || text().contains(&format!("agent  | ## Person\nagent  | hello {long}\n")));
    test.ok(&["down"]);
    up.wait().unwrap();
    assert!(!text().contains("not of this cell"));

    let both = CELLS.replacen("    files:", "    prompt: Hi\n    files:", 1);
    test.write("cells.yaml", &both.replace("/etc/settings.toml", "/etc/prompt.md"));
    assert!(test.fails(&["up", "-d"]).contains("also a file for /etc/prompt.md"));
}

#[test]
fn clean_deletes_everything() {
    let test = Test::new();
    assert!(test.ok(&["clean"]).contains("There is nothing to delete."));
    std::fs::write(test.0.path().join("token"), "a-secret-token\n").unwrap();
    let login = "logins:\n  controller:\n    address: http://127.0.0.1:2\n    token: ~/token\n";
    test.write("cells.yaml", &format!("{login}{CELLS}"));
    test.ok(&["up", "-d", "--yes"]);
    test.ok(&["new", "other"]);
    let said = test.fails(&["clean"]);
    assert!(
        said.contains("3 cells: hall-agent, hall-pump, other\n1 networks, with their keys: hall\n"),
        "{said}"
    );
    assert!(said.contains("1 logins: controller\n") && said.contains("cellsh clean --yes"), "{said}");
    test.until("no temperature", || test.temperature() == "{\"celsius\":21.4}\n");

    test.ok(&["clean", "--yes"]);
    assert!(test.ok(&["list"]).contains("no cells"));
    assert!(test.ok(&["login", "list"]).contains("no logins"));
    for folder in ["cells", "networks", "logins"] {
        assert!(!test.0.path().join("data/cellsh").join(folder).exists(), "{folder}");
    }
    // Nothing of it runs, and the files of the person are still there.
    let processes = Command::new("pgrep").args(["-f", "cellsh --service hall-pump"]).output().unwrap();
    let is_ours = |id: &str| {
        let ours = format!("XDG_RUNTIME_DIR={}", test.0.path().display());
        std::fs::read(format!("/proc/{id}/environ"))
            .is_ok_and(|all| all.split(|byte| *byte == 0).any(|one| one == ours.as_bytes()))
    };
    assert!(!String::from_utf8_lossy(&processes.stdout).lines().any(is_ours));
    assert!(test.path("agent/settings.toml").exists());
    test.ok(&["up", "-d", "--yes"]);
    test.until("no temperature", || test.temperature() == "{\"celsius\":21.4}\n");
}

#[test]
fn what_cannot_work_changes_nothing() {
    let test = Test::new();
    let wrong = |what: &str, says: &str| {
        let said = test.fails(&["up", "-d", "--yes"]);
        assert!(said.contains(says), "{what}: {said}");
        assert!(test.ok(&["list"]).contains("no cells"), "{what}");
    };
    std::fs::write(test.0.path().join("outside"), "x").unwrap();
    for (from, to, says) in [
        ("settings.toml: /etc", "../../outside: /etc", "belongs in `logins`"),
        ("settings.toml: /etc", "~/outside: /etc", "outside"),
        ("/etc/settings.toml", "/bin/ls", "cellsh looks after"),
        ("/etc/settings.toml", "/a/../bin/ls", "is no path in a cell"),
        ("settings.toml: /etc/settings.toml", "settings.toml: /notes/a/b.md", "two files go to"),
        ("[wget.rules]", "[nothing]", "no rules come with nothing"),
        ("[wget.rules]", "[none.rules]", "none.rules"),
        ("services: [pump]", "services: [other]", "the service other needs a file"),
        ("purpose: Looks", "porpose: Looks", "porpose"),
        ("  agent:", "  Agent:", "small letters"),
        ("  agent:", "  helper:", "there is no cell agent"),
    ] {
        test.write("cells.yaml", &CELLS.replace(from, to));
        if to == "  helper:" {
            std::fs::rename(test.path("agent"), test.path("helper")).unwrap();
        }
        wrong(to, says);
    }
    std::fs::rename(test.path("helper"), test.path("agent")).unwrap();
    test.write("cells.yaml", CELLS);
    std::os::unix::fs::symlink(test.0.path().join("outside"), test.path("agent/notes/link")).unwrap();
    wrong("a link", "is a link");
    std::fs::remove_file(test.path("agent/notes/link")).unwrap();

    // Only one side of the talk.
    test.write("pump/common.rules", "");
    let said = test.ok(&["up", "--check"]);
    assert!(said.contains("agent may ask pump for /setpoint, but pump does not accept it"), "{said}");

    // A cell that somebody made is not taken.
    test.ok(&["new", "hall-pump"]);
    assert!(test.fails(&["up", "-d", "--yes"]).contains("which `cellsh up` did not make"));
    assert!(test.fails(&["down"]).contains("which `cellsh up` did not make"));
    test.ok(&["hall-pump", "-c", "true"]);
}

#[test]
fn a_secret_is_only_a_path_and_never_in_a_cell() {
    let test = Test::new();
    let key = rcgen::generate_simple_self_signed(vec!["cluster".to_string()]).unwrap();
    use base64::Engine;
    let encode = |text: &str| base64::prelude::BASE64_STANDARD.encode(text);
    let (certificate, secret) = (key.cert.pem(), key.signing_key.serialize_pem());
    let config = |user: &str| {
        format!(
            "current-context: main\ncontexts:\n- name: main\n  context: {{cluster: c, user: u}}\n\
             clusters:\n- name: c\n  cluster:\n    server: https://127.0.0.1:1\n    \
             certificate-authority-data: {}\nusers:\n- name: u\n  user:\n{user}",
            encode(&certificate)
        )
    };
    let home = test.0.path().join(".kube");
    std::fs::create_dir(&home).unwrap();
    let with_key = config(&format!(
        "    client-certificate-data: {}\n    client-key-data: {}\n",
        encode(&certificate),
        encode(&secret)
    ));
    std::fs::write(home.join("config"), &with_key).unwrap();
    std::fs::write(test.0.path().join("token"), "a-secret-token\n").unwrap();
    let logins = "logins:\n  cluster:\n    kubeconfig: ~/.kube/config\n  controller:\n    \
                  address: http://127.0.0.1:2\n    token: ~/token\n";
    test.write(
        "cells.yaml",
        &format!("{logins}{CELLS}").replace("[wget.rules]", "[common.rules, wget.rules]"),
    );
    let site = "site cluster https://127.0.0.1:1\n  login cluster\n";
    test.write("agent/common.rules", site);

    let said = test.ok(&["up", "--check"]);
    assert!(
        said.contains(
            "login cluster: new\n  is read from ~/.kube/config, and only ever sent to https://127.0.0.1:1\n"
        ),
        "{said}"
    );
    assert!(test.ok(&["login", "list"]).contains("no logins"));
    let said = said + &test.ok(&["up", "-d", "--yes"]);
    assert!(!said.contains("a-secret-token") && !said.contains("PRIVATE"), "{said}");
    let listed = test.ok(&["login", "list"]);
    assert!(listed.contains("cluster  https://127.0.0.1:1  a certificate"), "{listed}");
    assert!(listed.contains("controller  http://127.0.0.1:2  in the header authorization"), "{listed}");
    let found = Command::new("grep")
        .args(["-rlE", "a-secret-token|PRIVATE KEY"])
        .arg(test.0.path().join("data/cellsh/cells"))
        .output()
        .unwrap();
    assert!(found.stdout.is_empty(), "{}", String::from_utf8_lossy(&found.stdout));
    assert!(test.ok(&["up", "-d"]).contains("Everything is as it should be."));

    // Another secret for the same address needs a yes.
    std::fs::write(test.0.path().join("token"), "another-token\n").unwrap();
    let said = test.fails(&["up", "-d"]);
    assert!(said.contains("login controller: in place of the one before"), "{said}");
    test.ok(&["up", "-d", "--yes"]);

    // Somebody put the secret among the files, in plain text or as it is in a kubeconfig.
    for text in ["token = another-token", &with_key] {
        test.write("agent/settings.toml", text);
        let said = test.fails(&["up", "-d", "--yes"]);
        assert!(said.contains("has the secret of the login"), "{said}");
    }
    test.write("agent/settings.toml", "model = 1\n");

    test.write("agent/common.rules", &site.replace(":1\n", ":3\n"));
    assert!(test.fails(&["up", "-d", "--yes"]).contains("is for https://127.0.0.1:1 and not for"));
    // Nothing is run, and errors show nothing of the file.
    for (text, says) in [
        (config("    exec: {command: touch}\n"), "cellsh runs no command"),
        (config("    token: [a-secret-token]\n"), "this is not a kubeconfig"),
    ] {
        std::fs::write(home.join("config"), text).unwrap();
        let said = test.fails(&["up", "-d", "--yes"]);
        assert!(said.contains(says) && !said.contains("a-secret-token"), "{said}");
    }
}

#[test]
fn a_cell_that_left_the_file_still_goes_down() {
    let test = Test::new();
    test.ok(&["up", "-d", "--yes"]);
    let only_agent = &CELLS[..CELLS.find("  pump:").unwrap()];
    test.write("cells.yaml", &only_agent.replace("    rules: [wget.rules]\n", ""));
    let said = test.ok(&["up", "-d", "--yes"]);
    assert!(said.contains("hall-pump is not in the file any more, and stays as it is"), "{said}");
    assert!(test.in_cell("hall-pump", "tree/pump.sh").exists());
    assert!(test.ok(&["down"]).contains("hall-pump is down"));
}
