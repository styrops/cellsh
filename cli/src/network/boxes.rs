//! What waits in a cell for its programs, and what they said of its state.
//! Nothing here knows of connections or programs. All of it is used by one
//! thread at a time.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use cellsh_membrane::{Counters, Json, Keep};

use super::members::{FOLDER, at};
use super::talk::{NOT_NOW, Outcome, count, list_of, texts, written};
use crate::membrane::{number, read, text, text_of};
use crate::repository::{Result, replace};

const FILE: &str = "boxes";

/// So many commands of each cell are remembered, to know those that are sent
/// again.
const MAX_NUMBERS: usize = 50;

/// Something that came from another cell.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// The name of the cell.
    pub from: String,
    /// In milliseconds.
    pub at: u64,
    /// The IDs of the cells that led to it, with the one that sent it.
    pub chain: Vec<String>,
    pub body: Option<Json>,
    /// Whether somebody got it before, and nobody knows what became of it.
    pub again: bool,
}

/// The place where commands or events for one reader arrive.
#[derive(Default)]
pub struct Line {
    pub waiting: VecDeque<Item>,
    /// Somebody works on the first one, or on a command that did not wait.
    pub busy: bool,
    /// The first one failed. Nothing goes on until it is too old or dropped.
    pub stopped: bool,
    /// How many programs are there to take something.
    pub takers: usize,
    /// A command for one of them.
    pub offer: Option<Item>,
    /// How the last command went, for the one who waits for it.
    pub outcome: Option<Outcome>,
}

/// What a program said of the state of something.
#[derive(Clone)]
pub struct State {
    pub value: Json,
    pub at: u64,
    pub number: u64,
}

struct Known {
    from: String,
    place: String,
    number: String,
    /// The checksum of what was sent.
    sum: String,
    /// `None` from the moment it starts until it is over.
    outcome: Option<Outcome>,
}

/// What is known of a command with a number.
pub enum Before {
    New,
    /// It was something else, so one of them is a mistake.
    Differs,
    Same(Option<Outcome>),
}

pub struct Boxes {
    path: PathBuf,
    pub states: BTreeMap<String, State>,
    pub lines: BTreeMap<String, Line>,
    pub counters: Counters,
    numbers: VecDeque<Known>,
}

impl Item {
    fn to_json(&self, place: &str) -> Json {
        let mut fields = vec![
            ("place", text(place)),
            ("from", text(&self.from)),
            ("at", number(self.at)),
            ("chain", texts(&self.chain)),
            ("again", Json::Bool(self.again)),
        ];
        fields.extend(self.body.clone().map(|body| ("body", body)));
        written(fields)
    }

    fn from_json(json: &Json) -> Option<(String, Self)> {
        let item = Item {
            from: text_of(json, "from")?.to_string(),
            at: count(json, "at")?,
            chain: list_of(json, "chain")?,
            body: json.field("body").cloned(),
            again: json.field("again") == Some(&Json::Bool(true)),
        };
        Some((text_of(json, "place")?.to_string(), item))
    }
}

impl Known {
    fn to_json(&self) -> Json {
        let mut fields = vec![
            ("from", text(&self.from)),
            ("place", text(&self.place)),
            ("number", text(&self.number)),
            ("sum", text(&self.sum)),
        ];
        fields.extend(self.outcome.as_ref().map(|outcome| ("outcome", outcome.to_json())));
        written(fields)
    }

    fn from_json(json: &Json) -> Option<Self> {
        let get = |name| text_of(json, name).map(str::to_string);
        let outcome = match json.field("outcome") {
            Some(outcome) => Some(Outcome::from_json(outcome)?),
            None => None,
        };
        Some(Known {
            from: get("from")?,
            place: get("place")?,
            number: get("number")?,
            sum: get("sum")?,
            outcome,
        })
    }
}

impl Boxes {
    pub fn load(cell: &Path) -> Result<Self> {
        let path = cell.join(FOLDER).join(FILE);
        let mut boxes = Boxes {
            path,
            states: BTreeMap::new(),
            lines: BTreeMap::new(),
            counters: Counters::default(),
            numbers: VecDeque::new(),
        };
        let Some(content) = read(&boxes.path)? else { return Ok(boxes) };
        let damaged = || format!("{} is damaged. Without it, what waited is gone", boxes.path.display());
        let json = Json::parse(&content).map_err(|_| damaged())?;
        let (Some(Json::List(items)), Some(Json::List(numbers))) =
            (json.field("items"), json.field("numbers"))
        else {
            return Err(damaged());
        };
        let items: Option<Vec<_>> = items.iter().map(Item::from_json).collect();
        let numbers: Option<VecDeque<_>> = numbers.iter().map(Known::from_json).collect();
        let (items, numbers) = items.zip(numbers).ok_or_else(damaged)?;
        for (place, item) in items {
            boxes.lines.entry(place).or_default().waiting.push_back(item);
        }
        boxes.numbers = numbers;
        Ok(boxes)
    }

    /// Puts on disk what must not be lost.
    pub fn save(&self) -> Result<()> {
        let waiting = |(place, line): (&String, &Line)| {
            line.waiting.iter().map(|item| item.to_json(place)).collect::<Vec<_>>()
        };
        let json = written(vec![
            ("items", Json::List(self.lines.iter().flat_map(waiting).collect())),
            ("numbers", Json::List(self.numbers.iter().map(Known::to_json).collect())),
        ]);
        let folder = self.path.parent().unwrap_or(Path::new("/"));
        fs::create_dir_all(folder).map_err(at(folder))?;
        replace(folder, &self.path, format!("{json}\n").as_bytes())
    }

    pub fn line(&mut self, place: &str) -> &mut Line {
        self.lines.entry(place.to_string()).or_default()
    }

    /// Numbers only grow, also after cellsh started again.
    pub fn tell(&mut self, place: &str, value: Json, now: u64) {
        let last = self.states.get(place).map_or(0, |state| state.number);
        self.states.insert(place.to_string(), State { value, at: now, number: now.max(last + 1) });
    }

    pub fn before(&self, from: &str, place: &str, number: &str, sum: &str) -> Before {
        match self.numbers.iter().find(|known| known.from == from && known.number == number) {
            None => Before::New,
            Some(known) if known.sum != sum || known.place != place => Before::Differs,
            Some(known) => Before::Same(known.outcome.clone()),
        }
    }

    /// Remembers that a command starts, before it does.
    pub fn starts(&mut self, from: &str, place: &str, number: &str, sum: &str) -> Result<()> {
        let mut of_this = self.numbers.iter().enumerate().filter(|(_, known)| known.from == from);
        if of_this.clone().count() >= MAX_NUMBERS {
            let oldest = of_this.next().map(|(at, _)| at);
            oldest.map(|at| self.numbers.remove(at));
        }
        let [from, place, number, sum] = [from, place, number, sum].map(str::to_string);
        self.numbers.push_back(Known { from, place, number, sum, outcome: None });
        self.save()
    }

    /// Remembers how it went. If it was not even tried, it can be sent again.
    pub fn ends(&mut self, from: &str, number: &str, outcome: &Outcome) -> Result<()> {
        if matches!(outcome, Outcome::Answer { status: NOT_NOW, .. }) {
            self.numbers.retain(|known| known.from != from || known.number != number);
        }
        for known in self.numbers.iter_mut().filter(|known| known.from == from && known.number == number) {
            known.outcome = Some(outcome.clone());
        }
        self.save()
    }
}

/// Whether something can be put in a box, and does it.
pub fn put(line: &mut Line, keep: Keep, item: Item) -> bool {
    match keep {
        Keep::Nothing => false,
        Keep::Latest => {
            // One that somebody works on stays until that is over.
            line.waiting.truncate(usize::from(line.busy));
            line.waiting.push_back(item);
            true
        }
        Keep::Queue(most) if line.waiting.len() < most => {
            line.waiting.push_back(item);
            true
        }
        Keep::Queue(_) => false,
    }
}

/// Takes out what is too old, and gives how many that were. What somebody
/// works on stays.
pub fn expire(line: &mut Line, valid: Option<u64>, now: u64) -> usize {
    let Some(valid) = valid else { return 0 };
    let before = line.waiting.len();
    let is_old = |item: &Item| now.saturating_sub(item.at) > valid * 1000;
    if !line.busy && line.waiting.front().is_some_and(is_old) {
        line.stopped = false;
    }
    let mut place = 0;
    line.waiting.retain(|item| {
        place += 1;
        line.busy && place == 1 || !is_old(item)
    });
    before - line.waiting.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(at: u64) -> Item {
        Item { from: "a".to_string(), at, chain: Vec::new(), body: Some(number(at)), again: false }
    }

    fn times(line: &Line) -> Vec<u64> {
        line.waiting.iter().map(|item| item.at).collect()
    }

    #[test]
    fn a_box_keeps_order_and_is_full_at_some_point() {
        let mut line = Line::default();
        assert!(!put(&mut line, Keep::Nothing, item(0)));
        for at in 1..=3 {
            assert!(put(&mut line, Keep::Queue(3), item(at)));
        }
        assert!(!put(&mut line, Keep::Queue(3), item(4)));
        assert_eq!(times(&line), [1, 2, 3]);
    }

    #[test]
    fn the_newest_replaces_only_what_nobody_works_on() {
        let mut line = Line::default();
        for at in 1..=3 {
            put(&mut line, Keep::Latest, item(at));
        }
        assert_eq!(times(&line), [3]);
        line.busy = true;
        for at in 4..=6 {
            put(&mut line, Keep::Latest, item(at));
        }
        assert_eq!(times(&line), [3, 6]);
    }

    #[test]
    fn a_failure_blocks_only_until_it_is_too_old() {
        let mut line = Line { stopped: true, ..Line::default() };
        for at in [1000, 5000] {
            put(&mut line, Keep::Queue(9), item(at));
        }
        assert_eq!(expire(&mut line, Some(10), 11_000), 0);
        assert!(line.stopped);
        assert_eq!(expire(&mut line, Some(10), 11_001), 1);
        assert_eq!((times(&line), line.stopped), (vec![5000], false));
        line.busy = true;
        assert_eq!(expire(&mut line, Some(10), 99_000), 0);
        assert_eq!(expire(&mut line, None, u64::MAX), 0);
    }

    #[test]
    fn what_waits_and_what_was_done_survives() {
        let folder = tempfile::tempdir().unwrap();
        let mut boxes = Boxes::load(folder.path()).unwrap();
        put(boxes.line("events"), Keep::Queue(9), item(1));
        boxes.starts("a", "setpoint", "n1", "sum").unwrap();
        boxes.starts("a", "setpoint", "n2", "sum").unwrap();
        let done = Outcome::body(200, Some(number(5)));
        boxes.ends("a", "n1", &done).unwrap();
        boxes.starts("a", "setpoint", "n3", "sum").unwrap();
        boxes.ends("a", "n3", &Outcome::new(NOT_NOW, "busy")).unwrap();

        let boxes = Boxes::load(folder.path()).unwrap();
        assert_eq!(boxes.lines["events"].waiting, [item(1)]);
        assert!(
            matches!(boxes.before("a", "setpoint", "n1", "sum"), Before::Same(Some(known)) if known == done)
        );
        // It started, and nobody knows how it ended.
        assert!(matches!(boxes.before("a", "setpoint", "n2", "sum"), Before::Same(None)));
        assert!(matches!(boxes.before("a", "setpoint", "n3", "sum"), Before::New));
        assert!(matches!(boxes.before("a", "setpoint", "n1", "other"), Before::Differs));
        assert!(matches!(boxes.before("a", "other", "n1", "sum"), Before::Differs));
        assert!(matches!(boxes.before("b", "setpoint", "n1", "sum"), Before::New));
    }

    #[test]
    fn one_cell_cannot_push_out_the_numbers_of_another() {
        let folder = tempfile::tempdir().unwrap();
        let mut boxes = Boxes::load(folder.path()).unwrap();
        boxes.starts("a", "x", "first", "").unwrap();
        for count in 0..2 * MAX_NUMBERS {
            boxes.starts("b", "x", &count.to_string(), "").unwrap();
        }
        assert_eq!(boxes.numbers.len(), MAX_NUMBERS + 1);
        assert!(matches!(boxes.before("a", "x", "first", ""), Before::Same(None)));
    }
}
