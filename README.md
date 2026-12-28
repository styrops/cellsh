# cellsh

A Bash-compatible shell with a closed space around it, for AI agents and people who work
with real equipment.

An AI agent is at its best with a shell. But an ordinary shell can do everything that your
account can do, and one wrong command can reach a machine that moves. In cellsh the agent
works in a **cell**: it has its own files and programs, and sees nothing of the computer
around it. The only way out is the **membrane**, where a person has written down what may be
sent. Here `wget` may set the speed of a conveyor belt, up to 80 percent:

    site conveyor http://10.0.0.5
      local

    allow PUT conveyor /speed
      body
        percent number 0 to 80

A request with 95 is stopped, whatever the script that sent it looks like:

    stopped /bin/wget  PUT http://10.0.0.5/speed
        body.percent is 95, but may be number 0 to 80 (wget.rules, line 4)

- **Bash as you know it**, with loops, pipes and functions. It is an interpreter of its own.
- **Every program is WebAssembly.** No Linux program runs in a cell.
- **Everything is written down.** Each command is logged, and each one that changes files is
  a commit in git.
- **Cells can talk to each other**, encrypted, and only about what both sides allow.
- **Sessions like in tmux.** Leave an agent working, come back later, or watch it live.

**This is a first version.** Nobody outside the project has reviewed how safe it is. Do not
use it with real equipment that can hurt somebody.

## How it looks

A session in a cell, and a chat there with the [agent](https://github.com/styrops/agent):

![Starting a session, leaving it, going back, and asking the agent which pump needs attention](docs/images/session.gif)

Cells can also ask each other for things, and each keeps its own rights:

![Three cells in a network. An agent asks the cells of a heat pump and a cluster, and a setpoint that is too high is stopped at the membrane of the pump](docs/images/network.svg)

## Try it

Needs Linux or macOS, Rust 1.98 or later, a C compiler, `curl`, `patch` and `make`. [Installing](docs/INSTALL.md)
has it step by step.

    rustup target add wasm32-wasip1
    make build

    bin/cellsh new work                     # make a cell
    bin/cellsh work                         # go there
    bin/cellsh work -c 'echo hi > a; ls'    # or run one command in it

## Documentation

- [Why cellsh](docs/WHY.md): the problem, who it is for, and how it differs from Docker
- [Installing](docs/INSTALL.md): what you need, how to update and remove it
- [Getting started](docs/GETTING_STARTED.md): your first cell, session and rule
- [How it works](docs/HOW_IT_WORKS.md): cells, sessions, programs, the membrane and the code
- [Writing rules](docs/RULES.md): the rule language step by step, and invariants
- [The membrane](docs/MEMBRANE.md): every detail of the rules and what they mean
- [Writing programs](docs/PROGRAMS.md): your own programs, from a template
- [Networks](docs/NETWORKS.md): cells that ask each other for things
- [Many cells from one file](docs/UP.md): bring a whole network up at once
- [Schedules](docs/SCHEDULES.md): run commands at certain times
- [Services](docs/SERVICES.md): let something run all the time
- [Requirements](docs/REQUIREMENTS.md): what cellsh must do, and how far it has come
- [Reference](docs/REFERENCE.md): everything in detail

## For Claude Code and Codex

The skill `cellsh-program` tells them how to write programs for cellsh. They find it by themselves in
this repository. To have it everywhere:

    mkdir -p ~/.claude/skills ~/.agents/skills
    ln -s "$PWD/.agents/skills/cellsh-program" ~/.claude/skills/     # Claude Code
    ln -s "$PWD/.agents/skills/cellsh-program" ~/.agents/skills/     # Codex

## Tests

    make test        # also needs Bash 5.2 and Vim 9, to compare with

## Licence

MIT
