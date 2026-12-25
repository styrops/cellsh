//! `find [path ...] [test ...]`. It cannot start programs, so there is no
//! `-exec`.

use std::io::{self, BufWriter, Write};
use std::process::ExitCode;
use std::time::SystemTime;

use cellsh_shell::pattern::Pattern;

const PROGRAM: programs::Program = programs::Program {
    name: "find",
    usage: "[PATH ...] [-maxdepth N] [-mindepth N] [-depth] [-name P] [-iname P] [-path P] [-ipath P] \
            [-type f|d] [-size [+-]N[ckMG]] [-empty] [-newer FILE] [-print] [-print0] [-prune] [-delete] [-quit] \
            [! TEST] [TEST -o TEST] [( TEST ... )]",
    letters: "",
    names: &[],
    failure: 1,
};

enum Test {
    Always(bool),
    Name(Pattern),
    Path(Pattern),
    Folder(bool),
    /// How the size in these units compares to the number.
    Size(std::cmp::Ordering, u64, u64),
    Empty,
    Newer(SystemTime),
    Print(char),
    Prune,
    Delete,
    Quit,
    Not(Box<Test>),
    And(Vec<Test>),
    Or(Vec<Test>),
}

struct Found {
    path: String,
    depth: usize,
    is_folder: bool,
    size: u64,
    changed: SystemTime,
}

struct Find<W> {
    out: W,
    test: Test,
    least: usize,
    most: usize,
    /// Whether a folder comes after what is in it.
    inside_first: bool,
    code: u8,
    quit: bool,
}

struct Parser {
    words: std::iter::Peekable<std::vec::IntoIter<String>>,
    least: usize,
    most: usize,
    inside_first: bool,
    acts: bool,
    prunes: bool,
    deletes: bool,
}

fn main() -> ExitCode {
    PROGRAM.enter_folder();
    let mut words = programs::arguments();
    if words.iter().any(|word| word == "--help" || word == "-help") {
        println!("usage: {} {}", PROGRAM.name, PROGRAM.usage);
        return ExitCode::SUCCESS;
    }
    let is_test =
        |word: &String| word.starts_with('-') && word.len() > 1 || ["(", ")", "!"].contains(&word.as_str());
    let split = words.iter().position(is_test).unwrap_or(words.len());
    let tests = words.split_off(split);
    let paths = if words.is_empty() { vec![".".to_string()] } else { words };
    let mut parser = Parser {
        words: tests.into_iter().peekable(),
        least: 0,
        most: usize::MAX,
        inside_first: false,
        acts: false,
        prunes: false,
        deletes: false,
    };
    let test = if parser.words.peek().is_some() { parser.any() } else { Ok(Test::Always(true)) };
    if parser.deletes && parser.prunes && !parser.inside_first {
        // It would delete what the user meant to leave out.
        return PROGRAM.wrong("-prune has no effect together with -delete");
    }
    let test = match test {
        Ok(_) if parser.words.peek().is_some() => return PROGRAM.wrong("there is a `)` too many"),
        Ok(test) if parser.acts => test,
        Ok(test) => Test::And(vec![test, Test::Print('\n')]),
        Err(message) => return PROGRAM.wrong(&message),
    };
    let mut find = Find {
        out: BufWriter::new(io::stdout().lock()),
        test,
        least: parser.least,
        most: parser.most,
        inside_first: parser.inside_first || parser.deletes,
        code: 0,
        quit: false,
    };
    for path in paths {
        if let Err(error) = find.visit(path, 0) {
            return PROGRAM.cannot_write(&error);
        }
    }
    let code = find.code;
    PROGRAM.end(find.out, code)
}

impl Parser {
    fn any(&mut self) -> Result<Test, String> {
        let mut choices = vec![self.all()?];
        while self.words.next_if(|word| word == "-o" || word == "-or").is_some() {
            choices.push(self.all()?);
        }
        Ok(Test::Or(choices))
    }

    fn all(&mut self) -> Result<Test, String> {
        let mut tests = vec![self.one()?];
        loop {
            let and = self.words.next_if(|word| word == "-a" || word == "-and").is_some();
            let ended = self.words.peek().is_none_or(|word| ["-o", "-or", ")"].contains(&word.as_str()));
            if ended && !and {
                return Ok(Test::And(tests));
            }
            tests.push(self.one()?);
        }
    }

    fn one(&mut self) -> Result<Test, String> {
        let word = self.words.next().ok_or("a test is missing at the end")?;
        let mut value = || self.words.next().ok_or(format!("{word} needs a value"));
        let mut number = || {
            let value = value()?;
            value.parse::<usize>().map_err(|_| format!("{value:?} is not a number"))
        };
        Ok(match word.as_str() {
            "(" => {
                let test = self.any()?;
                self.words.next().ok_or("a `)` is missing")?;
                test
            }
            "!" | "-not" => Test::Not(Box::new(self.one()?)),
            "-true" => Test::Always(true),
            "-false" => Test::Always(false),
            "-maxdepth" => {
                self.most = number()?;
                Test::Always(true)
            }
            "-mindepth" => {
                self.least = number()?;
                Test::Always(true)
            }
            "-depth" => {
                self.inside_first = true;
                Test::Always(true)
            }
            "-name" | "-iname" => Test::Name(Pattern::new(&value()?, false, word == "-iname")),
            "-path" | "-ipath" | "-wholename" => Test::Path(Pattern::new(&value()?, false, word == "-ipath")),
            "-type" => match value()?.as_str() {
                "f" => Test::Folder(false),
                "d" => Test::Folder(true),
                other => {
                    return Err(format!("{other:?} is not a type: a cell has files (f) and folders (d)"));
                }
            },
            "-size" => size(&value()?)?,
            "-empty" => Test::Empty,
            "-newer" => {
                let path = value()?;
                let found = std::fs::metadata(&path).and_then(|found| found.modified());
                Test::Newer(found.map_err(|error| format!("{path}: {}", programs::reason(&error)))?)
            }
            "-print" | "-print0" => {
                self.acts = true;
                Test::Print(if word == "-print" { '\n' } else { '\0' })
            }
            "-prune" => {
                self.prunes = true;
                Test::Prune
            }
            "-delete" => {
                self.acts = true;
                self.deletes = true;
                Test::Delete
            }
            "-quit" => {
                self.acts = true;
                Test::Quit
            }
            "-exec" | "-execdir" | "-ok" | "-okdir" => {
                return Err(format!(
                    "{word} is not supported, since a program cannot start another one. \
                     Use: find ... | while read -r file; do ...; done"
                ));
            }
            _ => return Err(format!("there is no test {word}")),
        })
    }
}

fn size(text: &str) -> Result<Test, String> {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let (order, rest) = match text.as_bytes().first() {
        Some(b'+') => (Greater, &text[1..]),
        Some(b'-') => (Less, &text[1..]),
        _ => (Equal, text),
    };
    let digits = rest.trim_end_matches(|c: char| !c.is_ascii_digit());
    let unit = match &rest[digits.len()..] {
        "" | "b" => 512,
        "c" => 1,
        "k" => 1 << 10,
        "M" => 1 << 20,
        "G" => 1 << 30,
        _ => return Err(format!("{text:?} is not a size")),
    };
    let number = digits.parse().map_err(|_| format!("{text:?} is not a size"))?;
    Ok(Test::Size(order, number, unit))
}

impl<W: Write> Find<W> {
    fn visit(&mut self, path: String, depth: usize) -> io::Result<()> {
        let found = match std::fs::metadata(&path) {
            Ok(found) => Found {
                depth,
                is_folder: found.is_dir(),
                size: found.len(),
                changed: found.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                path,
            },
            Err(error) => {
                self.fail(&path, &error);
                return Ok(());
            }
        };
        let mut enter = found.is_folder && depth < self.most;
        if !self.inside_first {
            enter &= self.judge(&found)?;
        }
        if enter && !self.quit {
            match programs::list(&found.path) {
                Ok(entries) => {
                    for (name, _) in entries {
                        self.visit(programs::join(&found.path, &name), depth + 1)?;
                        if self.quit {
                            return Ok(());
                        }
                    }
                }
                Err(error) => self.fail(&found.path, &error),
            }
        }
        if self.inside_first && !self.quit {
            self.judge(&found)?;
        }
        Ok(())
    }

    fn fail(&mut self, path: &str, error: &io::Error) {
        PROGRAM.report(path, error);
        self.code = 1;
    }

    /// Runs the tests. Returns whether to look into the folder.
    fn judge(&mut self, found: &Found) -> io::Result<bool> {
        let mut enter = true;
        if found.depth >= self.least {
            let test = std::mem::replace(&mut self.test, Test::Always(true));
            let result = self.test(&test, found, &mut enter);
            self.test = test;
            result?;
        }
        Ok(enter)
    }

    fn test(&mut self, test: &Test, found: &Found, enter: &mut bool) -> io::Result<bool> {
        Ok(match test {
            Test::Always(result) => *result,
            Test::Name(pattern) => {
                let path = found.path.trim_end_matches('/');
                pattern.matches(path.rsplit('/').next().filter(|name| !name.is_empty()).unwrap_or("/"))
            }
            Test::Path(pattern) => pattern.matches(&found.path),
            Test::Folder(wanted) => found.is_folder == *wanted,
            Test::Size(order, number, unit) => found.size.div_ceil(*unit).cmp(number) == *order,
            Test::Empty if found.is_folder => programs::list(&found.path)?.is_empty(),
            Test::Empty => found.size == 0,
            Test::Newer(changed) => found.changed > *changed,
            Test::Print(end) => {
                write!(self.out, "{}{end}", found.path)?;
                true
            }
            Test::Prune => {
                *enter = false;
                true
            }
            Test::Delete => {
                let result = match found.is_folder {
                    // As in GNU find, the folder it started in stays.
                    true if found.path == "." => Ok(()),
                    true => std::fs::remove_dir(&found.path),
                    false => std::fs::remove_file(&found.path),
                };
                if let Err(error) = &result {
                    self.fail(&found.path, error);
                }
                result.is_ok()
            }
            Test::Quit => {
                self.quit = true;
                true
            }
            Test::Not(test) => !self.test(test, found, enter)?,
            Test::And(tests) => {
                for test in tests {
                    if !self.test(test, found, enter)? || self.quit {
                        return Ok(false);
                    }
                }
                true
            }
            Test::Or(tests) => {
                for test in tests {
                    if self.test(test, found, enter)? || self.quit {
                        return Ok(true);
                    }
                }
                false
            }
        })
    }
}
