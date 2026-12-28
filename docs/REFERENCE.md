# Reference

Everything that cellsh does today, in detail. If you are new, begin with
[Getting started](GETTING_STARTED.md). `cellsh help` lists all commands.

- [Cells that last](#cells-that-last)
- [Sessions](#sessions)
- [What may leave a cell](#what-may-leave-a-cell)
- [Networks](#networks)
- [Programs by others](#programs-by-others)
- [At the prompt](#at-the-prompt)
- [The editor](#the-editor)
- [Banks](#banks)
- [What works](#what-works)
- [Different from Bash](#different-from-bash)
- [The sandbox](#the-sandbox)

## Cells that last

    /                    your files, in any order you like
    /bin                 the programs that come with cellsh
    /usr/bin             programs by others
    /usr/share/NAME      what else came with them, such as help
    /var/log/commands    every command, one file for each session
    /tmp                 temporary, in memory

`/bin`, `/usr` and the log are read-only in the cell. Everything else can be changed, and
all but `/tmp` is there the next time. `cellsh list` shows the cells.

**History.** Each command that changes files becomes a commit, with the command as its
message and the number of the session. A line at the prompt or a loop is one command, and so is a script that is called.
A cell is a folder in `~/.local/share/cellsh/cells` (or in `$XDG_DATA_HOME`), with its files
in `tree` and the history in `git`, where nothing in the cell can reach it:

    git --git-dir ~/.local/share/cellsh/cells/work/git log

Files that you put in `tree` yourself are taken in the next time the cell starts. A program
in `bin` or `usr` that was changed there is refused.

**A cell like another.** This makes one that is set up like `work`:

    cellsh new pump --like work

It gets what is in `/etc` and `/.kube`, the packages, and the rules that count in `work`. cellsh shows what the
rules allow and asks, or takes `--yes`. Everything else stays behind: other files, such as the memory of an
agent, the history, the schedule and the network. Services come along as files, and none is enabled. The rules
name the same logins, so the new cell can use those too.

**The agent.** If the cell has the program [`agent`](https://github.com/styrops/agent), `-a` goes to it at once, or
gives it one task. It is the same as typing `agent` in the cell:

    cellsh work -a
    cellsh work -a "How full is the tank?"

**The log** has a line for each command, with tabs between the parts:

    2026-12-24T14:02:11Z	pts/3	grep pressure manual.txt	1

These are the time it started, in UTC, the terminal where it was typed (`-` without one), the
command, and its exit code. In the command `\n`,
`\t` and `\\` stand for a new line, a tab and a backslash, and `\u001b` for a control
character. All but the exit code is written before the command runs, so a command without an exit
code never finished. If the log cannot be written, nothing runs. It goes into the history
with the next change, or when the session ends.

**Do not write passwords in commands.** They stay in the log and the history. Both are
protected from what runs in the cell, but not from those who can use your account.

## Sessions

`cellsh work` starts a session, with its own folder, variables and screen. It works like tmux:

    detach                       # typed in the session: leave it, and it goes on
    exit                         # end it, for everybody

    cellsh sessions work         # what runs in the cell
    cellsh attach work 2         # go back to session 2, or show it here too
    cellsh attach work 2 --watch # only look. Ctrl-C leaves
    cellsh detach work 2         # leave it on all terminals, also while a program runs
    cellsh stop work             # end all sessions in the cell, or one with a number
    cellsh --name pumps work     # start one with a name, to use instead of the number

Closing the terminal also leaves the session running. Several terminals can show the same one.
They see the same screen, all of them can type, and the smallest one decides the size. A
restart of the machine ends the sessions, but not the files.

All sessions in a cell share its files, history and rules. They take turns: while one runs a
command, the others get their turn about every 20 milliseconds, and one that waits for a key or
an answer keeps nobody out. So a file can change between two commands, and in the middle of a
long one, as with several shells on one machine. `/tmp` and mounted folders belong to one session. One
session sees the log of another when it is in the history. Packages can only be changed when there is no session.

Each session is a process of yours in the background. Terminals reach it through a socket
that only your account can open, never through the network, and nothing in a cell can see it.
Whoever can use your account can also type in your sessions. cellsh draws the screen itself, so
a program cannot change the title or the clipboard of your terminal, or ask it questions. That
does not go for a cell that is not kept, or for `-c`.

## Schedules

    cellsh cron check work       # what the file `schedule` of the cell means
    cellsh cron apply work       # let it count
    cellsh cron list work        # how the jobs went, and when they run next
    cellsh cron now work 1       # run job 1 now
    cellsh cron off work         # `cellsh stop work` does this too
    cellsh cron start            # run the schedules, after the computer has started
    cellsh cron service          # a file for systemd or launchd, to do that by itself

[Schedules](SCHEDULES.md) explains the lines, and what happens when something goes wrong.

## Services

    cellsh services work            # what runs in the cell all the time
    cellsh services work log tick   # what one of them wrote
    cellsh services work off        # end them. `cellsh stop work` does this too
    cellsh services work on         # let them run again

In the cell, `systemctl` and `journalctl` start and show them. See [Services](SERVICES.md).

## What may leave a cell

Nothing, until you write a rule. Programs have no network. They can only ask cellsh to send an
HTTP request, and it is sent if the rules for that program allow all of it, with its body.
Rules are for one cell, in `~/.local/share/cellsh/cells/work/rules`, with a file for each
command. This is `wget.rules`:

    allow GET https://www.example.com/*
      at most 100 per hour

    site conveyor http://10.0.0.5
      local

    allow PUT conveyor /speed
      body
        percent number 0 to 80

Then

    cellsh rules check work      # what is wrong, or what each command may do
    cellsh rules apply work      # the same, and the rules count from now on
    cellsh rules add work fetch  # look at the rules that come with a program, and accept them
    cellsh log work              # what was sent, and what was stopped and why
    cellsh log work --stopped

What a rule does not mention is not allowed, such as another field in the body. In
`common.rules` you can write what no rule may ever allow:

    site conveyor http://10.0.0.5
      local

    never PUT conveyor /speed
      body
        percent above 80

cellsh checks that no rule can break it, or shows a request that would. `local` lets a site be on
a private network, which is not allowed otherwise. A site that
several commands use belongs in `common.rules`, and then not in the other files. Names for kinds
of values can be there too. [Writing rules](RULES.md) explains the
language, and [The membrane](MEMBRANE.md) has every detail.

Nothing in a cell can see or change the rules or this log. A program is only told that
something is not allowed. A copy of a program in another folder has no rules. Everything is
stopped in a cell that does not last.

**Logins.** Do not write passwords in rules or give them to programs. cellsh can add them itself:

    cellsh login add shop https://api.example.com --token      # asks for the token
    cellsh login list
    cellsh login remove shop

and in `common.rules`:

    site shop https://api.example.com
      login shop

Besides `--token` there is `--user NAME` for a password, `--header NAME` for a key in a header of
its own, and `--certificate FILE --key FILE`. A login is only sent to the address it was added
for. The program never sees it: if the answer repeats it, cellsh puts `*` there. This does not
find a secret that the other side sends back in another form, such as encoded. Logins are in
`~/.local/share/cellsh/logins`, readable for your account and not encrypted.

## Networks

    cellsh network new hall-1 [DAYS]        # a group of cells that know each other
    cellsh network add hall-1 pump [NAME]   # let a cell in
    cellsh network remove hall-1 pump       # take it out
    cellsh network renew hall-1             # let the list count for longer, 30 days if nothing was said
    cellsh network list [hall-1]            # who is in it
    cellsh network boxes pump               # what other cells sent, and what waits
    cellsh network drop pump events         # throw away the first thing that waits

    cellsh up                               # all cells in cells.yaml, with their network, and show what they do
    cellsh up -d                            # the same, in the background. See UP.md
    cellsh down                             # end all that runs in them
    cellsh ps                               # which are up, and what runs there
    cellsh clean                            # delete all cells, networks and logins. It asks first
    cellsh network start | stop             # answer for the cells, in the background, or no more
    cellsh network service                  # a file for systemd or launchd, to start with the computer

In a cell, `/etc/hosts` lists the others, `ping` finds out whether one is there, `wget` asks at `cell://NAME/BOX`, and
`mailbox` tells and takes. [Networks](NETWORKS.md) explains all of it.

The key and the list of a network are in `~/.local/share/cellsh/networks/NAME`. Keep a copy of the key: without
it nobody can change the list.

## What programs can start

A program can run commands in its cell, as a script can. Each gets a session of its own: it starts
in `/`, has the same rights and rules as if you typed it, is in the log and the history, and shows
in `cellsh sessions`. It ends with the program that started it. A program can have 4 of them at the
same time, and they can start others only 3 levels deep. This needs a cell that lasts. What was
added with `--mount` is not there.

`timeout 10 COMMAND` uses this, and so does the agent.

## Programs by others

    cellsh install work tools.bank
    cellsh list work
    cellsh remove work tools

A package is a [bank](#banks) with programs. cellsh asks before it accepts a publisher for the first time, or
takes `--publisher ID` as the answer. A package can suggest rules for its programs. cellsh shows
what they allow and asks, or takes `--rules` as the answer. After that, only the same publisher can replace a
package, and no package can bring a program with a name that is taken. The signature and all
files are checked each time the cell starts.

Nothing in a cell can install anything. A package runs in the sandbox like every other
program, but it can read and change your files in the cell.

[Writing programs](PROGRAMS.md) makes one from a template. By hand: put programs in `bin`, and any rules in `rules/PROGRAM.rules`, next to a `bank.yaml` and an `index.md`, as in the folder
`root`, commit it all with git, and use `cellsh bank export` as below. Programs have no
`.wasm` in the name. Everything outside `bin` goes to `/usr/share`.

`cellsh upgrade work` gives a cell the programs of the cellsh that you run.

## At the prompt

Commands get colours while you type, and a command that does not exist is red. The prompt
shows the folder, whether it is read-only, how a command failed and how long a slow one
took.

| Key         | What it does                                                        |
|-------------|---------------------------------------------------------------------|
| Tab         | completes commands, files and variables                             |
| Right arrow | takes the grey suggestion, which is from what you typed before      |
| Up, Ctrl-R  | goes back to, or searches, what you typed before                    |
| Ctrl-C      | stops what runs, or clears the line. Twice on an empty line it ends the session |
| Ctrl-D      | ends the session                                                    |

`NO_COLOR=1` turns the colours off. The next session does not suggest
what you typed in this one.

## The editor

`vim FILE` (or `vi`) works like Vim, for what is used the most: counts, motions, operators,
text objects, visual mode, registers, macros, `.`, undo, searching, and `:` commands such as
`:w`, `:q`, `:%s/old/new/g`, `:g/word/d` and `:r FILE`. It has syntax colours for shell
scripts, Markdown, YAML, JSON, TOML, Rust, Python, C, Go and JavaScript. `:help` shows the
first steps.

It has no windows, no plugins, no settings file, no block selection (Ctrl-V) and no marks. Its
tests run thousands of random commands in it and in Vim, and compare the results.

## Banks

A bank is a set of files with a version, signed by its publisher, in one `.bank` file. It holds
knowledge, such as notes and documents, or programs, or both. Inside is a git bundle, so the files
can always be opened with git. Knowledge you mount, as here. Programs you
[install](#programs-by-others), and such a bank is called a package.

    cellsh --mount pumps.bank:/kb                  # read it in a cell
    cellsh bank open pumps.bank pumps              # open it into a folder
    cellsh --mount pumps:/kb                      # work in the folder
    cellsh bank export pumps new.bank --version 1.1.0 --key my.key

- A mounted `.bank` file is read-only. A release never changes, since that would break
  its signature. All of it is checked before the cell starts.
- An opened bank is an ordinary git repository. Each command that changes files in it
  becomes one commit, with the command as its message. A line at the prompt or a loop is
  one command, and so is a script that is called. The commands are kept in the history,
  so do not write passwords in them.
- cellsh does not overwrite the work of others: it needs a folder where everything is
  committed, and it does not save if another program changed the same file or made a
  commit in the meantime. It says so, and tries again after the next command.
- `export` makes a new release. It refuses a version that was released from this folder
  before, and a bank that breaks the rules of the format. Each `.md` file needs front
  matter with a `type`, for example.
- `cellsh bank new-key FILE` makes a key. Keep it: it is what makes you the same
  publisher next time. `cellsh bank show FILE` tells who published a release.
- `--publisher ID` refuses releases by anyone else. It goes for all banks in the cell, and
  can be given several times. A signature only tells who made a
  release, not that it is good.
- Encrypted releases ask for a passphrase, or read it with `--passphrase-file`.

A bank can also hold the programs of a cell:

    cellsh --root tools.bank --publisher ID

Then `/bin` and everything else come from the bank and are read-only, apart from
`/home` and `/tmp`. The bank must hold all programs the cell needs. This makes one with
the programs that come with cellsh, as `bin/root-VERSION.bank`:

    make root

The first time it makes a key in `~/.config/cellsh/key`. `KEY=FILE` uses another one, and
`VERSION=1.0.0` sets the version, which must be a new one when the programs have changed.

The bank can also be a part of cellsh, so that everything is one file. Build it with the path of the bank
in `CELLSH_ROOT`. Then `cellsh new` and `cellsh upgrade` take the programs from there, and not from the
folder next to cellsh. [`dists`](https://github.com/styrops/dists) does this, with more programs:

    CELLSH_ROOT="$PWD/bin/root-1.0.0.bank" cargo build --release --target-dir target/one

To make one of your own, put WebAssembly files in `bin`, without `.wasm` in the name, next
to a `bank.yaml` and an `index.md` as in the folder `root`, and export it.

## What works

Variables, arrays and associative arrays, all common forms of `${...}`, arithmetic,
quoting, brace expansion, file name patterns, `[[ ]]` with regular expressions,
functions, loops, `case`, `select`, pipes, redirects, here-documents, `$(...)`,
`<(...)`, `>(...)`, subshells, traps for `EXIT` and `ERR`, `set -euo pipefail`, and
these built-in commands:

    . : [ break builtin caller cd command continue declare detach dirs eval exec exit export
    false getopts hash jobs let local mapfile popd printf pushd pwd read readarray
    readonly return set shift shopt source test trap true type typeset unset wait

These programs come with it, with the usual options of the GNU programs:

    cat cell cron date echo find grep head journalctl ls mailbox mkdir ping rg rm sleep
    systemctl timeout vi vim wget

## Different from Bash

- Programs are WebAssembly files (WASI preview 1). A Linux program does not run.
- The parts of a pipe run one after the other, and `&` runs its command at once. The
  result is always the same from run to run, but an endless producer does not stop when
  its reader does. It stops when the pipe is full (64 MiB).
- `alias`, `kill`, `ulimit`, `umask`, `history`, `complete`, `coproc`, `read -t` and
  `trap` for `DEBUG` and `RETURN` are not supported. They give an error that says so.
- `declare -f` shows a function as it was written. Associative arrays list their keys in
  sorted order.
- `time` only shows the real time.
- Values are UTF-8 text.
- Where a regular expression can match in several ways, the first alternative wins, not
  the longest.
- Files have no owner, no permissions and no dates. `ls -t` and `find -newer` still know
  what was changed last, and `ls -l` shows the type and the size.
- `cron` is not the one of Linux. It plans a few jobs, see [Schedules](SCHEDULES.md#jobs-of-programs).
- `systemctl` and `journalctl` are for the services of the cell and know the most common commands, see
  [Services](SERVICES.md).
- `date` is always in UTC and cannot set the time. `-d` only takes `@SECONDS`.
- `timeout` takes seconds and has no options. What the command writes as errors comes with its output.
- `ping` only reaches cells in the same network, and `cell` and `mailbox` are programs of cellsh.
- `find` has no `-exec`. `grep` has no back-references.
- `rg` is ripgrep 16.0.0, with all its options but `--pre`, `--search-zip` and `--pcre2`. It is
  changed in two places, so that it knows the folder of the shell and whether something is piped
  to it. See `programs/ripgrep`.
- `wget` takes an address without `https://` as https, not http. `-q` still shows errors. It
  downloads no whole sites, and has no `-c`, `-r` or `-i`.
- Programs start in the folder `/` and find the folder of the shell in `PWD`. Programs
  that were not made for cellsh may only understand absolute paths.

## The sandbox

A program can read its arguments, its exported variables and standard input, write to
standard output and standard error, use the files of its cell, get random numbers, ask what
time it is, and exit. At a terminal it can also ask for its size and for each key as it is pressed, which
an editor needs. In a cell that lasts it can ask for HTTP requests, run commands,
plan jobs, and tell and take what other cells ask for, see above. That is all the
runtime offers. A program that asks for anything else does
not start.

Programs are WebAssembly, and are compiled to machine code before they run, with the limits below
built in. That takes up to a tenth of a second for a large program, so it is only done once: the
result is kept in `~/.local/share/cellsh/compiled`, up to 512 MB of it. Only what cellsh compiled
itself is used, never something from a package. The folder can be deleted at any time.

| Limit                             | Value                      |
|-----------------------------------|----------------------------|
| Instructions for each program run | 600 000 000 000, about half a minute. A program that waits, such as for a key, gets them anew |
| Memory for each program           | 64 MiB                     |
| Size of a file or a pipe          | 64 MiB                     |
| Open files for each program       | 100                        |
| Commands that a program runs at the same time | 4              |
| Body of a request, and of an answer | 4 MiB and 64 MiB         |
| Content between cells             | 60 000 bytes, and 30 000 for what a program tells or answers |
| Memory for the whole of cellsh    | 2 GiB, then it is ended    |
| Nested calls                      | 1000                       |

The shell itself has no time limit: `while :; do :; done` runs until Ctrl-C.
