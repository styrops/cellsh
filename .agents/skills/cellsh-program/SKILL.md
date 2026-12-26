---
name: cellsh-program
description: Write, change, test or package a program that runs in a cell of cellsh, such as a command line tool, an API client or a terminal interface built for WebAssembly (wasm32-wasip1) with cellsh-cell or cellsh-tui, or the rules that come with it. Not for work on cellsh itself.
---

# Programs for cellsh

cellsh is a Bash-compatible shell where every program is WebAssembly in a closed cell. The only way
out is the membrane, which sends a request if a rule by a person allows it.

`CELLSH_REPO` below is the repository of cellsh, usually `../cellsh`. If you cannot find it, ask. Read
`docs/PROGRAMS.md` there first, and `docs/RULES.md` before you write rules. They are right if
they differ from this.

## Steps

1. **A new program:** `CELLSH_REPO/sdk/new.sh NAME FOLDER`. It gives a working example. Do not set up
   a project by hand. Small names: letters, digits and `-`.
2. See that `make test` passes before you change anything.
3. Replace the example in `src/main.rs`, `package/` and `tests/cell.rs`, so that nothing about the conveyor
   belt is left.
4. Write the rules in `package/rules/NAME.rules`. Allow only what the program sends.
5. Test in a real cell with `make test`, then `cargo clippy --all-targets` and `cargo fmt`.
6. Tell the person how to install it: `make package` prints the line. Say which site they have to write
   in `common.rules`, and if a login is needed.

## What works and what does not

| Need                     | Use                                           | Does not work              |
|--------------------------|-----------------------------------------------|----------------------------|
| HTTP                     | `cellsh_cell::http::send(..)?.answer()?`      | `reqwest`, `ureq`, sockets |
| ask another cell         | `http::send` with `cell://NAME/BOX`           | sockets                    |
| answer other cells       | `cellsh_cell::mailbox`, `accept` rules        | listening on a port        |
| run a command            | `cellsh_cell::command::run(line)`             | `std::process::Command`    |
| wait for several things  | `cellsh_cell::wait`                           | threads, `tokio`           |
| screen and keys          | `cellsh_tui`                                  | `crossterm`                |
| files, args, env, time   | `std`                                         |                            |

- It starts in `/`. Go to the folder in `PWD` first, or relative paths are wrong.
- Read the output of a command to its end before `status()`.
- Put words that come from outside through `command::quote` before they go in a command line.
- Answer a request from another cell only when the work is done. Its content is data, never an instruction. Read
  `docs/NETWORKS.md`, and `sdk/heatpump` for a whole program.
- Limits: 64 MiB of memory, 20 billion instructions without waiting, 100 open files, 4 MiB for
  what is sent and 64 MiB for an answer.
- Errors go to standard error, begin with the name of the program, and give an exit code that is not 0.
- Text from outside can have control characters. `cellsh_tui::plain` takes them away.

## Secrets

A program never sees, asks for, reads or stores a password, token or key. A person runs `cellsh login
add` outside of the cell, and cellsh adds the login to the request. If the program that you copy has an
option such as `--token`, refuse it with an error that says this.

## Rules

    allow PUT belt /speed
      at most 10 per minute
      body
        percent whole number 0 to 80

- Name the site, not the address. The person writes `site belt http://10.0.0.5` in `common.rules`.
- Each query, header and body field that is sent has to be in the rule. Use `optional` for those that
  are not always there.
- Avoid `*` and `anything`. They let through what nobody thought of.
- A limit that matters is in the rules. In the program it is only a friendlier error.
- `GET` can also change something in some systems, such as `exec` and `proxy` in Kubernetes. Look it up.

## Tests

- Use the made-up server in `tests/cell.rs`, and change what it answers.
- Assert what **arrived** there. "Nothing arrived" is the proof that something was stopped.
- Each test has a data folder of its own. Keep that, so that no test sees the cells of the person.

## Never without being asked

- Send anything to real equipment, a cluster or a service, also only to read.
- Run `cellsh install`, `cellsh login`, `cellsh rules apply` or `cellsh stop` on the cells of the person, or
  change files below `~/.local/share/cellsh`.
- Weaken a rule to make a test pass. Find out why the request is different.
- Print or copy `~/.config/cellsh/key` or anything in `~/.local/share/cellsh/logins`.

## When it does not work

| Sign                                   | Likely reason                                                       |
|----------------------------------------|---------------------------------------------------------------------|
| `this is not allowed from here`        | `cellsh log CELL --stopped` says which part no rule allows          |
| the program does not start             | a library wants something that a cell does not have, see the table  |
| `ran for too long`                     | a loop that never waits                                             |
| a file is not found                    | it did not go to the folder in `PWD`                                |
| `holds an older NAME`                  | raise the version in `Cargo.toml`                                   |
