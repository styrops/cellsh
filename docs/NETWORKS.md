# Networks

Cells can talk to each other. One cell can be responsible for a heat pump, another one for a
Kubernetes cluster, and an agent in a third can ask both how they are. Such a group of cells is
called a **network**. This guide makes one, and then explains how it works.

![Three cells in a network. An agent asks the cells of a heat pump and a cluster, and a setpoint that is too high is stopped at the membrane of the pump](images/network.svg)

So far, all cells of a network have to be on the same computer and belong to the same account.
Several computers are [planned](#not-built-yet).

To describe a whole network in one file and bring it up at once, see [Many cells from one file](UP.md).

## The five things to know

1. **Being in a network gives no rights.** It only means that the cells know each other's names and
   keys. What they may ask is in the rules.
2. **Both sides have to agree.** The one that asks needs an `allow`, and the one that answers needs an
   `accept`. The answer is checked on both sides too.
3. **All content is JSON**, one record at a time. So the membrane can read it.
4. **Everything is encrypted**, also between two cells on one computer.
5. **It is only between cells.** There are still no sockets, and the internet is reached with
   `http` and `https` as before.

## A first network

    cellsh new agent
    cellsh new pump

    cellsh network new hall-1
    cellsh network add hall-1 agent
    cellsh network add hall-1 pump

Each cell now has a name in the network, an ID and keys. In the cell, `/etc/hosts` shows who is there:

    $ cellsh agent -c 'cat /etc/hosts'
    # The cells in the network. Being here gives no rights. cellsh writes this file.
    87130cc3…390e19  agent  # this cell
    590dc164…5091bc  pump

Let the pump tell its temperature. This is `mailbox.rules` in the cell `pump`:

    accept GET agent /temperature
      reply
        celsius number
      valid for 1 minute

And let the agent ask. This is `wget.rules` in the cell `agent`:

    allow GET cell://pump/temperature
      reply
        celsius number

    cellsh rules apply pump
    cellsh rules apply agent

Now try it:

    $ cellsh pump -c 'mailbox set temperature "{\"celsius\":21.4}"'
    $ cellsh agent -c 'wget -qO- cell://pump/temperature'
    {"celsius":21.4}

`cell://pump/temperature` is an address like any other: `pump` is the cell and `temperature` is a **box**
in it. A box is one word, and it exists because a rule mentions it.

## Three kinds of boxes

| What it is for                        | Rule of the receiver                  | What happens                           |
|---------------------------------------|---------------------------------------|----------------------------------------|
| **How something is**, such as a temperature | `accept GET` with a `reply`     | A program says it with `mailbox set`. Others get the last value |
| **Something to do now**, such as a new setpoint | `accept PUT`, maybe with `run` | It is done now or not at all           |
| **Something to do in order**, such as events | `accept POST` with `keep`      | It waits in the box until it is its turn |

### How something is

Only the last value counts. With `valid for 1 minute`, a value older than that is not given away. The one that
asks gets "too old" instead, so a pump that has stopped does not look like one that is well. The header `age`
in the answer says how many seconds old the value is.

The values are only in memory. After a restart there is nothing until the program has said it again.

### Something to do now

A setpoint that arrives an hour late can do harm. So by default nothing is kept: a command is delivered now, or the
sender hears why not. It can be delivered in two ways.

**A command that cellsh starts**, with `run` in `common.rules` of the pump:

    accept PUT agent /setpoint
      at most 5 per minute
      body
        celsius number 15 to 25
      reply
        ok yes
      run /setpoint.sh "$1"
      answer within 20 seconds

`$1` is the name of the cell that asked. The content is the standard input of the command, and never a part of the line that the
shell reads, so nobody can hide a command in it. What the command writes is the answer, in JSON. An
exit code other than 0 means that it failed.

**A program that waits.** Without `run`, the rule goes in the file of a program, which takes one thing at
a time:

    mailbox take setpoint '{"ok":true}'       # waits, writes the content, and answers

If no program is there, the sender is told "nobody there" at once.

The agent sends it like this:

    wget -qO- --method PUT --header 'content-type: application/json' \
      --body-data '{"celsius":21}' cell://pump/setpoint

Only one command for a box is worked on at a time. Others are told "busy".

### Something to do in order

    accept POST k8s /events
      body text up to 100
      keep 20
      valid for 2 hours

Up to 20 are kept, on the disk. The sender hears "kept", which only means that: it does not know if or when it is done. The 21st
is refused with "full", so the sender always knows.

They come out in the order they came in. The next one waits until the one before is done. If one **fails**, the box
stops, since the ones after it may depend on it. It goes on when the one that failed is too old, or when you
throw it away:

    cellsh network boxes pump         # what waits, and what failed
    cellsh network drop pump events   # throw away the first

Because of that `keep 20` always needs a `valid for`. `keep latest` keeps only the newest: a new one takes the
place of the old one, and goes on also if the one before failed.

## Streams

Add `?follow` to the address of a value, and the connection stays open:

    $ wget -qO- 'cell://pump/temperature?follow'
    {"celsius":21.4}
    {"celsius":21.5}
    {"celsius":21.7}

A stream is no other kind of thing than a message. It is an answer that goes on, with a record on each line. **Each
record goes through the rules on both sides**, as if it had been asked for by itself. A record that they do
not allow is replaced by `null`, so that one sees that something is missing. The log says why.

- Only the newest value counts. A reader that is slow misses some in between, and never holds up the pump.
- `at most 2 per second` in the `accept` limits how many records are sent.
- If the rules change, or a cell is taken out of the network, streams that this no longer allows end within a second.

## Asking in words

With an agent in each cell, they can also ask each other in words. First say what each cell is there for.
You do that from outside, so no cell can claim to be something else:

    cellsh network purpose hall-1 pump "Looks after the heat pump in hall 1"

In a cell, the program `cell` shows who is there and sends messages:

    $ cell list
    agent  87130cc3a1f2  (this cell)
    pump   590dc1645e09  Looks after the heat pump in hall 1
    $ cell msg pump "Is everything well? What is the temperature?"
    All is well. It is 21.4 degrees, and the setpoint is 21.
    $ cell broadcast "Did anything unusual happen tonight?"

`msg` takes a name or the start of an ID, and waits for the answer. `broadcast` asks all others at the
same time and shows each answer when it comes.

Somebody has to answer. That is `agent serve` as a [service](SERVICES.md), or a program of your own that
takes what is in the box `message`. As always, both sides have to agree. This is `cell.rules` in `agent`:

    allow PUT cell://pump/message
      body text up to 4000
      reply text up to 8000

and this belongs in `agent.rules` in `pump`:

    accept PUT agent /message
      body text up to 4000
      reply text up to 8000
      answer within 10 minutes
      at most 20 per hour

- **The membrane cannot judge a text.** It sees who asks, how long the text is and how often. What the
  agent in `pump` can do because of it is what the *other* rules of `pump` allow. For equipment, a box
  such as `/setpoint` with a number from 15 to 25 is safer than words.
- **Such a rule lets the other cell give work.** The agent does what it asks if that can be undone, also a script or
  a service that goes on. So accept messages only from cells that you would let work here.
- **One at a time.** While the agent answers, others are told that it is busy.
- **It cannot go on for ever.** At most three cells lead to each other, a question never comes back to a cell
  that led to it, and a cell that answers cannot send to all.
- **Each answer uses the model.** So `at most 20 per hour` also limits what it costs.

## Did it arrive?

For a machine this is the most important question. There are three answers and not two:

| What the program sees                         | What it means                                                  |
|-----------------------------------------------|----------------------------------------------------------------|
| status 200                                    | It is done                                                     |
| status 202                                    | It is kept, and will be done if nothing goes wrong              |
| status 403, 404, 409 or 503                   | It was **not** done. The header `reason` says why, if the other side tells |
| status 500                                    | It began and failed. How much was done, only the other side knows |
| another status from 400                       | The program that took it says no                               |
| no answer                                     | **Nobody knows**. It may have been done                        |

The last one happens if the power goes out in the middle, or a command takes too long and is ended. cellsh never
turns it into a yes or a no.

To send a command again without doing it twice, give it a number:

    wget … --header 'idempotency-key: 7f3a' cell://pump/setpoint

If the pump has seen the number before, it does nothing and gives the same answer as the first time. This also works after a
restart. If it does not know how the first one went, it says so again. The last 50 numbers of each cell are remembered.
The same number with other content is refused with 409.

## Rules for cells

An `allow` for another cell is like every other `allow`, with `cell://NAME/BOX` as the address. With
`site pump cell://pump` in `common.rules` you can write `allow GET pump /temperature`. Its `reply` says what may come
back. Without a `reply` the program only gets the status.

An `accept` begins with the methods, then the cell, then the box:

    accept METHODS CELL /BOX

| Line below               | Meaning                                                                       |
|--------------------------|-------------------------------------------------------------------------------|
| `at most 5 per minute`   | also counts each record of a stream                                           |
| `body`                   | what the content may be, as in an `allow`                                     |
| `reply`                  | what the answer may be, written in the same way. Without it, it has no content |
| `run LINE`               | start this command. Only in `common.rules`                                    |
| `with wget and ping`     | programs which that command may use to ask others                              |
| `answer within 20 seconds` | how long it may take. 30 seconds if nothing is said, and at most an hour     |
| `keep 20`, `keep latest` | let it wait, instead of now or never                                           |
| `valid for 2 hours`      | how long it counts, at most 30 days                                           |

`cellsh rules check` says in plain words what others may do, below **others may**.

A `never` is for both directions. In the pump, `never PUT cell://agent/setpoint` also refuses each `accept` that lets
`agent` set the setpoint. It is about what is asked, and not about answers.

### What another cell starts has fewer rights

When you type a command in the cell `pump`, `wget` has all that `wget.rules` allows. When the cell `agent` starts one there, it
could use the pump to reach something that is closed to itself. So such a command can send nothing at all, unless the
rule names the program:

      run /check.sh
      with wget

It cannot plan jobs with `cron` or start services.

Cells must not set each other to work for ever. So at most three cells can lead to each other, and a request that
comes back to a cell that it has passed is stopped. That is only so if something further could come of it there.
A value that is read, or a `run` without `with`, can send nothing, and is always fine.

## Is it there?

    ping pump

needs `allow GET cell://pump/` in `ping.rules`. Each member of the network gets an answer to this, but learns no more
than that the cell is there.

## Seeing what happened

`cellsh log` shows both what a cell asked and what others asked of it:

    $ cellsh log pump
    2026-12-26T13:32:27Z arrived cell agent  PUT /setpoint
        body: 21
        200, 11 bytes
    2026-12-26T13:32:28Z stopped cell agent  PUT /setpoint
        body: 30
        body is 30, but may be number 15 to 25 (common.rules, line 1)

The cell that asked is told that it is not allowed, and not why.

## Who is in it

    cellsh network list                  # all networks, their cells and IDs
    cellsh network add hall-1 Lab_2 lab  # with another name than the cell has
    cellsh network remove hall-1 pump    # out, at once
    cellsh network purpose hall-1 pump "Heats hall 1"
    cellsh network renew hall-1          # the list counts for 30 days more

Names in a network have small letters, digits and `-`. A cell can be in one network.

The list of members is signed, and **it stops counting after 30 days**. Renew it before that, or make the network with another number of
days, as in `cellsh network new hall-1 365`. The limit is there so that an old list, with a cell that has been
taken out, cannot be used for ever.

## The service

A process in the background answers for the cells. It starts by itself when a cell needs it. After the computer has
started, nobody can ask your cells anything until then. To have it there from the beginning:

    cellsh network start       # now
    cellsh network service     # a file for systemd, or for launchd on macOS
    cellsh network stop

## A program that others can talk to

`mailbox` is enough for scripts. A program in Rust uses `cellsh_cell::mailbox`:

```rust
mailbox::set("temperature", r#"{"celsius":21.4}"#)?;

let request = mailbox::take("setpoint")?;
println!("{} wants {}", request.from, request.body);
request.answer(200, r#"{"ok":true}"#)?;
```

If a program ends without an answer, the sender is told that nobody knows. Something that was kept with `keep 20` is given out again, and then
`request.again` is true.

[`sdk/heatpump`](../sdk/heatpump) is a whole program: a simulated heat pump that tells its temperature twice a second and
takes a new setpoint in between. To ask another cell, a program uses `cellsh_cell::http` with a `cell://` address.

## How it is protected

- **Each cell has keys of its own**, and its ID is the SHA3-256 hash of the public one. There are no certificates and no
  central server. The keys are outside of the cell, so no program can read them.
- **The person who made the network signs the list** of names, IDs and keys, with ECDSA (secp256k1). Everyone checks it for each
  connection.
- **Each connection is encrypted with [Noise](https://noiseprotocol.org)**, `Noise_IK_25519_AESGCM_SHA256`. The two cells prove to each other who
  they are and agree on new AES-256 keys. A stream gets new keys every hour. Somebody who records a connection and later
  steals the keys of a cell can see which cell asked, but not what was said.
- **Nothing is trusted because of where it comes from.** A cell in the network that somebody has taken over can only do what the rules of
  the others accept from that cell.

This is not safe against quantum computers. The kind of keys is written in the list, so that another kind can be added without
changing the rest.

What it does not protect against: whoever can use your account can read the keys and change the list. And
**text from another cell is data**. If an agent reads it, somebody may try to talk the agent into something. The rules limit what
comes out of that, and `text up to 100` or a list of words limits what goes in.

## Limits

| Limit                                          | Value              |
|------------------------------------------------|--------------------|
| Content of a request between cells              | 60 000 bytes, with some for the names around it |
| A value or an answer from a program             | 30 000 bytes       |
| Things that a box can keep                      | what `keep` says   |
| Connections to a cell at the same time          | 200                |
| Cells that can lead to each other               | 3                  |

Larger things do not belong in a message. Send where they are instead.

## Not built yet

- cells on several computers
- a way to reach a cell that is behind a firewall
- a cell in several networks
- one rule for all cells of a network, instead of one for each
- finding a cell by what it can do, instead of by its name
- keys that are safe against quantum computers
