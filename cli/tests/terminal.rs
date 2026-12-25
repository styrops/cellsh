//! Uses the cell as a person does: through a terminal.
#![cfg(unix)]

mod person;

use person::Person;

const RED: vt100::Color = vt100::Color::Idx(9);
const RED_MATCH: vt100::Color = vt100::Color::Idx(1);
const GREEN: vt100::Color = vt100::Color::Idx(2);

#[test]
fn ctrl_c_twice_leaves() {
    let mut person = Person::new(&[], &[]);
    person.at_prompt("");
    person.press("echo no");
    person.at_prompt("echo no");
    // With something typed it only clears the line.
    person.press("\x03");
    person.at_prompt("");
    assert!(!person.text().contains("again"), "{}", person.text());
    person.press("\x03");
    person.see("Press Ctrl-C again to leave");
    person.at_prompt("");
    // Doing something else in between starts over.
    person.press("echo still here\r");
    person.wait("the output", |screen| screen.contents().lines().any(|line| line == "still here"));
    person.at_prompt("");
    person.press("\x03");
    person.wait("the note again", |screen| screen.contents().matches("Ctrl-C again").count() == 2);
    person.at_prompt("");
    person.press("\x03");
    assert_eq!(person.leaves(), 0);
}

#[test]
fn ctrl_c_stops_what_runs() {
    let mut person = Person::new(&[], &[]);
    person.at_prompt("");
    for command in ["while :; do :; done", "cat"] {
        person.press(&format!("{command}\r"));
        person.wait("the command", |screen| {
            screen.contents().trim_end().ends_with(command) && screen.cursor_position().1 == 0
        });
        person.press("\x03");
        person.at_prompt("");
    }
    person.press("\x04");
    person.leaves();
}

#[test]
fn a_simple_terminal_can_leave_too() {
    let mut person = Person::new(&[], &[("TERM", "dumb")]);
    person.at_prompt("");
    person.press("\x03");
    assert_eq!(person.leaves(), 130);
}

#[test]
fn commands_have_colours_while_typing() {
    let mut person = Person::new(&[], &[]);
    person.at_prompt("");
    person.press("ech");
    person.at_prompt("ech");
    assert_eq!(person.color_of("ech"), RED);
    person.press("o 'hi'");
    person.at_prompt("echo 'hi'");
    assert_eq!(person.color_of("echo"), GREEN);
    assert_eq!(person.color_of("'hi'"), vt100::Color::Idx(3));
    person.press("\r");
    person.at_prompt("");
    person.press("exit 3\r");
    assert_eq!(person.leaves(), 3);

    let mut person = Person::new(&[], &[("NO_COLOR", "1")]);
    person.at_prompt("");
    person.press("ech");
    person.at_prompt("ech");
    assert_eq!(person.color_of("ech"), vt100::Color::Default);
}

#[test]
fn tab_completes_and_lines_go_on() {
    let mut person = Person::new(&[], &[]);
    person.at_prompt("");
    person.press("mkdir 'my notes'; echo hello > my\\ notes/first\r");
    person.at_prompt("");
    person.press("cat my\t");
    person.at_prompt("cat my\\ notes/");
    person.press("f\t\r");
    person.wait("the file", |screen| screen.contents().lines().any(|line| line == "hello"));
    person.at_prompt("");
    // A suggestion from before, taken with the right arrow.
    person.press("cat");
    person.see("❯ cat my\\ notes/first");
    person.press("\x1b[C\r");
    person.wait("the file again", |screen| {
        screen.contents().lines().filter(|line| *line == "hello").count() == 2
    });
    person.at_prompt("");
    person.press("for i in 1 2; do\recho n$i\rdone\r");
    person.wait("the loop", |screen| screen.contents().lines().any(|line| line == "n2"));
    person.at_prompt("");
    person.press("false\r");
    person.wait("the status", |screen| screen.contents().trim_end().ends_with("✗1 ❯"));
}

#[test]
fn vim_edits_a_file() {
    let mut person = Person::new(&[], &[]);
    person.at_prompt("");
    person.press("vim plan.sh\r");
    person.see("NORMAL");
    person.see("new file");
    person.press("i# steps\recho done");
    person.see("INSERT");
    person.see("  2  echo done");
    assert_eq!(person.color_of("echo"), GREEN);
    // The keys that end typing arrive with a pause, as from a person.
    person.press("\x1b");
    person.see("NORMAL");
    person.press("ggdw:s/steps/STEPS/\r");
    person.see("STEPS");
    person.press("ihi\x03");
    person.see("NORMAL");
    person.press("ZZ");
    person.wait("the prompt", |screen| !screen.alternate_screen());
    person.at_prompt("");
    person.press("cat plan.sh\r");
    person.wait("the text", |screen| screen.contents().lines().any(|line| line == "hiSTEPS"));

    person.press("vi +2 plan.sh\r");
    person.see("NORMAL");
    person.see("2:1");
    person.press("x");
    person.see("●");
    person.press(":q\r");
    person.see("Not saved");
    person.press(":q!\r");
    person.wait("the prompt", |screen| !screen.alternate_screen());
    person.at_prompt("");
    // The terminal is as before.
    person.press("exit\r");
    assert_eq!(person.leaves(), 0);
}

#[test]
fn vim_says_when_there_is_no_terminal() {
    let mut person = Person::new(&["-c", "vim x < /dev/null; echo status $?"], &[]);
    person.see("vim: it needs a terminal");
    person.see("status 1");
}

#[test]
fn programs_show_more_to_a_person() {
    let bank = concat!(env!("CARGO_MANIFEST_DIR"), "/../bank/tests/conformance/valid-1.0.0.bank");
    let mut person = Person::new(&["--mount", &format!("{bank}:/kb")], &[]);
    person.see("/kb is ");
    person.at_prompt("");
    person.press("mkdir d; for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22; do echo > file$i; done; ls\r");
    person.see("file1   file12  file15  file18  file20  file3   file6  file9");
    assert_eq!(person.color_of("d  "), vt100::Color::Idx(4));
    person.at_prompt("");
    person.press("echo in here | grep here\r");
    person.wait("the match", |screen| screen.contents().lines().any(|line| line == "in here"));
    person.press("cat");
    person.at_prompt("cat");
    assert_eq!(person.color_of("here"), RED_MATCH);
    person.press("\x03");
    person.at_prompt("");
    person.press("cd /kb\r");
    person.see("cell /kb read-only ❯");
}

#[test]
fn vim_needs_a_file_name_to_save() {
    let mut person = Person::new(&[], &[]);
    person.at_prompt("");
    person.press("vim\r");
    person.see("[No Name]");
    for command in [":w\r", ":wq\r", "ZZ"] {
        person.press("ix\x03");
        person.wait("no message", |screen| !screen.contents().contains("No file name"));
        person.press(command);
        person.see("No file name");
        person.see("NORMAL");
    }
    person.press(":w notes\r");
    person.see("\"notes\" 1 lines written");
    person.press(":q\r");
    person.at_prompt("");
}

#[test]
fn a_cell_that_lasts_shows_its_name() {
    let folder = tempfile::tempdir().unwrap();
    let data = [("XDG_DATA_HOME", folder.path().to_str().unwrap())];
    assert_eq!(Person::new(&["new", "work"], &data).leaves(), 0);
    let mut person = Person::new(&["work"], &data);
    person.see("every command is logged");
    person.see("work / ❯");
    person.press("mkdir plans\r");
    person.at_prompt("");
    person.press("cd ~/pl\t\r");
    person.see("work /plans ❯");
    person.press("\x03");
    person.see("Everything is saved");
    person.at_prompt("");
    person.press("\x03");
    assert_eq!(person.leaves(), 0);
    let mut person = Person::new(&["work"], &data);
    person.at_prompt("");
    person.press("cd plans\r");
    person.see("work /plans ❯");
}

#[test]
fn a_new_publisher_is_approved_by_a_person() {
    let folder = tempfile::tempdir().unwrap();
    let data = [("XDG_DATA_HOME", folder.path().to_str().unwrap())];
    assert_eq!(Person::new(&["new", "work"], &data).leaves(), 0);
    let programs = std::path::Path::new(env!("CELLSH")).with_file_name("programs");
    let bank = folder.path().join("bank");
    std::fs::create_dir_all(bank.join("bin")).unwrap();
    std::fs::write(bank.join("bank.yaml"), "okb_version: \"0.4\"\nid: tools\nname: Tools\n").unwrap();
    std::fs::write(bank.join("index.md"), "---\nokf_version: \"0.2\"\n---\n\n# Help\n").unwrap();
    std::fs::write(bank.join("bin/say"), std::fs::read(programs.join("echo.wasm")).unwrap()).unwrap();
    std::fs::write(folder.path().join("key"), "11".repeat(32)).unwrap();
    let script = "cd bank && git init -q -b main && git add . && \
        git -c user.name=t -c user.email=t@localhost commit -qm all && \
        \"$0\" bank export . ../tools.bank --version 1.0.0 --key ../key";
    let mut command = std::process::Command::new("sh");
    command.args(["-c", script, env!("CELLSH")]).current_dir(folder.path());
    assert!(command.output().unwrap().status.success());

    let package = folder.path().join("tools.bank");
    let install = ["install", "work", package.to_str().unwrap()];
    for (answer, code) in [("\r", 2), ("y\r", 0)] {
        let mut person = Person::new(&install, &data);
        person.see("adds the program say");
        person.see("[y/N]");
        person.press(answer);
        assert_eq!(person.leaves(), code);
    }
    let mut person = Person::new(&install, &data);
    person.see("is installed already");
    assert_eq!(person.leaves(), 0);
    let mut person = Person::new(&["work", "-c", "say hello from a package"], &data);
    person.see("hello from a package");
}
