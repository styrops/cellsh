# Many cells from one file

One file can describe several cells, what they may ask each other, and what runs in them. Then one command brings
all of them up at once:

    cellsh up

This is like Docker Compose, with one difference that matters: you see what every cell may do, and say yes to all of
it together.

## The file

The file is called `cells.yaml`. Next to it is a folder for each cell, with what goes into that cell:

    hall/
      cells.yaml
      agent/    nucleus.toml  common.rules  nucleus.rules
      pump/     pump.sh  setpoint.sh  pump.service  common.rules  mailbox.rules

    network: hall

    logins:
      cluster:
        kubeconfig: ~/.kube/config

    cells:
      agent:
        purpose: Looks after the hall
        files:
          nucleus.toml: /etc/nucleus.toml
        rules: [common.rules, nucleus.rules, kubectl]

      pump:
        purpose: Runs the heat pump
        files:
          pump.sh: /pump.sh
          setpoint.sh: /setpoint.sh
          pump.service: /etc/systemd/system/pump.service
        rules: [common.rules, mailbox.rules]
        services: [pump]
        schedule: schedule

| Setting    | Meaning                                                                                   |
|------------|-------------------------------------------------------------------------------------------|
| `network`  | the name of the [network](NETWORKS.md) that all of them are in                            |
| `logins`   | where the secrets are that cells need. See [below](#secrets)                              |
| `purpose`  | what a cell is there for. The other cells see it                                          |
| `prompt`   | what the agent in the cell is told, besides what all agents are. See [below](#prompts)    |
| `files`    | what goes into the cell: a file or folder on the left, and its place in the cell on the right |
| `rules`    | files with [rules](RULES.md), each named after its program. A name without `.rules`, such as `kubectl`, means the rules that come with that program |
| `services` | which [services](SERVICES.md) run. The file of each one has to be under `files`           |
| `schedule` | a file with commands for [certain times](SCHEDULES.md)                                    |

All but `network` and `cells` can be left out. A setting that cellsh does not know is an error.

**One file for several cells**: put it next to `cells.yaml`, and name it with `../` in each cell that needs it. Rules
can be shared in the same way. Then the address of a model is only in one place:

    cells:
      agent:
        files:
          ../nucleus.toml: /etc/nucleus.toml
        rules: [../common.rules, nucleus.rules]
      planner:
        files:
          ../nucleus.toml: /etc/nucleus.toml
        rules: [../common.rules, nucleus.rules]

After a change, `cellsh up` puts the new file in all of them.

On your computer the cells are called `hall-agent` and `hall-pump`, so that another file can have an `agent` too.
Among each other they are `agent` and `pump`, also in the rules.

## The commands

| Command             | What it does                                                          |
|---------------------|-----------------------------------------------------------------------|
| `cellsh up`         | makes the cells, or does only what is new in the file, and shows what they do. Ctrl-C ends them |
| `cellsh up -d`      | the same, but the cells run in the background                         |
| `cellsh up --verbose` | also shows all that the agents say and think, for finding out what goes wrong |
| `cellsh up --check` | says what it would do, and changes nothing                            |
| `cellsh up --yes`   | does not ask. Scripts use it with `-d`                                |
| `cellsh ps`         | which cells are up, and what runs in them                             |
| `cellsh down`       | ends all that runs in them. The cells stay, with all their files      |

All take `-f FILE` for another file than `cells.yaml` in this folder.

`up` first looks at everything. If something is wrong, it says what, and changes nothing. It also compares the rules:
if the agent may ask the pump for something that the pump does not accept, you hear it before anything runs.

`up` asks when a cell gets new rules, a login or a schedule. Changed files and services alone need no yes, since the
rules still limit what they can reach.

## What the cells do

Without `-d`, `cellsh up` stays, and shows what happens in all cells:

    pump    pump.service: started
    agent   $ nucleus "The hall is too cold. Make it 21 degrees."
    agent   GET cell://sensor/temperature: 200, 14 bytes
    agent   PUT cell://pump/setpoint: 200, 12 bytes
    agent   STOPPED GET cell://pump/log by /bin/wget: no rule allows this

- what services write, and when they start and end
- each command when it starts, and once more if it fails
- each request when it is over, with its status. One between two of the cells is shown for the one that asked
- each request that was stopped, and why

Long lines are cut. All of it is also in the logs: `cellsh services hall-pump log pump` and `cellsh log hall-agent`.

**Ctrl-C ends all the cells**, like `cellsh down`, and so does closing the terminal. That includes sessions in other
terminals. If the cells were in the background already, `cellsh up` shows what they do from now on, and Ctrl-C ends
them too.

**`cellsh up --verbose`** is for finding out why an agent did something. It shows the conversations of all agents as
they go: what they were told, what they thought, each tool they used and what came back. Nothing is cut, and requests
are shown with their content, up to 1000 bytes. It can be a lot, and it can hold what should not be seen by all. The
conversations come from `/transcripts` in each cell, where nucleus writes them.

## Prompts

All agents have the same instructions from nucleus. With `prompt` you tell one of them what its part is:

    cells:
      climate:
        purpose: Looks after the temperature in the hall
        prompt: |
          You look after the temperature in the hall. People work here from 6 to 18
          and want at least 20 degrees then. Answer shortly, with numbers.
        files:
          climate.md: /memory/index.md

| What              | Who reads it                                                                     |
|-------------------|----------------------------------------------------------------------------------|
| `purpose`         | the other cells, so that they know whom to ask                                   |
| `prompt`          | the agent in the cell, as a part of its system prompt. It is in `/etc/prompt.md` |
| `/memory/index.md` | the agent too, but it goes on writing there itself                              |

A changed prompt counts from the next conversation on, and `up` starts the services of the cell again. What an agent
must never do belongs in the rules, since a prompt is only a wish.

## Secrets

The file never has a secret in it, only the path to one. So you can keep the folder in git. cellsh reads
the secret when you run `up`, and keeps it as a [login](REFERENCE.md#what-may-leave-a-cell). No cell ever sees it.

| What                      | How                                                                      |
|---------------------------|--------------------------------------------------------------------------|
| a Kubernetes cluster      | `kubeconfig: ~/.kube/config`, and `context: NAME` for another than the current one |
| a token                   | `address: https://example.com` and `token: ~/secrets/token`              |
| a password                | `address`, `user: NAME` and `password: ~/secrets/password`               |
| a key in a header         | `address`, `header: x-api-key` and `secret: ~/secrets/key`               |
| a certificate             | `address`, `certificate: FILE` and `key: FILE`                           |

With `authority: FILE` you name the certificate that the server is checked with, if it is not a public one. A
kubeconfig has all of this already.

A login does nothing until a rule names it. This is `common.rules` of the cell, with the address that is in the
kubeconfig:

    site cluster https://10.0.0.1:6443
      local
      login cluster

- **`up` says which file a login comes from and which address it is sent to**, before you say yes. Look at both if
  somebody else wrote `cells.yaml`.
- **Under `files` there can only be what is in the folder of `cells.yaml`.** So nobody puts `~/.kube/config` in a cell
  by mistake. `up` also refuses a file that has the secret of one of the `logins` in it.
- **cellsh runs no command to get a login.** Some kubeconfigs start a program such as `aws` or `gke-gcloud-auth-plugin`.
  For those, use a token of a service account.
- **After a secret has changed**, run `up` again.

`kubectl` in the cell also needs `/.kube/config`, with the address and without `users`. See
[kubectl](https://github.com/styrops/kubectl#start).

## What stays

Cells last, and `up` never makes one anew. The memory of an agent and all that programs wrote stay.

If a file was changed in the cell, `up` leaves it and says so. To get yours from the folder, remove the one in the
cell and run `up` again. The rules are different: those in the folder count, and take the place of what
is in `rules` of the cell.

A cell that you take out of the file stays as it is. `cellsh down` still ends it.

`cellsh clean` deletes everything, also cells that are not in the file. See [Begin again](INSTALL.md#begin-again).

## Not built yet

- cells on several computers
- [packages](PROGRAMS.md) in the file. Install them with `cellsh install hall-pump FILE.bank`, after the first `up`
- several cells with the same settings, such as ten sensors
