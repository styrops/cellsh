//! What a cell does on its own, where there is no Bash to compare with.
//! `make test` builds cellsh first.

use std::process::{Command, Output};

fn cellsh(command: &str) -> Output {
    Command::new(env!("CELLSH", "run the tests with `make test`"))
        .args(["-c", command])
        .env("SECRET", "x")
        .output()
        .unwrap()
}

/// The exit code, the output and the errors.
fn run(command: &str) -> (i32, String, String) {
    let output = cellsh(command);
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (output.status.code().unwrap_or(-1), text(&output.stdout), text(&output.stderr))
}

#[test]
fn echo_is_a_webassembly_program() {
    assert_eq!(run("type echo; read -n 3 x < /bin/echo; echo \"$x\"").1, "echo is /bin/echo\nasm\n");
}

#[test]
fn a_cell_sees_nothing_of_the_machine() {
    assert_eq!(run("echo /* ~ $PWD \"[$SECRET]\"").1, "/bin /home /tmp /home /home []\n");
    assert_eq!(run("read x < /etc/passwd").0, 1);
    assert_eq!(run("cd /; echo x > ../../../new; echo /new").1, "/new\n");
    assert!(!std::path::Path::new("/new").exists());
}

#[test]
fn a_linux_program_does_not_run() {
    let (code, _, errors) = run(r"printf '\177ELF' > p; ./p");
    assert_eq!(code, 126);
    assert!(errors.contains("cells only run WebAssembly programs"), "{errors}");
}

#[test]
fn each_cell_starts_empty() {
    assert_eq!(run("echo x > file; echo *").1, "file\n");
    assert_eq!(run("echo *").1, "*\n");
}

#[test]
fn scripts_that_never_end_by_themselves_are_stopped() {
    assert!(run("f() { f; }; f").2.contains("too many nested calls"));
    assert!(run("a=a; echo $((a))").2.contains("recursion"));
    assert!(run("while :; do printf '%01000000d' 1; done > file").2.contains("File too large"));
    assert!(run("printf -v x '%01000000d' 1; while :; do echo $x; done | read x").2.contains("write error"));
}

#[test]
fn a_value_cannot_fill_the_memory_of_the_machine() {
    let output = cellsh("x=aaaaaaaa; while :; do x=$x$x; done");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("memory allocation"));
}

#[test]
fn what_is_written_to_a_command_arrives() {
    assert_eq!(run("echo hi > >(read x; echo \"got $x\")").1, "got hi\n");
    assert_eq!(run("exec > >(while read x; do echo \"<$x>\"; done); echo a; echo b").1, "<a>\n<b>\n");
}

#[test]
fn unsupported_commands_say_so() {
    assert!(run("ulimit -a").2.contains("not supported yet"));
}

#[test]
fn a_script_runs_with_the_program_it_names() {
    let script = |first: &str| run(&format!("printf '%s\\n' '{first}' > s; ./s a 'b c'"));
    assert_eq!(script("#!/usr/bin/env echo").1, "./s a b c\n");
    assert_eq!(script("#!/usr/bin/echo -n").1, "./s a b c");
    let (code, _, errors) = script("#!/usr/bin/env perl");
    assert_eq!(code, 126);
    assert!(errors.contains("there is no program perl"), "{errors}");
    assert_eq!(
        run("printf '#!/bin/bash\necho \"[$*]\"' > p3; PATH=.:/bin; printf '#!/usr/bin/env p3' > s; ./s a").1,
        "[./s a]\n"
    );
    // A script that names itself would go on for ever.
    assert_eq!(run("printf '#!s' > s; PATH=.; s").0, 126);
}
