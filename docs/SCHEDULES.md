# Schedules

A cell can run commands by itself, at certain times. You decide when, from outside of the cell. A
program in the cell cannot see the schedule or change it, but can plan a few jobs of its own.

## A first schedule

Write it in the file `schedule`, in the folder of the cell. `cellsh list` shows where that is.

    # Look at the pumps.
    */10 * * * *   /check-pumps.sh
      at most 5 minutes

    0 6 * * mon    /weekly-report.sh

Then check it, and let it count:

    cellsh cron check work
    cellsh cron apply work

`check` shows the next times for each job. A schedule does not count before `apply`, and a later
change to the file does not either.

## The lines

The five parts are those of cron: minute, hour, day of the month, month, day of the week.

| Part         | Means                                            |
|--------------|--------------------------------------------------|
| `*`          | every                                            |
| `5`          | only 5                                           |
| `1-5`        | from 1 to 5                                      |
| `*/10`       | every tenth, from the lowest                     |
| `0,30`       | 0 and 30                                         |
| `mon`, `jan` | days of the week and months can have their names |

`@hourly`, `@daily`, `@weekly`, `@monthly` and `@yearly` take the place of all five. If both a day
of the month and a day of the week are given, one of them is enough, as in cron. Times are in the
time zone of the computer.

`at most 5 minutes` below a job stops it after that time. It can also be seconds or hours. Without
it, the limit is one hour.

## How it went

    cellsh cron list work

shows for each job how it went the last time, where its output is and when it runs next. The output
of the last 200 sessions is kept.

Each run is a session of its own. While it runs, you can watch it with `cellsh attach work NUMBER
--watch`. In the log of the cell its commands are marked with `cron`. `cellsh cron now work 1` runs
job 1 at once, to try it.

## Jobs of programs

What runs in the cell, such as an agent, can plan jobs too, with the program `cron`:

    cron add '*/30 * * * *' '/check.sh >> /check.log'
    cron list
    cron drop 1

They count at once, so they have limits: 5 jobs for a cell, and each at least 10 minutes apart.
Inside the cell only these can be seen and changed, never yours. In `cellsh cron list work` they
stand after yours, marked with `by a program in the cell`, and `cellsh cron drop work 3` takes one
away. `cellsh cron off` and `cellsh stop` end all of them.

## When something is wrong

- **It still runs since the last time.** Then it is skipped, so the same command never runs twice
  at once. *Different* jobs can run at the same time.
- **The computer was off or asleep.** What was missed is not done later. Many late commands at once
  could be dangerous for a machine.
- **The clocks change.** An hour that comes twice counts once. A time that is left out that day is
  skipped.
- **It takes too long.** It is stopped, and the list says so.
- **You want everything to stop.** `cellsh stop work` ends all sessions and switches the schedule
  off. `cellsh cron off work` only switches it off, and lets what runs go on.

## After the computer has started again

One process in the background runs the schedules and [services](SERVICES.md) of all your cells. `apply` starts it, but it is
gone after a restart. With systemd, it can start by itself:

    mkdir -p ~/.config/systemd/user
    cellsh cron service > ~/.config/systemd/user/cellsh.service
    systemctl --user enable --now cellsh
    loginctl enable-linger

The last line lets it run when you are not logged in. Without systemd, run `cellsh cron start`.

On macOS the same command writes a file for launchd, which counts from the next login on:

    cellsh cron service > ~/Library/LaunchAgents/com.github.styrops.cellsh.cron.plist

`cellsh cron list` says if nothing runs the schedules.

## What you decide, and what you do not

You decide *when* `/check-pumps.sh` runs. The script itself is in the cell, so programs there can
change *what* it does. The [rules](RULES.md) still limit what it can send. If the script must not
change, put it in a signed package.

Schedules count in minutes. What must happen within seconds belongs in the machine itself.

## The history

The rules and the schedule that count have a history in git, with a commit for each time that they
changed:

    cd ~/.local/share/cellsh/cells/work
    git --git-dir applied-git log --patch

It is outside of the cell too. It shows when something changed and at which terminal, but it is
not signed, and whoever has your account can change it.
