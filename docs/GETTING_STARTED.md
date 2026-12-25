# Getting started

This takes about ten minutes, and some more the first time you build. You make a cell, work in
it, leave a session running, and let one program reach one website.

## 1. Build

You need Linux, [Rust](https://rustup.rs) 1.98 or later, a C compiler and `make`.

    git clone https://github.com/cellsh/cellsh
    cd cellsh
    rustup target add wasm32-wasip1
    make build
    export PATH="$PWD/bin:$PATH"

The program is `bin/cellsh`, and it needs the folder `bin/programs` next to it.

## 2. Make a cell

    cellsh new work
    cellsh work

You are now at a prompt in the cell. Look around:

    ls /
    mkdir pumps
    echo "p1 4.2 bar" > pumps/log.txt
    grep p1 pumps/log.txt
    cat /etc/passwd

The last one says `No such file or directory`. The cell has its own files, and there is
nothing in it of your computer. Try `vim pumps/log.txt` too. `:wq` saves and leaves.

## 3. Leave, and come back

Type

    detach

You are back in your own shell, and the session goes on without you. See it, and go back:

    cellsh sessions work
    cellsh attach work

Do the same in a second terminal, and type something. Both show the same. Type `exit` when you
want to end the session. The files stay.

## 4. See what happened

Each command is in a log in the cell:

    cellsh work -c 'cat /var/log/commands/*'

`-c` runs one command and is done. Scripts and agents use a cell this way.

Each command that changed files is a commit. This is ordinary git, outside of the cell:

    git --git-dir ~/.local/share/cellsh/cells/work/git log

## 5. Let something out

A new cell may send nothing:

    $ cellsh work -c 'wget -qO - https://example.com/'
    wget: https://example.com/: this is not allowed from here

The program is not told why, but you can see it:

    $ cellsh log work
    2026-12-25T14:16:44Z stopped /bin/wget  GET https://example.com/
        there are no rules for /bin/wget

Write a rule. Rules are files on your computer, where nothing in the cell can reach them:

    cat > ~/.local/share/cellsh/cells/work/rules/wget.rules <<'END'
    allow GET https://example.com/*
      at most 10 per hour
    END

See what it means, and then let it count:

    $ cellsh rules check work
    wget may
      GET https://example.com/*, at most 10 per hour
    ...
    $ cellsh rules apply work

Now the first command works. `https://example.org/` is still stopped.

## 6. A rule for a machine

Say that a conveyor belt can be controlled at `http://10.0.0.5`, and that it breaks above 80
percent. First write down the promise, in `common.rules` in the same folder:

    site conveyor http://10.0.0.5
      local

    never PUT conveyor /speed
      body
        percent above 80

`local` means that it is on a private network, which cellsh does not allow otherwise. Then the
rule, in `wget.rules`, with a mistake:

    allow PUT conveyor /speed
      body
        percent number 0 to 100

You need no conveyor belt to see that this is wrong:

    $ cellsh rules check work
    cellsh: the rules are not right
    wget.rules, line 1: this rule breaks a promise (common.rules, line 4)
      example: PUT http://10.0.0.5/speed  {"percent":81}

With `0 to 80` it is right, and `cellsh rules apply work` lets it count.

## 7. Clean up

    cellsh stop work       # ends all sessions in the cell

There is no command that deletes a cell. It is the folder
`~/.local/share/cellsh/cells/work`, with all its history.

## Next

- [Writing rules](RULES.md)
- [How it works](HOW_IT_WORKS.md)
- [Reference](REFERENCE.md), with logins, packages, knowledge banks and what differs from Bash
