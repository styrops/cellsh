//! Checks rules before they are used: whether any request that is allowed
//! breaks a promise. No requests are tried. A rule says for each part of a
//! request which values it may have, and a `never` does the same. Some
//! request is allowed and breaks the promise exactly if the two have a value
//! in common in every part.

use std::collections::BTreeMap;

use crate::decide::{Counters, Measured, allows, breaks, breaks_json, breaks_text, fits, fits_text};
use crate::json::Json;
use crate::number::Number;
use crate::pattern::{Common, Pattern, common};
use crate::request::{Body, FORM, PLAIN, Request, Scheme, Url, is_segment};
use crate::rules::*;

/// Something in the rules that must be changed before they can be used.
#[derive(Debug, PartialEq)]
pub struct Problem {
    pub file: String,
    pub line: usize,
    pub text: String,
}

/// Something that both allow.
enum Meet<T> {
    Nothing,
    Example(T),
    /// It cannot be told, so the promise is not proved.
    Unknown,
}

use Meet::{Example, Nothing, Unknown};

impl<T> Meet<T> {
    fn map<U>(self, change: impl FnOnce(T) -> U) -> Meet<U> {
        match self {
            Nothing => Nothing,
            Example(value) => Example(change(value)),
            Unknown => Unknown,
        }
    }

    fn some(value: Option<T>) -> Self {
        value.map_or(Nothing, Example)
    }
}

/// All of them together. If one part has nothing in common, nothing has.
fn all<T>(parts: impl IntoIterator<Item = Meet<T>>) -> Meet<Vec<T>> {
    let mut examples = Vec::new();
    let mut known = true;
    for part in parts {
        match part {
            Nothing => return Nothing,
            Example(value) => examples.push(value),
            Unknown => known = false,
        }
    }
    if known { Example(examples) } else { Unknown }
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Json,
    Text,
    Path,
}

/// What can be one part of a path, see `is_segment`.
const SEGMENT: &str = r"[^/\\%.\n\t][^/\\%\n\t]*|\.[^/\\%.\n\t][^/\\%\n\t]*|\.\.[^/\\%\n\t]+";

struct Checker<'a> {
    rules: &'a Rules,
    segment: Pattern,
}

/// What a value in an address or a form looks like.
fn written(value: Json) -> String {
    match value {
        Json::Text(text) => text,
        other => other.to_string(),
    }
}

impl Checker<'_> {
    /// Whether a value is really allowed and, if there is a promise, breaks it.
    fn holds(&self, allow: &Value, never: Option<&Value>, value: &Json, place: Place) -> bool {
        if place == Place::Json {
            return fits(allow, value, "").is_ok() && never.is_none_or(|never| breaks_json(never, value));
        }
        let text = written(value.clone());
        fits_text(allow, &text, "").is_ok()
            && never.is_none_or(|never| breaks_text(never, &text))
            && (place != Place::Path || is_segment(&text))
    }

    /// The first of some values that holds.
    fn first(&self, allow: &Value, never: Option<&Value>, values: Vec<Json>, place: Place) -> Option<Json> {
        values.into_iter().find(|value| self.holds(allow, never, value, place))
    }

    fn text(&self, texts: [&Value; 2], place: Place) -> Meet<Json> {
        let (mut patterns, mut most) = (Vec::new(), usize::MAX);
        for value in texts {
            if let Value::Text { longest, pattern } = value {
                patterns.extend(pattern.as_deref());
                most = most.min(longest.unwrap_or(usize::MAX));
            }
        }
        if place == Place::Path {
            patterns.push(&self.segment);
        }
        match common(&patterns, most) {
            Common::Text(text) => Example(Json::Text(text)),
            Common::Nothing => Nothing,
            Common::Unknown => Unknown,
        }
    }

    /// A value that is allowed and, if there is a promise, breaks it.
    fn value(&self, allow: &Value, never: Option<&Value>, place: Place) -> Meet<Json> {
        let texts = |choices: &[String]| choices.iter().cloned().map(Json::Text).collect::<Vec<_>>();
        let choices = |value: &Value| match value {
            Value::Choice(choices) => Some(texts(choices)),
            Value::Bool(_) if place != Place::Json => Some(texts(&["true".to_string(), "false".to_string()])),
            Value::Bool(_) => Some(vec![Json::Bool(true), Json::Bool(false)]),
            _ => None,
        };
        // A few values can be tried one by one.
        if let Some(values) = choices(allow) {
            return Meet::some(self.first(allow, never, values, place));
        }
        let any = Value::Text { longest: None, pattern: None };
        let Some(never) = never else {
            return match allow {
                Value::Number(range) => {
                    range.example().map_or(Unknown, |number| Example(Json::Number(number)))
                }
                Value::Text { .. } => self.text([allow, &any], place),
                Value::List { .. } => Example(Json::List(Vec::new())),
                Value::Fields(fields) => self.fields(fields, &[], place).map(Json::Fields),
                _ => Example(Json::Number(Number::from(1))),
            };
        };
        match (allow, never) {
            (_, Value::Anything) => self.value(allow, None, place),
            (Value::Anything, _) => {
                // Something that the promise is about, or of another kind.
                let example = match never {
                    Value::Number(range) => range.example().map(Json::Number),
                    Value::Choice(choices) => choices.first().cloned().map(Json::Text),
                    Value::Bool(value) => Some(Json::Bool(value.unwrap_or(true))),
                    Value::Text { .. } => return self.text([never, &any], place),
                    _ => Some(Json::Null),
                };
                match example.filter(|example| self.holds(allow, Some(never), example, place)) {
                    Some(example) => Example(example),
                    None => Unknown,
                }
            }
            (Value::Number(allow), Value::Number(never)) => {
                let both = allow.meet(never);
                if both.is_empty() {
                    return Nothing;
                }
                both.example().map_or(Unknown, |number| Example(Json::Number(number)))
            }
            (Value::Text { .. }, Value::Text { .. }) => self.text([allow, never], place),
            (Value::List { longest, item }, Value::List { item: broken, .. }) => match longest {
                0 => Nothing,
                _ => self.value(item, Some(broken), place).map(|value| Json::List(vec![value])),
            },
            (Value::Fields(fields), Value::Fields(broken)) => {
                self.fields(fields, broken, place).map(Json::Fields)
            }
            // The promise has a few values, which can be tried as well.
            (_, Value::Choice(_) | Value::Bool(_)) => {
                let found = self.first(allow, Some(never), choices(never).unwrap_or_default(), place);
                match (found, never) {
                    (Some(value), _) => Example(value),
                    // Texts are compared with texts, so there is nothing else.
                    (None, Value::Choice(_))
                        if place != Place::Json || matches!(allow, Value::Text { .. }) =>
                    {
                        Nothing
                    }
                    (None, _) => self.other(allow, never, place),
                }
            }
            _ => self.other(allow, never, place),
        }
    }

    /// Values of different kinds. Any value will do in JSON, where that
    /// breaks the promise. In a text it depends.
    fn other(&self, allow: &Value, never: &Value, place: Place) -> Meet<Json> {
        match self.value(allow, None, place) {
            Example(value) if self.holds(allow, Some(never), &value, place) => Example(value),
            Nothing => Nothing,
            _ => Unknown,
        }
    }

    fn fields(&self, allow: &[Field], never: &[Field], place: Place) -> Meet<Vec<(String, Json)>> {
        if never.iter().any(|broken| !allow.iter().any(|field| field.name == broken.name)) {
            return Nothing;
        }
        all(allow.iter().filter_map(|field| {
            let broken = never.iter().find(|broken| broken.name == field.name);
            (broken.is_some() || !field.optional).then(|| {
                self.value(&field.value, broken.map(|broken| &broken.value), place)
                    .map(|value| (field.name.clone(), value))
            })
        }))
    }

    fn text_fields(&self, allow: &[Field], never: &[Field]) -> Meet<Vec<(String, String)>> {
        self.fields(allow, never, Place::Text)
            .map(|fields| fields.into_iter().map(|(name, value)| (name, written(value))).collect())
    }

    fn path(&self, allow: &[Segment], never: Option<&[Segment]>) -> Meet<Vec<String>> {
        let rest = [Segment::Rest];
        let never = never.unwrap_or(&rest);
        let same = |text: &str| Example(text.to_string());
        let mut parts = Vec::new();
        for at in 0.. {
            parts.push(match (allow.get(at), never.get(at)) {
                (None, None) => break,
                (None, _) | (_, None) => return Nothing,
                (Some(Segment::Rest), Some(Segment::Rest)) => {
                    parts.push(same(""));
                    break;
                }
                // What is left of the other one decides.
                (Some(Segment::Rest), _) => {
                    parts.extend(never[at..].iter().map(|part| self.segment(part, None, true)));
                    break;
                }
                (_, Some(Segment::Rest)) => {
                    parts.extend(allow[at..].iter().map(|part| self.segment(part, None, false)));
                    break;
                }
                (Some(allowed), broken) => self.segment(allowed, broken, false),
            });
        }
        all(parts)
    }

    /// One part of a path. Without another one to compare with, `broken`
    /// tells that the part itself is from a `never`.
    fn segment(&self, part: &Segment, never: Option<&Segment>, broken: bool) -> Meet<String> {
        let anything = Value::Anything;
        match (part, never) {
            (Segment::Rest, _) => Example(String::new()),
            (Segment::Exactly(a), Some(Segment::Exactly(b))) => Meet::some((a == b).then(|| a.clone())),
            (Segment::Exactly(text), Some(Segment::Any { value, .. })) => {
                Meet::some((!text.is_empty() && breaks_text(value, text)).then(|| text.clone()))
            }
            (Segment::Any { value, .. }, Some(Segment::Exactly(text))) => {
                Meet::some((!text.is_empty() && fits_text(value, text, "").is_ok()).then(|| text.clone()))
            }
            (Segment::Exactly(text), _) => Example(text.clone()),
            (Segment::Any { value, .. }, Some(Segment::Any { value: never, .. })) => {
                self.value(value, Some(never), Place::Path).map(written)
            }
            (Segment::Any { value, .. }, _) if broken => {
                self.value(&anything, Some(value), Place::Path).map(written)
            }
            (Segment::Any { value, .. }, _) => self.value(value, None, Place::Path).map(written),
        }
    }

    fn body(&self, allow: &Rule, never: &BodyRule) -> Meet<Body> {
        let any = |value: &Value, place| self.value(value, None, place);
        match (&allow.body, never) {
            (BodyRule::Empty, BodyRule::Empty) => Example(Body::Empty),
            (BodyRule::Empty, _) => Nothing,
            (BodyRule::Json(value), BodyRule::Empty) => any(value, Place::Json).map(Body::Json),
            (BodyRule::Json(value), BodyRule::Json(broken)) => {
                self.value(value, Some(broken), Place::Json).map(Body::Json)
            }
            (BodyRule::Json(value), BodyRule::Form(fields)) => {
                self.value(value, Some(&Value::Fields(fields.clone())), Place::Json).map(Body::Json)
            }
            (BodyRule::Form(fields), BodyRule::Json(Value::Fields(broken)) | BodyRule::Form(broken)) => {
                self.text_fields(fields, broken).map(Body::Form)
            }
            (BodyRule::Plain(value), BodyRule::Plain(broken)) => {
                self.value(value, Some(broken), Place::Text).map(|value| Body::Plain(written(value)))
            }
            // Of another kind, which breaks the promise.
            (BodyRule::Json(value), BodyRule::Plain(_)) => any(value, Place::Json).map(Body::Json),
            (BodyRule::Form(fields), _) => self.text_fields(fields, &[]).map(Body::Form),
            (BodyRule::Plain(value), _) => any(value, Place::Text).map(|value| Body::Plain(written(value))),
        }
    }

    /// Values of the readings for which the rule applies and, if there is a
    /// promise, breaks it.
    fn readings(&self, allow: &Rule, never: Option<&Rule>) -> Meet<BTreeMap<String, Measured>> {
        let never = never.map_or(&[][..], |never| &never.when);
        let values = self.rules.readings.iter().filter_map(|reading| {
            let about = |rule: &[Condition]| {
                rule.iter().filter(|condition| condition.reading == reading.name).count() > 0
            };
            // Without a condition the value may be missing, and that breaks
            // the promise as well.
            about(&allow.when).then(|| {
                let conditions = || allow.when.iter().chain(never).filter(|c| c.reading == reading.name);
                let holds = |value: &Json| {
                    fits(&reading.value, value, "").is_ok()
                        && conditions().all(|condition| fits(&condition.value, value, "").is_ok())
                };
                let found = match &reading.value {
                    Value::Number(range) => {
                        let range =
                            conditions().fold(range.clone(), |range, condition| match &condition.value {
                                Value::Number(other) => range.meet(other),
                                _ => range,
                            });
                        if range.is_empty() {
                            return Nothing;
                        }
                        match range.example() {
                            Some(number) => Some(Json::Number(number)),
                            None => return Unknown,
                        }
                    }
                    Value::Choice(choices) => choices.iter().cloned().map(Json::Text).find(holds),
                    _ => [true, false].map(Json::Bool).into_iter().find(holds),
                };
                Meet::some(found.map(|value| (reading.name.clone(), Measured { value, at: 0 })))
            })
        });
        all(values).map(|values| values.into_iter().collect())
    }

    fn host(&self, allow: &Site, never: Option<&Site>) -> Option<String> {
        let own = |site: &Site| {
            if site.wildcard { format!("www.{}", site.host) } else { site.host.clone() }
        };
        let Some(never) = never else { return Some(own(allow)) };
        let same = allow.scheme == never.scheme && allow.port == never.port;
        // The one that says more decides.
        [own(allow), own(never)]
            .into_iter()
            .find(|host| same && allow.covers_host(host) && never.covers_host(host))
    }

    /// A request that the rule allows and, if there is one, breaks a promise.
    fn request(&self, allow: &Rule, never: Option<&Rule>) -> Meet<(Request, BTreeMap<String, Measured>)> {
        let Some(host) = self.host(&allow.site, never.map(|never| &never.site)) else { return Nothing };
        let methods = never.map_or(&[][..], |never| &never.methods);
        let method = allow.methods.iter().find(|method| methods.is_empty() || methods.contains(method));
        let Some(method) = method else { return Nothing };
        let path = self.path(&allow.path, never.map(|never| &never.path[..]));
        let nothing = Fields::These(Vec::new());
        let query = match (&allow.query, never.map_or(&nothing, |never| &never.query)) {
            (Fields::These(fields), Fields::These(broken)) => self.text_fields(fields, broken),
            (Fields::These(fields), Fields::Anything) => self.text_fields(fields, &[]),
            (Fields::Anything, Fields::These(broken)) => {
                let anything = |field: &Field| Field { value: Value::Anything, ..field.clone() };
                self.text_fields(&broken.iter().map(anything).collect::<Vec<_>>(), broken)
            }
            (Fields::Anything, Fields::Anything) => Example(Vec::new()),
        };
        let headers = self.text_fields(&allow.headers, never.map_or(&[], |never| &never.headers));
        let body = self.body(allow, never.map_or(&BodyRule::Empty, |never| &never.body));
        let readings = self.readings(allow, never);
        // Nothing in any part is certain, also when another part is unknown.
        match (path, query, headers, body, readings) {
            (Nothing, ..)
            | (_, Nothing, ..)
            | (_, _, Nothing, ..)
            | (_, _, _, Nothing, _)
            | (.., Nothing) => Nothing,
            (Example(path), Example(query), Example(headers), Example(body), Example(readings)) => {
                let content_type = match &body {
                    Body::Empty => "",
                    Body::Json(_) => allow.content_types.first().map_or("application/json", String::as_str),
                    Body::Form(_) => FORM,
                    Body::Plain(_) => PLAIN,
                };
                let url = Url { scheme: allow.site.scheme, host, port: allow.site.port, path, query };
                let method = method.clone();
                Example((
                    Request { method, url, headers, content_type: content_type.to_string(), body },
                    readings,
                ))
            }
            _ => Unknown,
        }
    }
}

/// Everything that must be changed before the rules can be used.
pub fn check(rules: &Rules) -> Vec<Problem> {
    let checker = Checker { rules, segment: Pattern::new(SEGMENT).expect("the pattern is right") };
    let mut problems = Vec::new();
    for allow in rules.allows.iter().chain(rules.accepts.iter().map(|accept| &accept.rule)) {
        let mut problem = |text| problems.push(Problem { file: allow.file.clone(), line: allow.line, text });
        if let Nothing = checker.request(allow, None) {
            problem("this rule can never allow anything".to_string());
            continue;
        }
        for never in &rules.nevers {
            let place = never.place();
            match checker.request(allow, Some(never)) {
                Nothing => {}
                // An example is only shown if the decision agrees.
                Example((request, readings))
                    if allows(allow, rules, &request, &readings, &Counters::default(), 0).is_ok()
                        && breaks(never, rules, &request, &readings, 0) =>
                {
                    let mut text = format!("this rule breaks a promise ({place})\n  example: {request}");
                    if request.body != Body::Empty {
                        text.push_str(&format!("  {}", request.body()));
                    }
                    for (name, measured) in &readings {
                        text.push_str(&format!("\n  when {name} is {}", measured.value));
                    }
                    problem(text);
                }
                _ => problem(format!(
                    "it cannot be proved that this rule keeps a promise ({place}). Make the values in it simpler"
                )),
            }
        }
    }
    problems
}

/// What each command may do, in lines for a person to read.
pub fn abilities(rules: &Rules) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut last = "";
    for rule in &rules.allows {
        if rule.file != last {
            lines.push(format!("{} may", rule.file));
            last = &rule.file;
        }
        let limit = rule.limit.as_ref().map_or(String::new(), |limit| format!(", {limit}"));
        let private =
            if rule.site.local && !rule.site.name.is_empty() { " on a private network" } else { "" };
        let login =
            rule.site.login.as_ref().map_or(String::new(), |login| format!(" with the login {login}"));
        lines.push(format!("  {}{private}{login}{limit}", rule.target()));
        details(&mut lines, rule);
    }
    for accept in &rules.accepts {
        let Accept { rule, place, keep, run, seconds, valid } = accept;
        if last != "accept" {
            lines.push("others may".to_string());
            last = "accept";
        }
        let limit = rule.limit.as_ref().map_or(String::new(), |limit| format!(", {limit}"));
        lines.push(format!("  {} /{place} from {}{limit}", rule.methods.join(" or "), rule.site.host));
        details(&mut lines, rule);
        lines.push(match (run, keep) {
            (Some(run), _) => format!("    starts: {}", run.line),
            (None, _) if accept.is_state() => format!("    gives what {} said last", rule.file),
            (None, _) => format!("    goes to {}", rule.file),
        });
        if let Some(run) = run {
            lines.push(match run.with.as_slice() {
                [] => "    which may send nothing further".to_string(),
                with => format!("    in which only {} may send requests", with.join(" and ")),
            });
        }
        match keep {
            Keep::Nothing if accept.is_state() => {}
            Keep::Nothing => lines.push(format!("    is answered within {}", written_time(*seconds))),
            Keep::Latest => lines.push("    waits if nobody is there, only the newest".to_string()),
            Keep::Queue(count) => lines.push(format!("    waits in order, up to {count}")),
        }
        if let Some(valid) = valid {
            lines.push(format!("    is too old after {}", written_time(*valid)));
        }
    }
    lines
}

/// What a request may have in it.
fn details(lines: &mut Vec<String>, rule: &Rule) {
    for condition in &rule.when {
        lines.push(format!("    only when {} is {}", condition.reading, condition.value));
    }
    for segment in &rule.path {
        if let Segment::Any { name, value } = segment {
            lines.push(format!("    {{{name}}} is {value}"));
        }
    }
    match &rule.query {
        Fields::Anything => lines.push("    with anything after ?".to_string()),
        Fields::These(_) if rule.site.scheme == Scheme::Cell => {}
        Fields::These(fields) => describe(lines, "    after ?, ", fields),
    }
    let is_usual = |field: &Field| {
        field.name == NUMBER
            || field.name == "accept"
                && field.optional
                && matches!(field.value, Value::Text { longest: Some(200), pattern: None })
    };
    let headers: Vec<Field> = rule.headers.iter().filter(|field| !is_usual(field)).cloned().collect();
    describe(lines, "    header ", &headers);
    match &rule.body {
        BodyRule::Empty => {}
        BodyRule::Json(value) => describe_value(lines, "    body", value, false),
        BodyRule::Form(fields) => describe(lines, "    form ", fields),
        BodyRule::Plain(value) => lines.push(format!("    plain text: {value}")),
    }
    if let Some(reply) = &rule.reply {
        describe_value(lines, "    reply", reply, false);
    }
}

fn describe(lines: &mut Vec<String>, before: &str, fields: &[Field]) {
    for field in fields {
        describe_value(lines, &format!("{before}{}", field.name), &field.value, field.optional);
    }
}

fn describe_value(lines: &mut Vec<String>, name: &str, value: &Value, optional: bool) {
    let maybe = if optional { ", may be left out" } else { "" };
    let mut below = |fields: &[Field]| describe(lines, &format!("{name}."), fields);
    match value {
        Value::Fields(fields) => {
            below(fields);
            if optional {
                lines.push(format!("{name} may be left out"));
            }
        }
        Value::List { item, longest } if !item.is_simple() => {
            lines.push(format!("{name} is a list up to {longest}{maybe}"));
            describe_value(lines, &format!("{name}[]"), item, false);
        }
        value => lines.push(format!("{name} is {value}{maybe}")),
    }
}
