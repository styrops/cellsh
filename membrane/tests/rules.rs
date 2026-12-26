//! Rules as people write them, and what they decide.

use std::collections::BTreeMap;

use cellsh_membrane::{Counters, Decision, Json, Measured, Request, Rules, abilities, check, decide};

fn rules(files: &[(&str, &str)]) -> Rules {
    let files: Vec<_> = files.iter().map(|(name, text)| (name.to_string(), text.to_string())).collect();
    Rules::parse(&files).unwrap()
}

fn error(name: &str, text: &str) -> String {
    let common = ("common".to_string(), "site pump https://pump.local\n".to_string());
    let mut files = vec![(name.to_string(), text.to_string())];
    if name != "common" {
        files.push(common);
    }
    Rules::parse(&files).err().unwrap_or_else(|| panic!("this should be wrong:\n{text}"))
}

const COMMON: &str = r#"
# Names
site conveyor https://conveyor.local
  local
site cluster https://k8s.example.com:6443
  login cluster-agent

type percent number 0 to 80
type order text like [A-Z]{2}-[0-9]{6}

reading vibration number
  GET conveyor /status
  body.motor.vibration
  at most 2 seconds old

never PUT conveyor /speed     # the belt breaks
  body
    percent above 80
never any cluster /api/v1/namespaces/{namespace}/secrets/*
"#;

const CONVEYOR: &str = r#"
allow GET conveyor /status

allow PUT conveyor /speed
  at most 2 per minute
  when vibration < 7
  body
    percent percent
    mode optional "auto" or "manual"
    ramp optional
      seconds whole number 2 to 30

allow PUT conveyor /speed
  body
    percent number 0 to 0

allow POST conveyor /orders/{id}
  id order
  query
    urgent optional yes-or-no
  body
    lines list up to 2
      name text up to 5
"#;

const WGET: &str = "allow GET https://www.aftonbladet.se/*\n  at most 3 per hour\n";

struct Cell {
    rules: Rules,
    readings: BTreeMap<String, Measured>,
    counters: Counters,
    now: u64,
}

impl Cell {
    fn new() -> Self {
        let rules = rules(&[("common", COMMON), ("conveyor", CONVEYOR), ("wget", WGET)]);
        assert_eq!(check(&rules), []);
        Cell { rules, readings: BTreeMap::new(), counters: Counters::default(), now: 1_000_000_000 }
    }

    fn vibration(&mut self, value: &str, age: u64) {
        let measured = Measured { value: Json::parse(value).unwrap(), at: self.now - age };
        self.readings.insert("vibration".to_string(), measured);
    }

    /// Sends a request if it is allowed. The error is the reason.
    fn send(&mut self, command: &str, head: &str, body: &str) -> Result<(), String> {
        let head = if body.is_empty() || head.contains('\n') {
            head.to_string()
        } else {
            format!("{head}\ncontent-type: application/json")
        };
        let request = Request::parse(&head, body.as_bytes())?;
        match decide(&self.rules, command, &request, &self.readings, &self.counters, self.now) {
            Decision::Allowed(rule) => {
                self.counters.count(rule, self.now);
                Ok(())
            }
            Decision::Stopped(why) => Err(why),
        }
    }

    fn speed(&mut self, body: &str) -> Result<(), String> {
        self.send("conveyor", "PUT https://conveyor.local/speed", body)
    }
}

#[test]
fn the_body_is_checked() {
    let mut cell = Cell::new();
    cell.vibration("5.5", 1000);
    assert_eq!(cell.speed(r#"{"percent":60,"mode":"auto","ramp":{"seconds":2}}"#), Ok(()));
    for (body, why) in [
        (r#"{"percent":95}"#, "body.percent is 95, but may be number 0 to 80 (conveyor.rules, line 4)"),
        (r#"{"\u0070ercent":95}"#, "body.percent is 95, but may be number 0 to 80 (conveyor.rules, line 4)"),
        (r#"{"percent":"60"}"#, "body.percent is \"60\", but may be number 0 to 80 (conveyor.rules, line 4)"),
        (r#"{"percent":60,"override":true}"#, "body.override is not allowed (conveyor.rules, line 4)"),
        (r#"{"mode":"auto"}"#, "body.percent is missing (conveyor.rules, line 4)"),
        (
            r#"{"percent":1,"mode":"off"}"#,
            "body.mode is \"off\", but may be \"auto\" or \"manual\" (conveyor.rules, line 4)",
        ),
        (
            r#"{"percent":1,"ramp":{"seconds":2.5}}"#,
            "body.ramp.seconds is 2.5, but may be whole number 2 to 30 (conveyor.rules, line 4)",
        ),
        ("[60]", "body has no fields (conveyor.rules, line 4)"),
        ("", "the body is missing (conveyor.rules, line 4)"),
        (r#"{"percent":60,"percent":95}"#, "the field \"percent\" is there twice"),
    ] {
        assert_eq!(cell.speed(body), Err(why.to_string()), "{body}");
    }
}

#[test]
fn a_reading_must_be_there_and_be_new() {
    let mut cell = Cell::new();
    let (fast, stop) = (r#"{"percent":60}"#, r#"{"percent":0}"#);
    let place = "(conveyor.rules, line 4)";
    assert_eq!(cell.speed(fast), Err(format!("there is no value for vibration {place}")));
    cell.vibration("7", 0);
    assert_eq!(cell.speed(fast), Err(format!("vibration is 7, but may be number below 7 {place}")));
    cell.vibration("6.9", 2001);
    assert_eq!(cell.speed(fast), Err(format!("the value for vibration is too old {place}")));
    cell.vibration("\"low\"", 0);
    assert!(cell.speed(fast).is_err());
    // Stopping is always allowed.
    assert_eq!(cell.speed(stop), Ok(()));
    cell.vibration("6.9", 2000);
    assert_eq!(cell.speed(fast), Ok(()));
    // A value from the future is no value.
    cell.now -= 2001;
    assert!(cell.speed(fast).is_err());
}

#[test]
fn addresses_and_methods() {
    let mut cell = Cell::new();
    let no = "no rule lets wget do this";
    for (head, why) in [
        ("GET https://www.expressen.se/", no),
        ("GET https://www.aftonbladet.se.evil.com/", no),
        ("GET https://evil.com/www.aftonbladet.se", no),
        ("GET http://www.aftonbladet.se/", no),
        ("GET https://www.aftonbladet.se:8443/", no),
        ("GET https://aftonbladet.se/", no),
        ("POST https://www.aftonbladet.se/", "only GET is allowed there (wget.rules, line 1)"),
        ("GET https://www.aftonbladet.se/?q=secret", "in the address, q is not allowed (wget.rules, line 1)"),
        (
            "GET https://www.aftonbladet.se/\nX-Secret: a",
            "the header x-secret is not allowed (wget.rules, line 1)",
        ),
        (
            "GET https://www.aftonbladet.se/\nAuthorization: a",
            "the header authorization is not allowed (wget.rules, line 1)",
        ),
        ("GET https://conveyor.local/status", no),
    ] {
        assert_eq!(cell.send("wget", head, ""), Err(why.to_string()), "{head}");
    }
    for head in ["GET https://WWW.aftonbladet.se", "GET https://www.aftonbladet.se/a/b/\nAccept: */*"] {
        assert_eq!(cell.send("wget", head, ""), Ok(()), "{head}");
    }
    // Another command has nothing of it.
    assert_eq!(
        cell.send("ls", "GET https://www.aftonbladet.se/", ""),
        Err("no rule lets ls do this".to_string())
    );
    assert!(cell.send("common", "GET https://www.aftonbladet.se/", "").is_err());
}

#[test]
fn parts_of_a_path_and_lists() {
    let mut cell = Cell::new();
    let order = |id: &str| format!("POST https://conveyor.local/orders/{id}");
    assert_eq!(cell.send("conveyor", &order("AB-123456?urgent=true"), r#"{"lines":[{"name":"x"}]}"#), Ok(()));
    for (id, body) in [
        ("AB-1234567", r#"{"lines":[]}"#),
        ("AB-123456/x", r#"{"lines":[]}"#),
        ("", r#"{"lines":[]}"#),
        ("AB-123456?urgent=1", r#"{"lines":[]}"#),
        ("AB-123456", r#"{"lines":[{"name":"x"},{"name":"x"},{"name":"x"}]}"#),
        ("AB-123456", r#"{"lines":[{"name":"longer"}]}"#),
        ("AB-123456", r#"{"lines":[{"name":"\u0007"}]}"#),
        ("AB-123456", r#"{"lines":[{}]}"#),
        ("AB-123456", r#"{"lines":{}}"#),
    ] {
        assert!(cell.send("conveyor", &order(id), body).is_err(), "{id} {body}");
    }
}

#[test]
fn uses_are_counted() {
    let mut cell = Cell::new();
    let get = "GET https://www.aftonbladet.se/";
    for _ in 0..3 {
        assert_eq!(cell.send("wget", get, ""), Ok(()));
        cell.now += 1000;
    }
    let used = Err("it was used at most 3 per hour already (wget.rules, line 1)".to_string());
    assert_eq!(cell.send("wget", get, ""), used);
    cell.now += 3_596_999;
    assert_eq!(cell.send("wget", get, ""), used);
    // Setting the clock back gives nothing.
    cell.now -= 100_000_000;
    assert_eq!(cell.send("wget", get, ""), used);
    cell.now += 100_000_001;
    assert_eq!(cell.send("wget", get, ""), Ok(()));
    assert_eq!(cell.send("wget", get, ""), used);
}

#[test]
fn forms_and_plain_text() {
    let rules = rules(&[(
        "pump",
        "allow POST http://10.0.0.5/command\n  body plain text up to 20 like SPEED ([0-9]|[1-7][0-9]|80)\n\
         allow POST http://10.0.0.5/form\n  body form\n    speed number 0 to 80\n    go optional yes\n\
         allow PATCH http://10.0.0.5/x\n  header\n    content-type \"application/merge-patch+json\"\n  body\n    a number\n",
    )]);
    let decided = |head: &str, kind: &str, body: &str| {
        let head = format!("{head}\ncontent-type: {kind}");
        let request = Request::parse(&head, body.as_bytes()).unwrap();
        matches!(
            decide(&rules, "pump", &request, &BTreeMap::new(), &Counters::default(), 0),
            Decision::Allowed(_)
        )
    };
    let (command, form) = ("POST http://10.0.0.5/command", "POST http://10.0.0.5/form");
    assert!(decided(command, "text/plain", "SPEED 60"));
    for body in ["SPEED 95", "SPEED 60; STOP", "SPEED 60\n", " SPEED 60"] {
        assert!(!decided(command, "text/plain", body), "{body:?}");
    }
    assert!(!decided(command, "application/json", "60"));
    let kind = "application/x-www-form-urlencoded";
    assert!(decided(form, kind, "speed=60&go=true"));
    for body in ["speed=95", "speed=6e1", "speed=60&x=1", "speed=60&go=false", "go=true", "speed="] {
        assert!(!decided(form, kind, body), "{body:?}");
    }
    assert!(decided("PATCH http://10.0.0.5/x", "application/merge-patch+json", "{\"a\":1}"));
    assert!(!decided("PATCH http://10.0.0.5/x", "application/json", "{\"a\":1}"));
}

#[test]
fn wrong_rules_are_explained() {
    for (name, text, why) in [
        (
            "wget",
            "alow GET pump /",
            "wget.rules, line 1: a line cannot begin with \"alow\". It is site, type, allow or accept",
        ),
        ("wget", "allow GET pmp /", "wget.rules, line 1: there is no site \"pmp\""),
        ("wget", "allow GET pump", "the path is missing"),
        ("wget", "allow GET pump /a?b=1", "line 1: the part after ? goes on lines of its own"),
        ("wget", "allow GET pump /*/a", "* is only the last part"),
        ("wget", "allow GET pump /../a", "unclear part, \"..\""),
        ("wget", "allow GET pump /{x}", "line 1: say below what {x} may be"),
        ("wget", "allow GET pump /{x}\n  y number", "line 2: \"y\" is not understood here"),
        ("wget", "allow GET pump /{x}\n  x \"a/b\"", "line 2: that cannot be one part of a path"),
        ("wget", "allow GET pump /{body}", "needs another name"),
        ("wget", "allow any pump /", "a method is missing, such as GET"),
        ("wget", "allow GET pump /\n  body\n    a number", "GET and HEAD have no body"),
        ("wget", "allow PUT pump /\n  body", "line 2: the lines that say what may be in it are missing"),
        ("wget", "allow PUT pump /\n  body\n    a", "line 3: the lines that say"),
        ("wget", "allow PUT pump /\n  body\n    a nmber", "\"nmber\" is not a kind of value"),
        ("wget", "allow PUT pump /\n  body\n    a number 80 to 0", "there is no number 80 to 0"),
        (
            "wget",
            "allow PUT pump /\n  body\n    a whole number above 1 and below 2",
            "there is no whole number above 1 and below 2",
        ),
        (
            "wget",
            "allow PUT pump /\n  body\n    a number 0 to 80 percent",
            "\"percent\" is not understood here",
        ),
        ("wget", "allow PUT pump /\n  body\n    a number\n    a text", "line 4: a is there twice"),
        (
            "wget",
            "allow PUT pump /\n  body\n    a text like ^x$",
            "line 3: a pattern always covers the whole text",
        ),
        (
            "wget",
            "allow PUT pump /\n  body\n    a text up to 2 like xxx",
            "no text is like that and so short",
        ),
        ("wget", "allow PUT pump /\n  body\n    a list of text", "say how long the list may be"),
        (
            "wget",
            "allow PUT pump /\n  body\n    a number\n      b number",
            "line 4: this line belongs to nothing",
        ),
        (
            "wget",
            "allow PUT pump /\n  body\n    a number\n   b number",
            "line 4: this line should be as far in as line 3",
        ),
        ("wget", "  allow GET pump /\nallow GET pump /", "line 1: this line is further in"),
        ("wget", "allow GET pump /\n\tbody", "line 2: use spaces"),
        ("wget", "allow GET pump /\n  at most 5 per week", "write it as: at most 100 per hour"),
        ("wget", "allow GET pump /\n  at most 0 per hour", "write it as: at most 100 per hour"),
        ("wget", "allow GET pump /\n  when heat < 7", "there is no reading \"heat\""),
        ("wget", "allow GET pump /\n  header\n    Host \"x\"", "programs cannot set the header host"),
        ("wget", "allow GET pump /\n  query\n    q list up to 1 of text", "only JSON has lists"),
        ("wget", "allow GET pump /\n  query anything\n  query anything", "line 3: query is there twice"),
        ("wget", "never GET pump /", "a never belongs in common.rules"),
        ("wget", "reading x number", "a reading belongs in common.rules"),
        ("wget", "site pump https://other.se", "there is a site pump already"),
        ("wget", "site x https://other.se\n  login me", "a site with a login belongs in common.rules"),
        ("wget", "allow GET https://*.se/*", "goes before a name with a dot"),
        ("wget", "allow GET https://user@a.se/", "an address cannot hold a login"),
        ("wget", "type a \"x", "a quote is missing"),
        ("wget", "type number text", "number means something already"),
        ("common", "allow GET https://a.se/", "an allow belongs in the file of a command"),
        ("common", "site x https://a.se/path", "a site is only the start of an address"),
        ("common", "site x https://*.a.se\n  login me", "a login is for one host"),
        ("common", "reading x text", "a reading is a number, a choice or yes-or-no"),
        ("common", "reading x number\n  GET https://a.se/", "a reading needs a GET, a field"),
        ("common", "site x http://a.se\n  login me", "line 1: with http, others can read the login"),
        ("common", "never GET https://a.se/\n  at most 5 per hour", "only an allow can have a limit"),
        ("common", "never PUT https://a.se/\n  body\n    a optional number", "nothing is optional"),
    ] {
        let error = error(name, text);
        assert!(error.contains(why), "{text}\n  gave: {error}\n  not: {why}");
    }
}

#[test]
fn broken_promises_come_with_an_example() {
    let common = "site pump http://10.0.0.5\nreading heat number\n  GET pump /\n  body.heat\n  at most 1 seconds old\n";
    for (never, allow, example) in [
        (
            "PUT pump /speed\n  body\n    percent above 80",
            "PUT pump /speed\n  body\n    percent number 0 to 100",
            Some("PUT http://10.0.0.5/speed  {\"percent\":81}"),
        ),
        (
            "PUT pump /speed\n  body\n    percent above 80",
            "PUT pump /speed\n  body\n    percent number 0 to 80",
            None,
        ),
        (
            "PUT pump /speed\n  body\n    percent above 80",
            "PUT pump /speed\n  body\n    percent number below 80.5",
            Some("{\"percent\":80.1}"),
        ),
        // A text can be taken for a number.
        (
            "PUT pump /speed\n  body\n    percent above 80",
            "PUT pump /speed\n  body\n    percent text up to 3",
            Some("{\"percent\":\"\"}"),
        ),
        (
            "PUT pump /speed\n  body\n    percent above 80",
            "PUT pump /*\n  body anything",
            Some("http://10.0.0.5/speed"),
        ),
        ("PUT pump /speed\n  body\n    percent above 80", "PUT pump /speed\n  body\n    speed number", None),
        (
            "PUT pump /speed\n  body\n    percent above 80",
            "PUT pump /speed\n  body plain text up to 5",
            Some("example"),
        ),
        (
            "PUT pump /speed\n  body\n    percent above 80",
            "PUT pump /speed\n  body form\n    percent number",
            Some("percent=81"),
        ),
        (
            "any pump /secrets/*",
            "GET pump /{x}/{y}\n  x text up to 10\n  y number",
            Some("GET http://10.0.0.5/secrets/0"),
        ),
        ("any pump /secrets/*", "GET pump /{x}/{y}\n  x text up to 5\n  y number", None),
        ("any pump /secrets/*", "GET pump /{x}/*\n  x text like [a-r]+", None),
        (
            "any pump /{x}/exec\n  x text like prod-.*",
            "POST pump /{name}/exec\n  name text like [a-z]+-1",
            Some("POST http://10.0.0.5/prod-1/exec"),
        ),
        ("GET pump /", "POST pump /", None),
        ("any pump /\n  query\n    force yes", "GET pump /\n  query anything", Some("/?force=true")),
        ("any pump /\n  query\n    force yes", "GET pump /\n  query\n    force optional no", None),
        ("any pump /\n  when heat > 90", "GET pump /\n  when heat < 50", None),
        ("any pump /\n  when heat > 90", "GET pump /\n  when heat >= 50", Some("when heat is 91")),
        // Without a value it cannot be known.
        ("any pump /\n  when heat > 90", "GET pump /", Some("GET http://10.0.0.5/")),
        ("any http://10.0.0.5/*", "GET https://*.pump.se/*", None),
        ("any https://a.pump.se/*", "GET https://*.pump.se/x", Some("GET https://a.pump.se/x")),
        (
            "POST pump /\n  body\n    pods list\n      image text like evil/.*",
            "POST pump /\n  body\n    pods list up to 3\n      image text like (evil|good)/[a-z]",
            Some("{\"pods\":[{\"image\":\"evil/a\"}]}"),
        ),
        (
            "POST pump /\n  body\n    pods list\n      image text like evil/.*",
            "POST pump /\n  body\n    pods list up to 3\n      image text like good/[a-z]",
            None,
        ),
    ] {
        let rules = rules(&[("common", &format!("{common}never {never}")), ("x", &format!("allow {allow}"))]);
        let problems = check(&rules);
        match example {
            None => assert_eq!(problems, [], "never {never}\nallow {allow}"),
            Some(example) => {
                assert_eq!(problems.len(), 1, "never {never}\nallow {allow}");
                assert!(problems[0].text.contains(example), "{} should have {example}", problems[0].text);
            }
        }
    }
}

#[test]
fn a_rule_that_can_never_apply_is_found() {
    let common = "reading heat number 0 to 100\n  GET https://a.se/\n  body.heat\n  at most 1 seconds old";
    for allow in ["when heat < 5 and heat > 7", "when heat > 100"] {
        let rules = rules(&[("common", common), ("x", &format!("allow GET https://a.se/\n  {allow}"))]);
        assert_eq!(check(&rules)[0].text, "this rule can never allow anything", "{allow}");
    }
}

/// The checker should have refused such rules. If it did not, they still
/// hold.
#[test]
fn a_promise_also_holds_for_each_request() {
    let rules = rules(&[
        ("common", "never PUT https://a.se/\n  body\n    percent above 80"),
        ("x", "allow PUT https://a.se/\n  body\n    percent number"),
    ]);
    let decided = |body: &str| {
        let head = "PUT https://a.se/\ncontent-type: application/json";
        let request = Request::parse(head, body.as_bytes()).unwrap();
        match decide(&rules, "x", &request, &BTreeMap::new(), &Counters::default(), 0) {
            Decision::Allowed(_) => "allowed".to_string(),
            Decision::Stopped(why) => why,
        }
    };
    assert_eq!(decided(r#"{"percent":80}"#), "allowed");
    assert_eq!(decided(r#"{"percent":81}"#), "a promise says never (common.rules, line 1)");
}

#[test]
fn abilities_can_be_read() {
    let rules = rules(&[("common", COMMON), ("conveyor", CONVEYOR), ("wget", WGET)]);
    let expected = r#"conveyor may
  GET https://conveyor.local/status on a private network
  PUT https://conveyor.local/speed on a private network, at most 2 per minute
    only when vibration is number below 7
    body.percent is number 0 to 80
    body.mode is "auto" or "manual", may be left out
    body.ramp.seconds is whole number 2 to 30
    body.ramp may be left out
  PUT https://conveyor.local/speed on a private network
    body.percent is number 0 to 0
  POST https://conveyor.local/orders/{id} on a private network
    {id} is text like [A-Z]{2}-[0-9]{6}
    after ?, urgent is yes-or-no, may be left out
    body.lines is a list up to 2
    body.lines[].name is text up to 5
wget may
  GET https://www.aftonbladet.se/*, at most 3 per hour"#;
    assert_eq!(abilities(&rules).join("\n"), expected);
}
