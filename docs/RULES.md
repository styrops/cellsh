# Writing rules

A rule says which requests a program may send out of a cell. This page explains the language with
one example that grows: a conveyor belt that is controlled over HTTP. If you have not made a cell
yet, begin with [Getting started](GETTING_STARTED.md). Every detail is in
[The membrane](MEMBRANE.md).

## The four things to know

1. **Nothing may leave until a rule says so.** Rules only allow. There is no order to think of: a
   request is sent if *one* rule allows *all* of it.
2. **A rule describes a request**, not a command. It does not matter how the script looks.
3. **Each program has its own rules**, in a file with its name. `wget.rules` is for `wget`.
4. **`common.rules` is for all of them.** There you give names to things, and write down what
   must never happen.

The files are in `~/.local/share/cellsh/cells/NAME/rules`. They are ordinary text. Nothing in the
cell can see them.

## The smallest rule

`wget.rules`:

    allow GET https://example.com/*

Read it as: *wget may get any page from example.com*. It has three parts:

| Part                   | Meaning                                                              |
|------------------------|----------------------------------------------------------------------|
| `allow`                | this may be sent                                                     |
| `GET`                  | the method. `GET` reads. `PUT`, `POST` and `DELETE` usually change something |
| `https://example.com/*`| the address. `*` at the end is everything below it                    |

You can write several methods with `or`, as in `GET or HEAD`.

After each change:

    cellsh rules check work      # what is wrong, or what the rules mean
    cellsh rules apply work      # let them count, also for sessions that are running

`check` repeats the rules in its own words. Read that. It is the best way to see that you wrote
what you meant.

## Lines that belong together

Details go on the lines below, further in. Here a limit belongs to the rule above it:

    allow GET https://example.com/*
      at most 100 per hour

It can be per second, minute, hour or day. All sessions in the cell count together.

`#` begins a comment. Use spaces, not tabs.

## Names for machines

Give the address a name in `common.rules`, so that you write it once:

    site conveyor http://10.0.0.5
      local

`local` says that it is on a private network. Without that word cellsh refuses such addresses, so
that a program cannot look around in your network by mistake.

Now `wget.rules` can say:

    allow GET conveyor /status

There is a space between the name and the path. This allows exactly `/status`, not `/status/all`.

## What is in the body

Most machines get their orders as JSON:

    PUT /speed
    {"percent": 60}

The rule lists each field, and which values it may have:

    allow PUT conveyor /speed
      body
        percent number 0 to 80

**The list is complete.** The field must be there, it must be a number from 0 to 80, and there
may be no other field:

| Body                               | Result                                             |
|------------------------------------|----------------------------------------------------|
| `{"percent": 60}`                  | sent                                               |
| `{"percent": 95}`                  | stopped, too high                                  |
| `{"percent": "60"}`                | stopped, that is a text and not a number           |
| `{"percent": 60, "force": true}`   | stopped, no rule mentions `force`                  |
| `{"percent": 60, "percent": 95}`   | stopped, the same field twice                      |
| `{}`                               | stopped, `percent` is missing                      |

If a field does not have to be there, say `optional`:

    allow PUT conveyor /speed
      body
        percent number 0 to 80
        mode optional "auto" or "manual"
        note optional text up to 200

## Kinds of values

| Write                           | Allows                                                    |
|---------------------------------|-----------------------------------------------------------|
| `number 0 to 80`                | a number, with 0 and 80                                   |
| `number above 0 and at most 80` | the same, but not 0. Also `below` and `at least`          |
| `whole number 1 to 5`           | 1, 2, 3, 4 or 5                                           |
| `"auto" or "manual"`            | one of these texts                                        |
| `text up to 200`                | any text of at most 200 characters                        |
| `text like [A-Z]{2}-[0-9]{4}`   | a text with this pattern, such as `AB-1234`               |
| `yes-or-no`                     | `true` or `false`. `yes` is only `true`, `no` is only `false` |
| `list up to 10 of number`       | a list of at most ten numbers                             |
| `anything`                      | anything at all                                           |

A pattern is a regular expression, and it is always about the whole text.

If you use the same kind in several rules, give it a name in `common.rules`:

    type percent number 0 to 80

and use the name:

    allow PUT conveyor /speed
      body
        percent percent

The first word is the field, and the second the kind.

## Groups and lists

A field can have fields of its own. They go further in. For this body

    {"item": "bolt", "place": {"hall": 3, "shelf": "B12"},
     "parts": [{"id": "x1", "count": 2}]}

the rule is

    allow POST conveyor /orders
      body
        item text up to 40
        place
          hall whole number 1 to 9
          shelf text like [A-F][0-9]{1,2}
        parts list up to 20
          id text up to 10
          count whole number 1 to 100

## Parts of the address

A name in `{ }` is one part of the path. Say below what it may be:

    allow GET conveyor /orders/{id}
      id whole number 1 to 99999

This allows `/orders/17`, but not `/orders/all` or `/orders/17/delete`.

What comes after `?` in an address goes below `query`:

    allow GET conveyor /log
      query
        day text like [0-9]{4}-[0-9]{2}-[0-9]{2}
        lines optional whole number 1 to 500

This allows `/log?day=2026-12-25&lines=20`.

Headers that a program sets itself go below `header` in the same way:

    allow GET conveyor /status
      header
        x-unit "metric"

## Invariants: what must never happen

An **invariant** is something that must always be true, whatever anybody does. For the conveyor
belt it is: *the speed is never set above 80 percent*. You write it with `never`, in
`common.rules`:

    never PUT conveyor /speed
      body
        percent above 80

**What is it good for?** What no rule allows is stopped anyway, so a `never` stops nothing new as
long as all rules are right. It is there for when they are not. A cell can have many rules, for many
programs, written by several people or suggested by a package. You do not have to read them all to know
that the belt never runs too fast. You only have to read the invariant.

### When you change the rules

`cellsh rules check` and `apply` compare every rule for every program with every invariant. The
question is always the same: *is there a request that the rule allows and the invariant forbids?*

![A rule for 0 to 100 overlaps with the invariant above 80, and a rule for 0 to 80 does not](images/invariant.svg)

Say that somebody wrote `percent number 0 to 100`. Then there is such a request, and cellsh shows
one:

    wget.rules, line 1: this rule breaks a promise (common.rules, line 4)
      example: PUT http://10.0.0.5/speed  {"percent":81}

None of the new rules count until this is right. The ones from before still do.

cellsh does not try some numbers and hope for the best. It compares the ranges themselves, and
patterns for texts in the same way, so also a case that nobody thought of is found. If a rule is
too complicated to compare, it is refused.

### When a request is sent

Each request is compared with the invariants once more, just before it leaves. This is a second
lock, in case the first comparison has a fault.

### How to write one

An `allow` and a `never` read in different ways:

- An `allow` must mention **everything** in the request.
- A `never` is about each request that has **what it mentions**, whatever else is in it.

So write a `never` as short as you can. With the one above, these rules are all refused:

| In a rule for `PUT conveyor /speed`        | Why                                                  |
|--------------------------------------------|------------------------------------------------------|
| `percent number 0 to 100`                  | 81 is allowed                                        |
| `percent text up to 3`                     | a machine may read the text `"95"` as a number       |
| `percent anything`                         | that can be 95                                       |

The first line can also be about more. This one forbids every request below `/admin`:

    never any conveyor /admin/*

`any` is every method, and only a `never` can use it.

### What an invariant cannot promise

- **It is about one request at a time.** "Valve A and valve B are never open together" cannot be
  written, since each of the two requests is fine by itself. Nor can "only when the vibration is
  low".
- **It is about what is sent, not what happens.** cellsh knows that 95 was never sent. It does not
  know how fast the belt runs. Somebody may turn a knob, or the machine may have a fault.
- **It is only as right as you write it.** If the machine also takes its speed at `/config`, the
  invariant must say so too.
- **It is not a proof of cellsh itself.** The comparison is tested against the decisions of the
  membrane, with thousands of random rules, but nobody outside the project has reviewed it.

## Logins

Do not write a password in a rule. Store it once:

    cellsh login add belt http://10.0.0.5 --token

and name it below the site, in `common.rules`:

    site conveyor http://10.0.0.5
      local
      login belt

cellsh adds it on the way out. The program never sees it.

## All of it together

`common.rules`:

    site conveyor http://10.0.0.5
      local

    type percent number 0 to 80

    never PUT conveyor /speed          # the belt breaks
      body
        percent above 80

    never any conveyor /admin/*

`wget.rules`:

    allow GET conveyor /status

    allow PUT conveyor /speed
      at most 10 per minute
      body
        percent percent
        mode optional "auto" or "manual"

    allow GET conveyor /orders/{id}
      id whole number 1 to 99999

## When something is stopped

The program only learns that it is not allowed. You see the reason:

    $ cellsh log work --stopped
    2026-12-25T14:17:58Z stopped /bin/wget  PUT http://10.0.0.5/speed
        body: {"percent":95}
        body.percent is 95, but may be number 0 to 80 (wget.rules, line 3)

If the request was right, change the rule. The usual reasons are:

- **there are no rules for the program**: the file has the wrong name, or was not applied. If it only
  was not applied, the log says so
- **a field that the rule does not mention**: add it, with `optional` if it is not always there
- **a number that is sent as a text**, with quotes around it, or the other way around
- **a redirect**: the machine sent the program on to another address, which needs a rule too

## Rules for an agent and its model

An agent that runs in the cell, such as [`agent`](https://github.com/styrops/agent), asks its model through the membrane too. Its rules
are in a file with its name, `agent.rules`. This lets it ask one model on one machine, and nothing else:

    site model http://10.0.0.7:8000
      local

    allow POST model /v1/chat/completions
      body
        model "small-model"
        messages anything
        tools optional anything
        stream yes
        max_tokens whole number 1 to 8192

`messages anything` means that all the agent has read can be sent to that model. So the question
is not what it may say, but whether you trust who runs the model.

## Rules between cells

Cells in a [network](NETWORKS.md) can ask each other for things. The one that asks has an `allow`, with
the name of the other cell in the address:

    allow PUT cell://pump/setpoint
      body
        celsius number 15 to 25
      reply
        ok yes

The one that answers has an `accept`, which says who may ask for what, and what happens then:

    accept PUT agent /setpoint
      body
        celsius number 15 to 25
      reply
        ok yes
      run /setpoint.sh "$1"

`reply` is about the answer, and reads like `body`. [Networks](NETWORKS.md#rules-for-cells) has the rest.

## Good habits

- **Allow what is needed**, not what might be. Begin with nothing, run the task, look in the log
  and add what was stopped, if you agree.
- **Write the `never` first.** What must not happen is easier to know than all that may.
- **Be careful with `*`, `anything` and long texts.** They allow more than one thinks. A free text
  can carry information out, also in a `GET`.
- **Put a limit on what changes something.** `at most 10 per minute` stops a script that runs wild.
- **Limits in the equipment come first.** Rules can be wrong. They do not replace an emergency
  stop.

## What rules cannot say yet

A rule cannot depend on a measured value, such as the vibration of the belt, or on what was sent
before, apart from how many times. Measured values are planned.
