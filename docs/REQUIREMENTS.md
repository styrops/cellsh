# Requirements

What cellsh must do, and how far it has come. In one sentence:

> The agent may do what it likes inside, what goes out is limited, and everything can be traced.

**Built** means that it works today and has tests. Nobody outside the project has reviewed it.

## Traceable

One must be able to see afterwards what was done, when, by whom and with what result.

| #  | Requirement | Status |
|----|-------------|--------|
| T1 | Every command is logged, with its time, session and exit code | Built |
| T2 | Every change to the files of a cell is in git, with the command that made it. `/tmp` is not kept | Built |
| T3 | Every request is logged, also those that were stopped, and why | Built |
| T4 | A command does not start, and a request is not sent, if it cannot be logged first | Built |
| T5 | Nothing in a cell can change the logs or the history | Built |
| T6 | The log says which person or agent did it | Partly: it says which terminal |
| T7 | Every change to the rules and the schedule that count is in git | Built |
| T8 | One can prove that nobody changed the logs or the history, not even the owner of the account | Not built |
| T9 | A session can be replayed, without sending anything | Not built |
| T10 | The log says why: which task led to the command | Not built |

## Contained

A program does not have to be trusted. WebAssembly does not make it hard to *write* a malicious
program. It makes it hard for that program to *do harm*, since it can only call the functions that
cellsh gives it. It can still spoil files in the cell, and use what the rules allow.

| #  | Requirement | Status |
|----|-------------|--------|
| C1 | Every program is WebAssembly. None can reach the files, programs or network of the computer | Built |
| C2 | Nothing leaves a cell unless a rule for that program allows all of it | Built |
| C3 | Programs can use a login without seeing it | Built |
| C4 | Programs by others are signed, and are checked each time a cell starts | Built |
| C5 | A program cannot use more memory or computing than it is allowed | Built |
| C6 | A program cannot control the terminal of the person who watches | Built for sessions, not for `-c` or a cell that is not kept |
| C7 | Another cell can only ask for what a rule accepts from it, and what it starts has fewer rights than a person | Built |
| C8 | What cells say to each other is encrypted, and each knows which cell the other one is | Built, for cells on one computer |

## Safe for equipment

cellsh does not replace emergency stops or certified safety functions.

| #  | Requirement | Status |
|----|-------------|--------|
| E1 | Rules limit the values that are sent, not only the address | Built |
| E2 | An [invariant](RULES.md#invariants-what-must-never-happen) holds for all programs, whatever their rules say | Built, for one request at a time |
| E3 | Rules can limit how often something is sent | Built |
| E4 | Rules can depend on a measured value, and on how old it is | Not built |
| E5 | Invariants can be about several requests after each other | Not built |
| E6 | A person can be asked before a certain request is sent | Not built |
| E7 | Everything in a cell can be stopped at once | Built. It does not bring the equipment to a safe state |
| E8 | Whoever sends a command to another cell learns whether it was done, was not done, or that nobody knows | Built |

## Usable

| #  | Requirement | Status |
|----|-------------|--------|
| U1 | People who do not program can read the rules | Built, not tried with users |
| U2 | Ordinary Bash scripts work, and what is not supported gives a clear error | Built, see [Different from Bash](REFERENCE.md#different-from-bash) |
| U3 | People and agents can share a session, and a person can watch | Built |
| U4 | AI agents can use a cell directly | Built: the [agent](https://github.com/styrops/agent) runs inside, and others can use `-c`. There is no MCP |
| U5 | Others can write programs for it, with a kit and a guide | Partly: `sdk/cell` and `sdk/tui` are libraries for Rust |
| U6 | It works without a cloud or an internet connection | Built |
| U7 | It can run commands at certain times, decided from outside of the cell | Built |
| U8 | It runs on small computers next to the equipment | Not tried |
| U9 | Something can run in a cell all the time, also after a restart, and a person can end it from outside | Built. After a restart the process that runs it needs systemd or a command |
| U10 | Agents in different cells can give each other work, and it cannot go on for ever | Built, for cells on one computer. Tried with one model |

## Trustworthy

| #  | Requirement | Status |
|----|-------------|--------|
| R1 | In doubt, the answer is no | Built |
| R2 | The part that decides is small, uses no operating system and can be tested by itself | Built |
| R3 | All of the code is open | Built |
| R4 | Others have reviewed how safe it is | Not done |

## What comes first

T6 and T8 are the most important gaps. That everything can be traced only holds in full when one
knows who did it, and can show that nobody changed the log.
