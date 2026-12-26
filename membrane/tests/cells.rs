//! Rules between cells: what leaves for another one, and what comes in.

use std::collections::BTreeMap;

use cellsh_membrane::{
    Accept, Counters, Decision, Json, Keep, Request, Rules, abilities, check, decide, receive,
};

const COMMON: &str = r#"
site pump cell://pump

never PUT pump /setpoint
  body
    celsius above 30

accept PUT agent /setpoint
  at most 2 per minute
  body
    celsius number 15 to 25
  reply
    ok yes
  run /setpoint.sh "$1"
  with wget and kubectl
  answer within 20 seconds
"#;

const PUMP: &str = r#"
accept GET agent /temperature
  reply
    celsius number
  valid for 1 minute
accept GET cell://k8s/temperature
  reply
    celsius number
  valid for 1 minute
accept POST k8s /events
  body text up to 100
  keep 20
  valid for 2 hours
accept PUT k8s /load
  body number
  keep latest
accept PUT k8s /stop
"#;

const WGET: &str = r#"
allow PUT pump /setpoint
  body
    celsius number 15 to 25
  reply
    ok yes-or-no
allow GET cell://pump/temperature
  reply
    celsius number
"#;

fn parse(files: &[(&str, &str)]) -> Result<Rules, String> {
    let files: Vec<_> = files.iter().map(|(name, text)| (name.to_string(), text.to_string())).collect();
    Rules::parse(&files)
}

fn rules() -> Rules {
    let rules = parse(&[("common", COMMON), ("pump", PUMP), ("wget", WGET)]).unwrap();
    assert_eq!(check(&rules), []);
    rules
}

fn request(line: &str, body: &str) -> Request {
    let head = if body.is_empty() { line.into() } else { format!("{line}\ncontent-type: application/json") };
    Request::parse(&head, body.as_bytes()).unwrap()
}

/// What comes in, by the cell that is the host.
fn comes<'a>(rules: &'a Rules, line: &str, body: &str) -> Result<&'a Accept, String> {
    receive(rules, &request(line, body), &Counters::default(), 0)
}

#[test]
fn another_cell_is_a_site() {
    let rules = rules();
    let goes = |line: &str, body: &str| {
        let decision =
            decide(&rules, "wget", &request(line, body), &BTreeMap::new(), &Counters::default(), 0);
        match decision {
            Decision::Allowed(rule) => Ok(rule.fits_reply(&Json::parse(r#"{"ok":true}"#).unwrap()).is_ok()),
            Decision::Stopped(why) => Err(why),
        }
    };
    assert_eq!(goes("PUT cell://pump/setpoint", r#"{"celsius":21}"#), Ok(true));
    // A number, so the same command can be sent again.
    assert_eq!(goes("PUT cell://pump/setpoint\nidempotency-key: 7", r#"{"celsius":21}"#), Ok(true));
    assert_eq!(goes("GET cell://pump/temperature", ""), Ok(false));
    assert_eq!(goes("GET cell://pump/temperature?follow", ""), Ok(false));
    for (line, body) in [
        ("PUT cell://pump/setpoint", r#"{"celsius":26}"#),
        ("PUT cell://pump/setpoint\nx-note: secret", r#"{"celsius":21}"#),
        ("PUT cell://other/setpoint", r#"{"celsius":21}"#),
        ("PUT http://pump/setpoint", r#"{"celsius":21}"#),
        ("GET cell://pump/temperature?follow=secret", ""),
        ("GET cell://pump/temperature?x", ""),
    ] {
        assert!(goes(line, body).is_err(), "{line}");
    }
}

#[test]
fn what_comes_in_needs_a_rule_too() {
    let rules = rules();
    let accept = comes(&rules, "PUT cell://agent/setpoint", r#"{"celsius":21}"#).unwrap();
    let run = accept.run.as_ref().unwrap();
    assert_eq!(run.line, r#"/setpoint.sh "$1""#);
    assert_eq!(run.with, ["wget", "kubectl"]);
    assert_eq!((accept.keep, accept.seconds, accept.place.as_str()), (Keep::Nothing, 20, "setpoint"));
    assert!(accept.rule.fits_reply(&Json::parse(r#"{"ok":true}"#).unwrap()).is_ok());
    let secret = accept.rule.fits_reply(&Json::parse(r#"{"ok":true,"key":"abc"}"#).unwrap());
    assert_eq!(secret.unwrap_err(), "reply.key is not allowed");

    let events = comes(&rules, "POST cell://k8s/events", r#""a pod ended""#).unwrap();
    assert_eq!((events.keep, events.valid), (Keep::Queue(20), Some(7200)));
    assert_eq!(comes(&rules, "PUT cell://k8s/load", "3").unwrap().keep, Keep::Latest);
    let stop = comes(&rules, "PUT cell://k8s/stop", "").unwrap();
    assert_eq!(stop.rule.fits_reply(&Json::Null).unwrap_err(), "the rule says nothing of a reply");
    assert!(comes(&rules, "GET cell://k8s/temperature", "").unwrap().is_state());

    for (line, body, why) in [
        (
            "PUT cell://agent/setpoint",
            r#"{"celsius":26}"#,
            "body.celsius is 26, but may be number 15 to 25 (common.rules, line 8)",
        ),
        ("PUT cell://k8s/setpoint", r#"{"celsius":21}"#, "no rule accepts this"),
        ("PUT cell://agent/temperature", "1", "only GET is allowed there (pump.rules, line 2)"),
        ("POST cell://agent/events", r#""x""#, "no rule accepts this"),
    ] {
        assert_eq!(comes(&rules, line, body).unwrap_err(), why);
    }
}

#[test]
fn uses_by_others_are_counted() {
    let rules = rules();
    let mut counters = Counters::default();
    let request = request("PUT cell://agent/setpoint", r#"{"celsius":21}"#);
    for now in [1000, 2000] {
        let accept = receive(&rules, &request, &counters, now).unwrap();
        counters.count(&accept.rule, now);
    }
    assert!(receive(&rules, &request, &counters, 3000).unwrap_err().contains("at most 2 per minute"));
    assert!(receive(&rules, &request, &counters, 61_000).is_ok());
}

#[test]
fn a_promise_is_also_about_what_comes_in() {
    let common = "never any cell://agent/setpoint\n  body\n    celsius above 30\n\
                  accept PUT agent /setpoint\n  body\n    celsius number\n  run /x.sh\n";
    let problems = check(&parse(&[("common", common)]).unwrap());
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].line, 4);
    assert!(problems[0].text.contains("example: PUT cell://agent/setpoint"), "{}", problems[0].text);
}

#[test]
fn abilities_tell_what_others_may() {
    let expected = r#"wget may
  PUT cell://pump/setpoint
    body.celsius is number 15 to 25
    reply.ok is yes-or-no
  GET cell://pump/temperature
    reply.celsius is number
others may
  PUT /setpoint from agent, at most 2 per minute
    body.celsius is number 15 to 25
    reply.ok is yes
    starts: /setpoint.sh "$1"
    in which only wget and kubectl may send requests
    is answered within 20 seconds
  GET /temperature from agent
    reply.celsius is number
    gives what pump said last
    is too old after 1 minute
  GET /temperature from k8s
    reply.celsius is number
    gives what pump said last
    is too old after 1 minute
  POST /events from k8s
    body is text up to 100
    goes to pump
    waits in order, up to 20
    is too old after 2 hours
  PUT /load from k8s
    body is number
    goes to pump
    waits if nobody is there, only the newest
  PUT /stop from k8s
    goes to pump
    is answered within 30 seconds"#;
    assert_eq!(abilities(&rules()).join("\n"), expected);
}

#[test]
fn wrong_rules_are_explained() {
    for (name, text, why) in [
        ("pump", "accept PUT https://a.se/x", "line 1: only other cells can ask"),
        ("pump", "accept PUT agent", "the path is missing"),
        ("pump", "accept PUT agent /a/b", "after the cell is one name"),
        ("pump", "accept PUT agent /{x}\n  x number", "after the cell is one name"),
        ("pump", "accept PUT agent /*", "after the cell is one name"),
        ("pump", "accept PUT agent /x\n  run /x.sh", "a run is not for one program"),
        ("common", "accept PUT agent /x", "without a run, this belongs in the file of the program"),
        ("pump", "accept PUT agent /x\n  with wget", "but there is no run"),
        ("pump", "accept PUT agent /x\n  keep 5", "Say how long they count"),
        ("pump", "accept PUT agent /x\n  keep 0\n  valid for 1 hour", "line 2: write it as: keep latest"),
        ("pump", "accept PUT agent /x\n  keep latest\n  keep latest", "line 3: this is there twice"),
        ("pump", "accept PUT agent /x\n  keep latest\n  reply number", "there is no reply"),
        ("pump", "accept PUT agent /x\n  valid for 1 hour", "Did you mean: answer within"),
        ("pump", "accept PUT agent /x\n  answer within 2 days", "from 1 second to 1 hour"),
        ("pump", "accept PUT agent /x\n  answer within 2 weeks", "write a time as"),
        ("pump", "accept PUT agent /x\n  query\n    a number", "there is only a body and a reply"),
        ("pump", "accept PUT agent /x\n  body form\n    a number", "a body is JSON"),
        ("pump", "accept GET agent /x", "needs a reply"),
        ("pump", "accept GET or PUT agent /x", "a rule of its own for GET"),
        ("pump", "accept PUT agent /x\naccept PUT k8s /x\n  keep latest", "line 2: /x is used in"),
        ("pump", "allow GET cell://*.a/x", "is the name of one cell"),
        ("pump", "allow GET cell://10.0.0.1/x", "is the name of one cell"),
        ("pump", "allow GET https://a.se/\n  reply number", "only in an allow for another cell"),
        ("common", "never PUT cell://a/x\n  reply number", "only in an allow for another cell"),
        ("common", "site a cell://a\n  local", "belongs to nothing"),
    ] {
        let error = parse(&[(name, text)]).err().unwrap_or_else(|| panic!("this should be wrong:\n{text}"));
        assert!(error.contains(why), "{text}\n  gave: {error}\n  not: {why}");
    }
}
