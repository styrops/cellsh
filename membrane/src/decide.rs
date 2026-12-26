//! The decision about one request.

use std::collections::BTreeMap;

use crate::json::{Json, shorten};
use crate::number::Number;
use crate::request::{Body, FORM, PLAIN, Request, is_control};
use crate::rules::*;

/// A measured value, and when it was measured in milliseconds.
#[derive(Clone, Debug)]
pub struct Measured {
    pub value: Json,
    pub at: u64,
}

/// When each rule with a limit was used, in milliseconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Counters(pub BTreeMap<String, Vec<u64>>);

impl Counters {
    /// A time in the future still counts, so setting the clock back gives
    /// nothing.
    fn used(&self, key: &str, limit: &Limit, now: u64) -> usize {
        let since = now.saturating_sub(limit.seconds * 1000);
        self.0.get(key).map_or(0, |times| times.iter().filter(|time| **time > since || since == 0).count())
    }

    /// Notes that a rule is used, before the request is sent.
    pub fn count(&mut self, rule: &Rule, now: u64) {
        if let Some(limit) = &rule.limit {
            let since = now.saturating_sub(limit.seconds * 1000);
            let times = self.0.entry(rule.key()).or_default();
            times.retain(|time| *time > since || since == 0);
            times.push(now);
        }
    }
}

#[derive(Debug)]
pub enum Decision<'a> {
    /// By this rule.
    Allowed(&'a Rule),
    /// With the reason, which is not for those in the cell.
    Stopped(String),
}

/// Decides whether a command may send a request. `now` is in milliseconds.
pub fn decide<'a>(
    rules: &'a Rules,
    command: &str,
    request: &Request,
    readings: &BTreeMap<String, Measured>,
    counters: &Counters,
    now: u64,
) -> Decision<'a> {
    let mut reason = (0, format!("no rule lets {command} do this"));
    let mut allowed = None;
    for rule in rules.allows.iter().filter(|rule| rule.file == command) {
        match allows(rule, rules, request, readings, counters, now) {
            Ok(()) => {
                allowed = Some(rule);
                break;
            }
            // The rule that came closest explains it best.
            Err((step, why)) if step > reason.0 => reason = (step, format!("{why} ({})", rule.place())),
            Err(_) => {}
        }
    }
    let Some(allowed) = allowed else { return Decision::Stopped(reason.1) };
    // Rules that break a promise are not accepted. This is a second barrier.
    match rules.nevers.iter().find(|never| breaks(never, rules, request, readings, now)) {
        Some(never) => Decision::Stopped(format!("a promise says never ({})", never.place())),
        None => Decision::Allowed(allowed),
    }
}

/// Decides whether something from another cell comes in, which is the host of
/// the request.
pub fn receive<'a>(
    rules: &'a Rules,
    request: &Request,
    counters: &Counters,
    now: u64,
) -> Result<&'a Accept, String> {
    let readings = BTreeMap::new();
    let mut reason = (0, "no rule accepts this".to_string());
    for accept in &rules.accepts {
        match allows(&accept.rule, rules, request, &readings, counters, now) {
            Ok(()) => {
                let broken = rules.nevers.iter().find(|never| breaks(never, rules, request, &readings, now));
                return match broken {
                    Some(never) => Err(format!("a promise says never ({})", never.place())),
                    None => Ok(accept),
                };
            }
            Err((step, why)) if step > reason.0 => {
                reason = (step, format!("{why} ({})", accept.rule.place()));
            }
            Err(_) => {}
        }
    }
    Err(reason.1)
}

fn current<'a>(
    rules: &Rules,
    readings: &'a BTreeMap<String, Measured>,
    name: &str,
    now: u64,
) -> Result<&'a Json, String> {
    let reading = rules.readings.iter().find(|reading| reading.name == name);
    let (Some(reading), Some(measured)) = (reading, readings.get(name)) else {
        return Err(format!("there is no value for {name}"));
    };
    match now.checked_sub(measured.at) {
        Some(age) if age <= reading.seconds * 1000 => {}
        _ => return Err(format!("the value for {name} is too old")),
    }
    fits(&reading.value, &measured.value, name)?;
    Ok(&measured.value)
}

fn path_step(rule: &Rule, request: &Request) -> Option<Result<(), String>> {
    let mut given = request.url.path.iter();
    let mut result = Ok(());
    for segment in &rule.path {
        let part = given.next()?;
        match segment {
            Segment::Exactly(text) if text == part => {}
            Segment::Exactly(_) => return None,
            // An empty part only stands for the slash at the end.
            Segment::Any { .. } if part.is_empty() => return None,
            Segment::Any { name, value } => {
                if let Err(why) = fits_text(value, part, name) {
                    result = result.and(Err(why));
                }
            }
            Segment::Rest => return Some(result),
        }
    }
    given.next().is_none().then_some(result)
}

/// Whether one rule allows a request. If not, the number of the step that
/// failed, and why.
pub fn allows(
    rule: &Rule,
    rules: &Rules,
    request: &Request,
    readings: &BTreeMap<String, Measured>,
    counters: &Counters,
    now: u64,
) -> Result<(), (u32, String)> {
    let path = if rule.site.covers(&request.url) { path_step(rule, request) } else { None };
    let Some(path) = path else { return Err((0, String::new())) };
    if !rule.methods.contains(&request.method) {
        return Err((1, format!("only {} is allowed there", rule.methods.join(" or "))));
    }
    path.map_err(|why| (2, why))?;
    if let Fields::These(fields) = &rule.query {
        fits_fields(fields, &request.url.query, "in the address, ").map_err(|why| (3, why))?;
    }
    fits_fields(&rule.headers, &request.headers, "the header ").map_err(|why| (4, why))?;
    fits_body(rule, request).map_err(|why| (5, why))?;
    for condition in &rule.when {
        let value = current(rules, readings, &condition.reading, now).map_err(|why| (6, why))?;
        fits(&condition.value, value, &condition.reading).map_err(|why| (6, why))?;
    }
    match &rule.limit {
        Some(limit) if counters.used(&rule.key(), limit, now) >= limit.count => {
            Err((7, format!("it was used {limit} already")))
        }
        _ => Ok(()),
    }
}

fn fits_body(rule: &Rule, request: &Request) -> Result<(), String> {
    let usual = match &rule.body {
        BodyRule::Empty => "",
        BodyRule::Json(_) => "application/json",
        BodyRule::Form(_) => FORM,
        BodyRule::Plain(_) => PLAIN,
    };
    let given = &request.content_type;
    let is_right =
        if rule.content_types.is_empty() { given == usual } else { rule.content_types.contains(given) };
    match (&rule.body, &request.body) {
        (BodyRule::Empty, Body::Empty) => Ok(()),
        (BodyRule::Empty, _) => Err("a body is not allowed".to_string()),
        (_, Body::Empty) => Err("the body is missing".to_string()),
        _ if !is_right => Err(format!("the body cannot be of the type {given}")),
        (BodyRule::Json(value), Body::Json(json)) => fits(value, json, "body"),
        (BodyRule::Form(fields), Body::Form(given)) => fits_fields(fields, given, "body."),
        (BodyRule::Plain(value), Body::Plain(text)) => fits_text(value, text, "body"),
        _ => Err("the body is of another kind".to_string()),
    }
}

/// Fields whose values are texts.
fn fits_fields(fields: &[Field], given: &[(String, String)], place: &str) -> Result<(), String> {
    for (name, text) in given {
        let field = fields.iter().find(|field| field.name == *name);
        let field = field.ok_or_else(|| format!("{place}{} is not allowed", show(name)))?;
        fits_text(&field.value, text, &format!("{place}{}", show(name)))?;
    }
    let missing =
        fields.iter().find(|field| !field.optional && !given.iter().any(|(name, _)| *name == field.name));
    missing.map_or(Ok(()), |field| Err(format!("{place}{} is missing", show(&field.name))))
}

/// A name from outside, in quotes only if it is unusual.
fn show(name: &str) -> String {
    if crate::request::is_token(name) && name.len() <= 60 { name.to_string() } else { shorten(name) }
}

fn is_text(text: &str) -> bool {
    !text.contains(|c| is_control(c) && !matches!(c, '\n' | '\t'))
}

fn wrong(value: &Value, given: &str, name: &str) -> Result<(), String> {
    Err(format!("{name} is {given}, but may be {value}"))
}

/// Whether a text is one that a value stands for.
pub fn fits_text(value: &Value, text: &str, name: &str) -> Result<(), String> {
    let fits = match value {
        Value::Anything => true,
        Value::Number(range) => Number::parse_plain(text).is_some_and(|number| range.holds(number)),
        Value::Choice(choices) => choices.iter().any(|choice| choice == text),
        Value::Text { longest, pattern } => {
            is_text(text)
                && longest.is_none_or(|longest| text.chars().count() <= longest)
                && pattern.as_ref().is_none_or(|pattern| pattern.matches(text))
        }
        Value::Bool(wanted) => match text {
            "true" => *wanted != Some(false),
            "false" => *wanted != Some(true),
            _ => false,
        },
        Value::List { .. } | Value::Fields(_) => false,
    };
    if fits { Ok(()) } else { wrong(value, &shorten(text), name) }
}

/// The same for JSON, where a number is not a text.
pub fn fits(value: &Value, given: &Json, name: &str) -> Result<(), String> {
    match (value, given) {
        (Value::Anything, _) => Ok(()),
        (Value::Number(range), Json::Number(number)) if range.holds(*number) => Ok(()),
        (Value::Choice(_) | Value::Text { .. }, Json::Text(text)) => fits_text(value, text, name),
        (Value::Bool(wanted), Json::Bool(given)) if wanted.is_none_or(|wanted| wanted == *given) => Ok(()),
        (Value::List { longest, item }, Json::List(items)) => {
            if items.len() > *longest {
                return Err(format!("{name} has {} items, but may have {longest}", items.len()));
            }
            items
                .iter()
                .enumerate()
                .try_for_each(|(number, given)| fits(item, given, &format!("{name}[{number}]")))
        }
        (Value::Fields(fields), Json::Fields(given)) => {
            for (key, inner) in given {
                let field = fields.iter().find(|field| field.name == *key);
                let place = format!("{name}.{}", show(key));
                fits(&field.ok_or_else(|| format!("{place} is not allowed"))?.value, inner, &place)?;
            }
            let missing = fields
                .iter()
                .find(|field| !field.optional && !given.iter().any(|(name, _)| *name == field.name));
            missing.map_or(Ok(()), |field| Err(format!("{name}.{} is missing", show(&field.name))))
        }
        (Value::Fields(_), _) => Err(format!("{name} has no fields")),
        (Value::List { .. }, _) => Err(format!("{name} is not a list")),
        _ => wrong(value, &shorten_json(given), name),
    }
}

fn shorten_json(given: &Json) -> String {
    match given {
        Json::Text(text) => shorten(text),
        Json::List(_) => "a list".to_string(),
        Json::Fields(_) => "a group of fields".to_string(),
        given => given.to_string(),
    }
}

/// Whether a request is one that a `never` is about. In doubt it is: a value
/// of another kind than the promise speaks of also breaks it, since a device
/// may take the text "95" for a number.
pub fn breaks(
    never: &Rule,
    rules: &Rules,
    request: &Request,
    readings: &BTreeMap<String, Measured>,
    now: u64,
) -> bool {
    (never.methods.is_empty() || never.methods.contains(&request.method))
        && never.site.covers(&request.url)
        && breaks_path(&never.path, &request.url.path)
        && match &never.query {
            Fields::Anything => true,
            Fields::These(fields) => breaks_fields(fields, &request.url.query),
        }
        && breaks_fields(&never.headers, &request.headers)
        && never.when.iter().all(|condition| {
            current(rules, readings, &condition.reading, now)
                .map_or(true, |value| breaks_json(&condition.value, value))
        })
        && match (&never.body, &request.body) {
            (BodyRule::Empty, _) => true,
            (_, Body::Empty) => false,
            (BodyRule::Json(value), Body::Json(json)) => breaks_json(value, json),
            // Fields are fields, also in a form.
            (BodyRule::Json(Value::Fields(fields)) | BodyRule::Form(fields), Body::Form(given)) => {
                breaks_fields(fields, given)
            }
            (BodyRule::Form(fields), Body::Json(json)) => breaks_json(&Value::Fields(fields.clone()), json),
            (BodyRule::Plain(value), Body::Plain(text)) => breaks_text(value, text),
            _ => true,
        }
}

fn breaks_path(path: &[Segment], given: &[String]) -> bool {
    let mut given = given.iter();
    for segment in path {
        let Some(part) = given.next() else { return false };
        let same = match segment {
            Segment::Exactly(text) => text == part,
            Segment::Any { value, .. } => !part.is_empty() && breaks_text(value, part),
            Segment::Rest => return true,
        };
        if !same {
            return false;
        }
    }
    given.next().is_none()
}

fn breaks_fields(fields: &[Field], given: &[(String, String)]) -> bool {
    fields
        .iter()
        .all(|field| given.iter().any(|(name, text)| *name == field.name && breaks_text(&field.value, text)))
}

pub fn breaks_text(value: &Value, text: &str) -> bool {
    match value {
        Value::Number(range) => Number::parse_plain(text).is_none_or(|number| range.holds(number)),
        Value::Bool(_) if !matches!(text, "true" | "false") => true,
        Value::List { .. } | Value::Fields(_) => true,
        value => fits_text(value, text, "").is_ok(),
    }
}

pub fn breaks_json(value: &Value, given: &Json) -> bool {
    match (value, given) {
        (Value::Anything, _) => true,
        (Value::Number(range), Json::Number(number)) => range.holds(*number),
        (Value::Choice(_) | Value::Text { .. }, Json::Text(text)) => breaks_text(value, text),
        (Value::Bool(wanted), Json::Bool(given)) => wanted.is_none_or(|wanted| wanted == *given),
        (Value::List { item, .. }, Json::List(items)) => items.iter().any(|given| breaks_json(item, given)),
        (Value::Fields(fields), Json::Fields(_)) => fields
            .iter()
            .all(|field| given.field(&field.name).is_some_and(|given| breaks_json(&field.value, given))),
        _ => true,
    }
}
