# Writing programs

A program for a cell is a WebAssembly file. This guide makes one in Rust, from a template that works.
The [skill](../.agents/skills/cellsh-program/SKILL.md) tells Claude Code and Codex the same.

## Begin

You need cellsh, built as in [Installing](INSTALL.md). In its folder:

    sdk/new.sh pumps ../pumps
    cd ../pumps
    make test

You now have a program `pumps` that does the wrong thing: it controls a conveyor belt. It has all the
parts, and you change them.

| File                    | What it is                                            |
|-------------------------|-------------------------------------------------------|
| `src/main.rs`           | the program                                           |
| `package/bank.yaml`     | the name and a description                            |
| `package/rules/`        | the rules that you suggest for it                     |
| `tests/cell.rs`         | runs it in a real cell, against a made-up machine     |
| `Makefile`              | `make build`, `make test` and `make package`          |

It has no licence. Choose one yourself.

## What is different in a cell

- **No sockets.** Libraries such as `reqwest` and `tokio` do not work. Requests go out with
  `cellsh_cell::http`, and only if a rule allows them.
- **No threads.** To wait for two things at once, use `cellsh_cell::wait`.
- **It starts in `/`.** The folder of the shell is in `PWD`. The template goes there first, so
  that relative paths work.
- **Only the files of the cell**, without owner, permissions and dates.
- **Other programs** are run with `cellsh_cell::command`, not with `std::process`.
- **Limits**: 64 MiB of memory, some seconds of work without waiting, and 100 open files. All
  of them are in the [reference](REFERENCE.md#the-sandbox).

Reading and writing files, arguments, variables, the clock and random numbers work as usual.

## A request

```rust
let answer = http::send("GET", "http://10.0.0.5/status", &[], &[])?.answer()?;
println!("{}", answer.status);
// answer.body reads like a file.
```

If no rule allows it, the error is `this is not allowed from here`. The program is not told more, but
`cellsh log CELL --stopped` says why.

Three things follow:

- **Do not handle passwords or tokens.** A person gives them to cellsh with `cellsh login add`, and
  cellsh adds them after the program has let go of the request.
- **Put limits in the rules, not only in the program.** What is in the program can be gone around
  by another program. What is in the rules cannot.
- **Redirects are not followed.** The program sees the answer and can ask again.

## Other cells

A program can ask another cell, with `cell://pump/temperature` as the address in `http::send`. It can
also be the one that answers:

```rust
mailbox::set("temperature", r#"{"celsius":21.4}"#)?;       // what others get when they ask

let request = mailbox::take("setpoint")?;                  // wait for something to do
println!("{} wants {}", request.from, request.body);
request.answer(200, r#"{"ok":true}"#)?;                    // it is done
```

Answer only when it is done, since the other side believes it. If the program ends before that, the other side is told
that nobody knows. With `mailbox::wait_for` and `cellsh_cell::wait` a program can do other things while it waits, as
[`sdk/heatpump`](../sdk/heatpump) does. `package/rules/NAME.rules` then has an `accept` for each box. [Networks](NETWORKS.md) explains
them.

## A screen

For keys, colours and fields to type in there is [cellsh-tui](../sdk/tui). It uses
[ratatui](https://ratatui.rs), and the same code runs outside of a cell too.

## Rules

A package can suggest rules for its own program, in `package/rules/NAME.rules`:

    allow GET belt /status

    allow PUT belt /speed
      at most 10 per minute
      body
        percent whole number 0 to 80

Allow as little as the program needs. The person who installs it sees what the rules mean and says yes or no.
The address is not in the package: the person writes it in `common.rules`, as `site belt http://10.0.0.5`.
[Writing rules](RULES.md) has the whole language.

## Test

`make test` makes a cell in a folder of its own, installs the program with its rules, and runs it
against a server on your own machine. Test at least:

- what it writes, and its exit code
- that something the rules forbid **does not arrive**, and not only that there was an error
- what happens when the other side is silent or gives an error

Never test against real equipment.

## Package and install

    make package

makes a signed file `bin/NAME-VERSION.bank` and prints the line to install it with. The key is made
the first time, in `~/.config/cellsh/key`. Whoever has it can publish as you.

A version never changes. When the program or its rules did, raise the version in `Cargo.toml`, and
install the new file. If the person has changed the rules, theirs stay.

## Other languages

Everything that builds for WASI preview 1 (`wasm32-wasip1`) can be a program, if it only uses files,
arguments and the like. The libraries are for Rust. The functions behind them are in
[The membrane](MEMBRANE.md#for-programs), but nobody has tried them from another language yet.
