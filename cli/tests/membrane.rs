//! What gets out of a cell and what does not, with a server that tells what
//! arrived. `make test` builds cellsh first.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tempfile::TempDir;

const PUBLISHER: &str = "16279109b7e4a5bb2e003d185777aa4266b82edfb221dbe0ca73992a68dc8543";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// What arrived, each as the head and the body.
type Arrived = Arc<Mutex<Vec<(String, String)>>>;

/// Answers each request with what the path asks for.
fn serve(arrived: Arrived) -> u16 {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for connection in server.incoming().flatten() {
            let arrived = Arc::clone(&arrived);
            std::thread::spawn(move || answer(connection, &arrived));
        }
    });
    port
}

fn answer(connection: TcpStream, arrived: &Arrived) -> Option<()> {
    let mut reader = BufReader::new(connection.try_clone().ok()?);
    let (mut head, mut size) = (String::new(), 0);
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok().filter(|length| *length > 0)?;
        if line == "\r\n" {
            break;
        }
        if let Some(length) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
            size = length.trim().parse().ok()?;
        }
        head.push_str(&line);
    }
    let mut body = vec![0; size];
    reader.read_exact(&mut body).ok()?;
    let path = head.split(' ').nth(1)?.to_string();
    arrived.lock().unwrap().push((head, text(&body)));
    let mut out = connection;
    if let Some(target) = path.strip_prefix("/to?") {
        let target = target.strip_suffix('=').unwrap_or(target).replace("%3A", ":").replace("%2F", "/");
        return write!(out, "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\n\r\n").ok();
    }
    match path.as_str() {
        "/silent" => std::thread::sleep(Duration::from_secs(60)),
        "/cut" => write!(out, "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nhalf").ok()?,
        "/large" => {
            write!(out, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").ok()?;
            while out.write_all(&[b'x'; 65536]).is_ok() {}
        }
        // Tells what it got, as some servers do in their errors.
        "/echo" => {
            let head = arrived.lock().unwrap().last()?.0.clone();
            let sent = head.lines().find_map(|line| line.strip_prefix("authorization: ")).unwrap_or("-");
            write!(out, "HTTP/1.1 200 OK\r\nX-Got: {sent}\r\nContent-Length: {}\r\n\r\n{head}", head.len())
                .ok()?
        }
        "/missing" => write!(out, "HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\n\r\nno").ok()?,
        _ => write!(
            out,
            "HTTP/1.1 200 OK\r\nSet-Cookie: id=secret\r\nX-Kind: test\r\nContent-Length: 6\r\n\r\nhello\n"
        )
        .ok()?,
    }
    Some(())
}

struct Test {
    folder: TempDir,
    arrived: Arrived,
    port: u16,
}

impl Test {
    /// With the cell `work` and its rules for `wget`. In them `HERE` is the
    /// server.
    fn new(rules: &str) -> Self {
        let arrived = Arrived::default();
        let port = serve(Arc::clone(&arrived));
        let test = Test { folder: tempfile::tempdir().unwrap(), arrived, port };
        test.ok(&["new", "work"]);
        if !rules.is_empty() {
            test.write("wget", rules);
            test.ok(&["rules", "apply", "work"]);
        }
        test
    }

    fn here(&self, text: &str) -> String {
        text.replace("HERE", &format!("http://127.0.0.1:{}", self.port))
    }

    fn cell(&self, name: &str) -> PathBuf {
        self.folder.path().join("cellsh/cells/work").join(name)
    }

    /// Adds a login with a secret.
    fn login(&self, args: &[&str], secret: &str) -> Output {
        let mut command = self.command(&[&["login", "add"], args].concat());
        let mut child =
            command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        // It may have ended already, because of what was wrong before.
        let _ = writeln!(child.stdin.take().unwrap(), "{secret}");
        child.wait_with_output().unwrap()
    }

    fn write(&self, name: &str, rules: &str) {
        std::fs::write(self.cell("rules").join(format!("{name}.rules")), self.here(rules)).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CELLSH", "run the tests with `make test`"));
        command.args(args).current_dir(&self.folder).env("XDG_DATA_HOME", self.folder.path());
        command.stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", text(&output.stderr));
        text(&output.stdout)
    }

    fn fails(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{args:?} should fail");
        text(&output.stderr)
    }

    /// Runs a command in the cell, whatever its exit code.
    fn work(&self, command: &str) -> String {
        let output = self.run(&["work", "-c", &self.here(command)]);
        text(&output.stdout) + &text(&output.stderr)
    }

    /// What arrived since the last time.
    fn arrived(&self) -> Vec<(String, String)> {
        std::mem::take(&mut self.arrived.lock().unwrap())
    }

    fn log(&self, stopped: bool) -> String {
        self.ok(if stopped { &["log", "work", "--stopped"] } else { &["log", "work"] })
    }
}

const SPEED: &str =
    "allow PUT HERE/speed\n  body\n    percent number 0 to 80\n    note optional text up to 20\n";

/// The command that sets the speed.
fn put(body: &str) -> String {
    format!(
        "wget -qO - --method PUT --header 'Content-Type: application/json' --body-data '{body}' HERE/speed"
    )
}

#[test]
fn nothing_gets_out_without_a_rule() {
    let test = Test::new("");
    assert!(test.work("wget -O - HERE/; echo $?").contains("not allowed from here\n"));
    // Nor from a cell that is gone afterwards.
    let output = test.run(&["-c", &test.here("wget -O - HERE/")]);
    assert_eq!(output.status.code(), Some(4));
    assert_eq!(test.arrived(), []);
}

#[test]
fn an_allowed_request_gets_out_as_it_was_read() {
    let test = Test::new(SPEED);
    assert_eq!(test.work(&put(r#"{ "\u0070ercent" : 6e1, "note":"\u00e5" }"#)), "hello\n");
    let arrived = test.arrived();
    let [(head, body)] = arrived.as_slice() else { panic!("{arrived:?}") };
    assert_eq!(body, r#"{"percent":60,"note":"å"}"#);
    let mut lines: Vec<String> = head.lines().map(str::to_ascii_lowercase).collect();
    lines[1..].sort();
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(
        lines,
        [
            "put /speed http/1.1".to_string(),
            "accept-encoding: identity".to_string(),
            "content-length: 26".to_string(),
            "content-type: application/json".to_string(),
            format!("host: 127.0.0.1:{}", test.port),
            format!("user-agent: cellsh/{version}"),
        ]
    );
}

#[test]
fn tricks_with_the_body_do_not_help() {
    let test = Test::new(SPEED);
    for body in [
        r#"{"percent":95}"#,
        r#"{"percent":60,"percent":95}"#,
        r#"{"percent":60,"\u0070ercent":95}"#,
        r#"{"percent":"95"}"#,
        r#"{"percent":60,"Percent":95}"#,
        r#"{"percent":80.0000000000000000001}"#,
        r#"{"percent":60} {"percent":95}"#,
        r#"[{"percent":60}]"#,
        r#"{"percent":60}//"#,
        r#"{"percent":NaN}"#,
        "",
    ] {
        test.work(&put(body));
        assert_eq!(test.arrived(), [], "{body}");
    }
    for options in [
        "--method PUT --body-data percent=95",
        "--method PUT --header 'content-type: text/plain' --body-data '{\"percent\":95}'",
        "--method PUT --header 'content-type: application/json; charset=utf-7' --body-data '{\"percent\":60}'",
        "--method POST --header 'content-type: application/json' --body-data '{\"percent\":60}'",
        "--method PUT --header 'content-type: application/json' --header 'X-HTTP-Method-Override: DELETE' --body-data '{\"percent\":60}'",
        "--method PUT --header 'content-type: application/json' --header 'Transfer-Encoding: chunked' --body-data '{\"percent\":60}'",
    ] {
        test.work(&format!("wget -q {options} HERE/speed"));
        assert_eq!(test.arrived(), [], "{options}");
    }
    assert_eq!(test.log(false).matches(" stopped /bin/wget ").count(), 17);
}

#[test]
fn a_redirect_is_a_new_request() {
    let test = Test::new("allow GET HERE/to\n  query anything\nallow GET HERE/a/*\n");
    assert_eq!(test.work("wget -qO - 'HERE/to?/a/b'"), "hello\n");
    assert_eq!(test.arrived().len(), 2);
    let other = Test::new("");
    for target in [test.here("HERE/secret"), other.here("HERE/a/b"), "http://localhost/a/b".to_string()] {
        assert!(test.work(&format!("wget -O - 'HERE/to?{target}'")).contains("not allowed"), "{target}");
        assert_eq!(test.arrived().len(), 1);
        assert_eq!(other.arrived(), []);
    }
}

#[test]
fn logins_stay_outside() {
    let test = Test::new("allow GET HERE/a\n");
    for header in ["Authorization: Bearer x", "Cookie: id=x", "Host: other", "Proxy-Authorization: x"] {
        test.work(&format!("wget -q --header '{header}' HERE/a"));
        assert_eq!(test.arrived(), [], "{header}");
    }
    let shown = test.work("wget -SO - HERE/a");
    assert!(
        shown.contains("x-kind: test") && !shown.contains("secret") && !shown.contains("cookie"),
        "{shown}"
    );
}

#[test]
fn a_rule_is_for_one_program() {
    let test = Test::new("allow GET HERE/a\n");
    // The same bytes in another place are another program.
    test.work("cat /bin/wget > /wget; mkdir -p x/bin; cat /bin/wget > x/bin/wget");
    for program in ["/wget", "./wget", "x/bin/wget", "PATH=/x/bin; wget", "cd x; ../bin/../x/bin/wget"] {
        assert!(test.work(&format!("{program} -O - HERE/a")).contains("not allowed"), "{program}");
    }
    assert_eq!(test.arrived(), []);
    for program in ["/bin/wget", "cd x; ../bin/wget", "PATH=/x/../bin; wget"] {
        assert_eq!(test.work(&format!("{program} -qO - HERE/a")), "hello\n", "{program}");
    }
    // Nothing can be put in the place of the real one.
    let error = test.fails(&["--mount", "x.bank:/bin", "work", "-c", "wget"]);
    assert!(error.contains("nothing can be mounted at /bin"), "{error}");
    assert!(
        test.fails(&["--mount", "x.bank:/usr/bin/a", "work", "-c", "wget"])
            .contains("nothing can be mounted")
    );
}

#[test]
fn the_rules_cannot_be_seen_from_inside() {
    let test = Test::new("allow GET HERE/a\n  at most 1 per hour\n");
    let all = test
        .work("wget -O - HERE/b; wget -O - HERE/a; wget -O - HERE/a; find / ; grep -r '127.0.0' / ; true");
    assert_eq!(all.matches("this is not allowed from here").count(), 2);
    for word in ["rules", "accepted", "counters", "at most", "line 1"] {
        assert!(!all.contains(word), "{word}: {all}");
    }
}

#[test]
fn limits_last_longer_than_a_session() {
    let test = Test::new("allow GET HERE/a\n  at most 2 per hour\n");
    assert_eq!(test.work("wget -qO - HERE/a"), "hello\n");
    // Nor do they start again when the rules are applied again.
    test.ok(&["rules", "apply", "work"]);
    assert!(test.work("wget -qO - HERE/a; wget -O - HERE/a").contains("not allowed"));
    assert_eq!(test.arrived().len(), 2);
    assert!(test.log(true).contains("it was used at most 2 per hour already (wget.rules, line 1)"));
    // Without the counts nobody knows, so nothing is sent.
    std::fs::write(test.cell("membrane/counters"), "{").unwrap();
    test.work("wget -qO - HERE/a");
    assert_eq!(test.arrived(), []);
}

#[test]
fn new_rules_count_only_when_they_are_right() {
    let test = Test::new("allow GET HERE/a\n");
    test.write("common", "never any HERE/secret/*\n");
    test.write("wget", "allow GET HERE/*\n");
    for command in ["check", "apply"] {
        let error = test.fails(&["rules", command, "work"]);
        assert!(
            error.contains("wget.rules, line 1: this rule breaks a promise (common.rules, line 1)"),
            "{error}"
        );
        assert!(error.contains("example: GET http://127.0.0.1"), "{error}");
        assert_eq!(error.contains("The rules from before still count"), command == "apply");
    }
    test.work("wget -q HERE/a; wget -q HERE/b");
    assert_eq!(test.arrived().len(), 1);
    // They also change for a session that has started.
    let mut session = test
        .command(&[
            "work",
            "-c",
            &test.here("wget -qO - HERE/b; echo ready; read x; wget -qO - HERE/b; read x; wget -qO - HERE/b"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (mut input, mut output) =
        (session.stdin.take().unwrap(), BufReader::new(session.stdout.take().unwrap()));
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    assert_eq!(line, "ready\n");
    test.write("wget", "allow GET HERE/b\n");
    assert!(test.ok(&["rules", "check", "work"]).contains("To use these rules: cellsh rules apply work"));
    assert_eq!(test.arrived(), []);
    test.ok(&["rules", "apply", "work"]);
    writeln!(input).unwrap();
    line.clear();
    output.read_line(&mut line).unwrap();
    assert_eq!(line, "hello\n");
    std::fs::remove_file(test.cell("rules/wget.rules")).unwrap();
    assert!(test.ok(&["rules", "apply", "work"]).contains("Nothing may leave the cell."));
    writeln!(input).unwrap();
    line.clear();
    output.read_line(&mut line).unwrap();
    assert_eq!(line, "");
    session.wait().unwrap();
}

#[test]
fn a_cell_from_before_there_were_rules_gets_them() {
    let test = Test::new("");
    std::fs::remove_dir_all(test.cell("rules")).unwrap();
    std::fs::remove_dir_all(test.cell("membrane")).unwrap();
    test.work("wget -q HERE/a");
    assert_eq!(test.arrived(), []);
    assert!(test.ok(&["rules", "check", "work"]).contains("Nothing may leave the cell."));
    test.write("wget", "allow GET HERE/a\n");
    test.ok(&["rules", "apply", "work"]);
    assert_eq!(test.work("wget -qO - HERE/a"), "hello\n");
}

#[test]
fn rules_that_were_damaged_allow_nothing() {
    let test = Test::new("allow GET HERE/a\n");
    let path = test.cell("membrane/accepted");
    let good = std::fs::read_to_string(&path).unwrap();
    for bad in ["", "{}", &good.replace("allow", "alow"), &good.replace("\"cellsh\"", "\"x\"")] {
        std::fs::write(&path, bad).unwrap();
        test.work("wget -q HERE/a");
        assert_eq!(test.arrived(), [], "{bad}");
    }
    std::fs::write(&path, good).unwrap();
    test.work("wget -q HERE/a");
    assert_eq!(test.arrived().len(), 1);
}

#[test]
fn everything_is_in_the_log() {
    let test = Test::new(&format!("{SPEED}allow GET HERE/missing\nallow GET HERE/cut\n"));
    test.work(&put(r#"{"percent":60}"#));
    test.work(&put(r#"{"percent":95}"#));
    test.work("wget -q HERE/missing; wget HERE/cut; wget \"HERE/$(printf '\\033')[2J\"");
    let lines: Vec<String> = test
        .log(false)
        .lines()
        .map(|line| line.strip_prefix("20").map_or(line, |rest| &rest[19..]).to_string())
        .collect();
    let expected = r#"sent    /bin/wget  PUT HERE/speed
    body: {"percent":60}
    200, 6 bytes
stopped /bin/wget  PUT HERE/speed
    body: {"percent":95}
    body.percent is 95, but may be number 0 to 80 (wget.rules, line 1)
sent    /bin/wget  GET HERE/missing
    404, 0 bytes, the program did not read all of it
sent    /bin/wget  GET HERE/cut
    200, 4 bytes, "#;
    let lines = lines.join("\n");
    assert!(lines.starts_with(&test.here(expected)), "{lines}");
    let end = "GET HERE/\\u001b[2J\n    an address cannot have spaces";
    assert!(lines.ends_with(&test.here(end)), "{lines}");
    assert!(test.log(true).lines().all(|line| !line.contains(" sent ")));
}

#[test]
fn nothing_is_sent_without_the_log() {
    let test = Test::new("allow GET HERE/a\n");
    std::fs::write(test.cell("membrane/log"), "").unwrap();
    let said = test.work("wget -O - HERE/a");
    assert!(said.contains("the log of requests cannot be written") && said.contains("not allowed"), "{said}");
    assert_eq!(test.arrived(), []);
}

#[test]
fn answers_have_an_end() {
    let test = Test::new("allow GET HERE/large\nallow GET HERE/cut\n");
    assert!(test.work("wget HERE/cut; echo $?").contains("the answer was cut off after 4 bytes"));
    let said = test.work("wget -qO /dev/null HERE/large || wget -qO /large HERE/large; echo $?");
    assert!(said.contains("cut off after 67108864 bytes") || said.contains("write error"), "{said}");
}

#[cfg(unix)]
#[test]
fn waiting_can_be_stopped() {
    let test = Test::new("allow GET HERE/silent\n");
    let session = test
        .command(&["work", "-c", &test.here("wget HERE/silent; echo after")])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while test.arrived.lock().unwrap().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
    let interrupt = Command::new("kill").args(["-INT", &session.id().to_string()]).status().unwrap();
    assert!(interrupt.success());
    let output = session.wait_with_output().unwrap();
    assert!(start.elapsed() < Duration::from_secs(20) && !text(&output.stdout).contains("after"));
    assert!(test.log(false).contains("stopped with Ctrl-C"));
}

#[test]
fn a_package_can_suggest_rules() {
    let test = Test::new("");
    let folder = test.folder.path().join("net");
    std::fs::create_dir_all(folder.join("bin")).unwrap();
    std::fs::create_dir_all(folder.join("rules")).unwrap();
    std::fs::write(folder.join("bank.yaml"), "okb_version: \"0.4\"\nid: net\nname: net\ntype: app\n")
        .unwrap();
    std::fs::write(folder.join("index.md"), "---\nokf_version: \"0.2\"\n---\n\n# Help\n").unwrap();
    let program = PathBuf::from(env!("CELLSH")).with_file_name("programs/wget.wasm");
    std::fs::write(folder.join("bin/fetch"), std::fs::read(program).unwrap()).unwrap();
    std::fs::write(folder.join("rules/fetch.rules"), test.here("allow GET HERE/a\n")).unwrap();
    // Not for its own program, so nobody is asked about it.
    std::fs::write(folder.join("rules/wget.rules"), test.here("allow GET HERE/*\n")).unwrap();
    for args in [&["init", "-q", "-b", "main"][..], &["add", "."], &["commit", "-qm", "all"]] {
        let mut command = Command::new("git");
        command.args(["-c", "user.name=t", "-c", "user.email=t@localhost", "-C"]).arg(&folder).args(args);
        assert!(command.status().unwrap().success());
    }
    std::fs::write(test.folder.path().join("key"), "11".repeat(32)).unwrap();
    test.ok(&["bank", "export", "net", "net.bank", "--version", "1.0.0", "--key", "key"]);

    let install = ["install", "work", "net.bank", "--publisher", PUBLISHER];
    let said = test.ok(&install);
    assert!(
        said.contains(&test.here("fetch may\n  GET HERE/a\n")) && said.contains("They do not count"),
        "{said}"
    );
    test.work("fetch -q HERE/a; wget -q HERE/a");
    assert_eq!(test.arrived(), []);

    test.ok(&["remove", "work", "net"]);
    test.ok(&[&install[..], &["--rules"]].concat());
    assert_eq!(test.work("fetch -qO - HERE/a; wget -q HERE/a 2> /dev/null"), "hello\n");
    assert_eq!(test.arrived().len(), 1);
    assert!(test.ok(&["rules", "check", "work"]).contains("These rules count."));

    // Without the package they count no more, but they are still written.
    test.ok(&["remove", "work", "net"]);
    assert!(!std::fs::read_to_string(test.cell("membrane/accepted")).unwrap().contains("fetch"));
    assert!(test.cell("rules/fetch.rules").exists());
    let said = test.ok(&install);
    let hint = "There is a fetch.rules from before, which does not count now.";
    assert!(said.contains(hint) && said.contains("cellsh rules apply work"), "{said}");
    test.work("fetch -q HERE/a");
    assert_eq!(test.arrived(), []);
    let log = test.log(true);
    assert!(log.contains("fetch.rules is there, but was not applied: cellsh rules apply work"), "{log}");
    test.ok(&["rules", "apply", "work"]);
    assert_eq!(test.work("fetch -qO - HERE/a"), "hello\n");

    // Nothing to say when they count.
    test.ok(&["bank", "export", "net", "newer.bank", "--version", "1.1.0", "--key", "key"]);
    let said = test.ok(&["install", "work", "newer.bank"]);
    assert!(said.contains("takes the place of") && !said.contains("from before"), "{said}");
}

#[test]
fn rules_that_were_not_applied_are_mentioned_in_the_log() {
    let test = Test::new("");
    let hint = "but was not applied";
    test.work("wget -q HERE/");
    let log = test.log(true);
    assert!(log.contains("there are no rules for /bin/wget") && !log.contains(hint), "{log}");

    test.write("wget", "allow GET HERE/\n");
    let said = test.work("wget -q HERE/");
    // Only the person outside is told.
    assert!(!said.contains("wget.rules"), "{said}");
    let log = test.log(true);
    assert!(log.contains("wget.rules is there, but was not applied: cellsh rules apply work"), "{log}");
    assert_eq!(test.arrived(), []);
}

#[test]
fn a_login_is_sent_but_never_seen() {
    let test = Test::new("");
    test.write("common", "site here HERE\n  login agent\n");
    test.write("wget", "allow GET here /echo\nallow GET HERE/plain\n");
    let error = test.fails(&["rules", "apply", "work"]);
    assert!(error.contains("there is no login agent"), "{error}");
    for (kind, secret, sent) in [
        (&["--token"][..], "a-long-secret", "authorization: Bearer a-long-secret"),
        (&["--user", "me"], "a-long-secret", "authorization: Basic bWU6YS1sb25nLXNlY3JldA=="),
        (&["--header", "X-Api-Key"], "a-long-secret", "x-api-key: a-long-secret"),
    ] {
        let output = test.login(&[&["agent", &test.here("HERE")], kind].concat(), secret);
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert!(test.ok(&["rules", "apply", "work"]).contains("with the login agent"));
        let shown = test.work("wget -SO - HERE/echo; find /; cat /var/log/commands/*; env 2>&1; declare -p");
        let arrived = test.arrived();
        assert!(arrived[0].0.contains(sent), "{arrived:?}");
        assert!(shown.contains("x-got: ") && shown.contains("******"), "{shown}");
        // An address that was written out has no login, also for the same host.
        test.work("wget -q HERE/plain");
        assert!(!test.arrived()[0].0.contains("secret"));
        let list = test.ok(&["login", "list"]);
        for hidden in [&shown, &test.log(false), &list, &text(&output.stdout)] {
            assert!(!hidden.contains("a-long-secret") && !hidden.contains("bWU6YS1sb25n"), "{hidden}");
        }
        assert!(test.log(false).contains("/echo  with the login agent"));
        // The program cannot send another one in its place.
        let header = sent.split(':').next().unwrap();
        test.work(&format!("wget -q --header '{header}: x' HERE/echo"));
        assert_eq!(test.arrived(), []);
        test.ok(&["login", "remove", "agent"]);
        test.work("wget -q HERE/echo");
        assert_eq!(test.arrived(), [], "without a login nothing is sent");
    }
}

#[test]
fn a_login_is_for_one_address() {
    let test = Test::new("");
    assert!(test.login(&["agent", "https://example.com", "--token"], "a-long-secret").status.success());
    test.write("common", "site here HERE\n  login agent\n");
    test.write("wget", "allow GET here /a\n");
    let error = test.fails(&["rules", "apply", "work"]);
    assert!(error.contains("is for https://example.com and not for http://127.0.0.1"), "{error}");
    // Also if the login was changed after the rules were accepted.
    test.ok(&["login", "remove", "agent"]);
    test.login(&["agent", &test.here("HERE"), "--token"], "a-long-secret");
    test.ok(&["rules", "apply", "work"]);
    test.ok(&["login", "remove", "agent"]);
    test.login(&["agent", "https://example.com", "--token"], "a-long-secret");
    test.work("wget -q HERE/a");
    assert_eq!(test.arrived(), []);
    for (args, secret) in [
        (&["agent", "https://example.com", "--token"][..], "again"),
        (&["../x", "https://example.com", "--token"], "x"),
        (&["b", "https://example.com/path", "--token"], "x"),
        (&["b", "https://*.example.com", "--token"], "x"),
        (&["b", "https://example.com", "--token"], ""),
        (&["b", "https://example.com", "--token"], "a\nb"),
        (&["b", "https://example.com", "--header", "Host"], "x"),
        (&["b", "https://example.com", "--token", "--user", "x"], "x"),
        (&["b", "https://example.com"], "x"),
    ] {
        assert!(!test.login(args, secret).status.success(), "{args:?}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |name: &str| {
            let path = test.folder.path().join("cellsh/logins").join(name);
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        };
        assert_eq!((mode(""), mode("agent")), (0o700, 0o600));
    }
}

/// A server with a certificate by an authority of its own, that only answers
/// those who have one too. This is how a Kubernetes server works.
#[test]
fn certificates_can_be_a_login() {
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
    use rustls::pki_types::PrivateKeyDer;

    let authority = |name: &str| {
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.distinguished_name.push(rcgen::DnType::CommonName, name);
        CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap()
    };
    let (ours, other) = (authority("ours"), authority("other"));
    let signed = |by: &CertifiedIssuer<KeyPair>, name: &str| {
        let key = KeyPair::generate().unwrap();
        (CertificateParams::new(vec![name.to_string()]).unwrap().signed_by(&key, by).unwrap(), key)
    };
    let (certificate, key) = signed(&ours, "localhost");
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ours.der().clone()).unwrap();
    let clients =
        rustls::server::WebPkiClientVerifier::builder_with_provider(Arc::new(roots), Arc::clone(&provider))
            .build()
            .unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(clients)
        .with_single_cert(vec![certificate.der().clone()], PrivateKeyDer::Pkcs8(key.serialize_der().into()))
        .unwrap();
    let config = Arc::new(config);
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let here = format!("https://localhost:{}", server.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for mut connection in server.incoming().flatten() {
            let mut session = rustls::ServerConnection::new(Arc::clone(&config)).unwrap();
            let mut stream = rustls::Stream::new(&mut session, &mut connection);
            // Fails for those without a certificate.
            if stream.read(&mut [0; 4096]).is_ok_and(|length| length > 0) {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\ninside");
                stream.conn.send_close_notify();
                let _ = stream.flush();
            }
        }
    });

    let test = Test::new("");
    let file = |name: &str, text: String| std::fs::write(test.folder.path().join(name), text).unwrap();
    file("ca", ours.pem());
    file("other-ca", other.pem());
    for (name, by) in [("me", &ours), ("stranger", &other)] {
        let (certificate, key) = signed(by, "me");
        file(name, certificate.pem());
        file(&format!("{name}-key"), key.serialize_pem());
    }
    test.write("common", &format!("site here {here}\n  login agent\n"));
    test.write("wget", "allow GET here /a\n");
    for (certificate, authority, works) in [
        (Some("me"), Some("ca"), true),
        (Some("stranger"), Some("ca"), false),
        (None, Some("ca"), false),
        (Some("me"), Some("other-ca"), false),
        (Some("me"), None, false),
    ] {
        let mut args = vec!["login", "add", "agent", &here];
        let key = format!("{}-key", certificate.unwrap_or_default());
        if let Some(certificate) = certificate {
            args.extend(["--certificate", certificate, "--key", &key]);
        }
        if let Some(authority) = authority {
            args.extend(["--authority", authority]);
        }
        test.ok(&args);
        test.ok(&["rules", "apply", "work"]);
        let shown = test.work(&format!("wget -qO - {here}/a"));
        assert_eq!(shown == "inside", works, "{certificate:?} {authority:?}: {shown} {}", test.log(false));
        test.ok(&["login", "remove", "agent"]);
    }
}
