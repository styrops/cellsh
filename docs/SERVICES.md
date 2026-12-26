# Services

A service is a command that runs in a cell all the time, without a session and without anybody
watching. It can read a sensor every ten seconds, send values to a controller, or let an agent answer
other cells. It works like in Debian: a small file says what to run, and `systemctl` starts it.

What should run at certain times instead, such as each morning, belongs in a [schedule](SCHEDULES.md).

## A first service

Everything here is typed in the cell. First the command, in `/tick.sh`:

    #!/bin/bash
    while true; do
        echo "it is $(date)"
        sleep 10
    done

Then the file that makes a service of it, `/etc/systemd/system/tick.service`:

    [Unit]
    Description=Tells the time

    [Service]
    ExecStart=/tick.sh
    Restart=on-failure

    [Install]
    WantedBy=multi-user.target

Start it now, and each time that the computer starts:

    systemctl enable --now tick
    systemctl status tick
    journalctl -u tick -f

You can leave the cell. The service goes on.

## Commands in the cell

| Command                          | What it does                                             |
|----------------------------------|----------------------------------------------------------|
| `systemctl start NAME`           | runs it now                                              |
| `systemctl stop NAME`            | ends it                                                  |
| `systemctl restart NAME`         | ends it and runs it again, with what its file says now   |
| `systemctl enable NAME`          | lets it start with the computer. `--now` starts it too   |
| `systemctl disable NAME`         | no longer. `--now` ends it too                           |
| `systemctl status NAME`          | how it goes, with the last lines that it wrote           |
| `systemctl is-active NAME`       | only `active` or not, for scripts. Also `is-enabled`     |
| `systemctl list-units`           | all of them                                              |
| `systemctl daemon-reload`        | looks whether the files are right                        |
| `journalctl -u NAME`             | what it wrote. `-n 20` for the last lines, `-f` to go on |

`start` waits half a second and says if the service ended with an error at once.

## The file

| Setting              | Meaning                                                               |
|----------------------|-----------------------------------------------------------------------|
| `Description`        | what it is, for people                                                |
| `ExecStart`          | the command, a line for the shell                                     |
| `Restart`            | `no`, `on-failure`, `on-success` or `always`. `no` if not given       |
| `RestartSec`         | how long to wait before that, such as `10` or `1min`. One second if not given |
| `Environment`        | variables, such as `PLACE=hall "NAME=pump 3"`                         |
| `WorkingDirectory`   | the folder where it begins. `/` if not given                          |
| `WantedBy`           | `multi-user.target`, needed for `enable`                              |

**A setting that is not known here is an error**, with its line, and never left out in silence. So a
file from Debian either works or says why not. There are no timers, sockets or users.

## From outside

    cellsh services work            # what runs in the cell
    cellsh services work log tick   # what it wrote
    cellsh services work off        # end all, and let none start
    cellsh services work on

`cellsh stop work` does the same as `off`, and ends all sessions too. Nothing in the cell can switch
the services on again. Only you can, from outside.

## What a service may do

The same as any other command in the cell. Its programs have the same [rules](RULES.md), its requests
are in the same log, and what it changes is in the same history. In the log of commands it is marked
with `service`.

| Limit                              | Value                                                        |
|------------------------------------|--------------------------------------------------------------|
| Services that run or are enabled   | 5 for each cell                                              |
| Starts                             | after 5 in 10 seconds it is left alone, and `failed`         |
| What it writes to its journal      | 1000 lines in 10 seconds. The oldest go after 1 MB           |

An agent in the cell can start services as well. So it can set something up that goes on without it,
and needs no model for it.

## Good to know

- **`/tmp` is its own.** Other sessions do not see what a service writes there, and it is gone when the
  service ends. That is a good place for values that change all the time.
- **Other files are shared.** A service works in turn with the sessions of the cell, and each sees what
  the others changed. Each change to a file outside of `/tmp` ends up in the history, so do not write
  a counter there every second.
- **If the power fails**, up to five minutes of changes to files can be lost.
- **`&` does not make a service.** It runs its command at once and waits for it.

## After the computer has started again

The same process in the background runs services and schedules. It starts by itself when you start a
service, but not with the computer, unless you set that up once. See
[Schedules](SCHEDULES.md#after-the-computer-has-started-again). Then those that are enabled start
again, and others do not. `cellsh services work` says if nothing runs them.
