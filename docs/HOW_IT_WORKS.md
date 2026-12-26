# How it works

## The parts

![A cell on your computer, drawn like a living cell with the membrane at its edge](images/parts.svg)

- **Cell**: a closed space with its own files, rules and history. It lasts until you remove it.
- **Session**: a shell at work in a cell. A cell can have several at once.
- **Program**: a WebAssembly file that runs in a cell, such as `grep`.
- **Command**: what is typed to run something.
- **Membrane**: the edge of the cell. It decides what may leave.

The rules, the logins, the log of requests and the history are outside of the cell. No program
has a function that reaches them.

## Shell and programs

The shell is an interpreter for Bash, written in Rust. It does not start Bash or any other
program of your computer. To see that it does the same as Bash, the tests run the same scripts
in both and compare.

A program is a WebAssembly file. WebAssembly code cannot touch anything by itself. It can only
call functions that it is given, and cellsh gives it few: read and write files in the cell,
read what is typed, write to the screen, get random numbers, ask what time it is, run a command in
the same cell, ask for an HTTP request, and answer what other cells ask. A program that wants anything else does not start. Each
program also has a limit on memory and on how much it may compute.

This means that a program does not have to be trusted. The worst it can do is to spoil the
files in the cell, and those are in the history. It can also send what the rules allow it to.

## What happens to a request

![A request is checked twice before it is logged and sent](images/request.svg)

- **In doubt, no.** A request that could mean two things is refused before any rule is read.
  An example is one with the same field twice.
- **All of it must be allowed**: the method, the address, each header and each field.
- **It is written anew.** What is sent is what the membrane understood, not the bytes that the
  program gave it.
- **The log comes first.** If it cannot be written, nothing is sent.
- **A rule is for one program**, known by its place and who made it. A copy under another name
  has no rules.
- **The program is only told no.** The reason is in the log, for you.

[Writing rules](RULES.md) explains the language.

When you change the rules, cellsh compares them with every `never` before they count. It looks at
which requests both could mean, not at examples. It has been tested against the decisions of the
membrane with thousands of random rules, but it is not a formal proof of the code.

## Files and history

While a session runs, the files are in memory. After each command that changed something, cellsh
writes the changes to disk and makes a commit. If it is cut off in the middle of a command, the
files are as they were after the last save.

A cell is an ordinary folder on your computer:

    ~/.local/share/cellsh/cells/work/
      tree/        the files
      git/         the history
      rules/       the rules that you write
      schedule     what runs at certain times, if you write one
      applied/     a copy of the rules, and the schedule, that count
      applied-git/ their history
      membrane/    the rules as cellsh reads them, the log of requests, and counters
      cron/        how the jobs of the schedule went
      services/    what should run all the time, how it goes, and what it wrote
      network/     the keys of the cell, and what waits in its boxes

## Sessions

![Three terminals, two sessions and one cell](images/sessions.svg)

Each session is a process in the background, with a screen of its own. Terminals connect to it
through a socket that only your account can open. They can leave and come back.

Sessions in a cell take turns with the files. One that has the turn first takes in what the
others changed. Before it gives the turn away, it saves what it changed itself. So there is one
history, and each commit has the changes of one session. A session that waits for a key or an
answer needs no turn, so it does not hold up the others.

## Cells that talk to each other

Cells in a [network](NETWORKS.md) can ask each other for things. The membranes of both decide:

1. The program in the first cell asks for `cell://pump/temperature`, as it would ask for a web page.
2. The membrane there finds an `allow`, writes the log and sends it, encrypted.
3. A process in the background answers for `pump`. It knows from the keys which cell asks, finds an `accept`, and
   writes the log of `pump`.
4. It gives the last value, starts a command, or hands it to a program that waits for it.
5. The answer is checked against the `accept`, and once more against the `allow` when it arrives.

There is no central server. The list of members is signed by whoever made the network, and says only who is who.

## What you have to trust

cellsh protects against what runs **in** a cell. That depends on:

- cellsh itself, which nobody outside the project has reviewed
- [Wasmtime](https://wasmtime.dev), which runs the WebAssembly
- your account and your computer. Whoever can use your account can change the rules, read the
  logins and type in the sessions
- the rules that you write
- the equipment. cellsh sees what is sent, not what the equipment does with it

## The code

| Folder     | What it is                                                                |
|------------|---------------------------------------------------------------------------|
| `shell`    | The interpreter. Knows nothing of the machine and builds for WebAssembly   |
| `runtime`  | Runs WebAssembly programs with Wasmtime                                   |
| `membrane` | The rules, the check and the decision. Knows no network, files or clock   |
| `bank`     | Banks and git objects. Knows nothing of the machine either                |
| `network`  | Keys, the list of members and encrypted connections, for cells that talk  |
| `cli`      | The `cellsh` command: cells, sessions, the network and the screen         |
| `programs` | The programs, built for WebAssembly                                       |
| `root`     | Makes a bank with the programs, to start a cell from                      |
| `sdk`      | Libraries and a template for those who write programs                     |

`shell`, `membrane` and `bank` do not use the operating system. That keeps the parts that decide
small and easy to test.

## Planned

None of this is built yet:

- a way for agents outside to use a cell, through MCP
- rules that depend on a measured value, such as the vibration of a machine
- networks of cells on several computers
- finding services and equipment by name in a local network, with Eclipse Arrowhead
- small computers next to the equipment
