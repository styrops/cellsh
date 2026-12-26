# The membrane

Status: built 2026-12-25, apart from what is under *Not built yet*.

The membrane decides what may leave a cell, and what [other cells](NETWORKS.md) may ask of it. It is the only way
out: a program has no network, only a function that asks cellsh to send a request. The rules look at that
request, with its body, and not at the command that was typed. A script can hide what a
command does, but not what is sent.

## Principles

1. **Only what a rule allows is sent.** There is no `deny`, and the order of the rules does
   not matter: a request is allowed if one rule allows all of it.
2. **A rule is for one program.** The program is its place in the cell and who made it. A
   copy in another folder, or a program with the same name by somebody else, has no rules.
3. **Nothing about the rules is seen from inside.** A program is told "not allowed" and no
   more. The reason is in a log outside the cell.
4. **In doubt, no.** What could mean two things is refused before any rule is read. If the
   rules, the counts or the log cannot be read or written, nothing is sent.
5. **What is sent is what was checked.** cellsh reads the request and writes a new one from
   what it understood.

## Files

A person writes them in `rules` in the folder of the cell, outside of what the cell sees:

    rules/common.rules     what all commands share: sites, types, promises
    rules/wget.rules       what wget may send

`cellsh rules check NAME` tells what is wrong, or what each command may do in plain words.
`cellsh rules apply NAME` does the same and makes the rules count, also for a session that is
running. If something is wrong the rules from before stay.

## Example

`common.rules`:

    site conveyor http://10.0.0.5
    type percent number 0 to 80

    never PUT conveyor /speed          # the belt breaks
      body
        percent above 80

`conveyor.rules`:

    allow GET conveyor /status

    allow PUT conveyor /speed
      at most 10 per minute
      body
        percent percent
        mode optional "auto" or "manual"

    allow POST conveyor /orders/{id}
      id text like [A-Z]{2}-[0-9]{6}
      body
        comment optional text up to 200
        lines list up to 20
          item text up to 40
          count whole number 1 to 100

## The language

Lines further in belong to the line above them. Only spaces are used for that. `#` after a
space begins a comment. A name with unusual characters goes in quotes. **A line that is not
understood is an error**, and then none of the rules are used.

At the start of a line:

    site NAME ADDRESS          a name for the start of an address
      local                    it may be on a private network
    type NAME VALUE            a name for a kind of value
    allow METHODS TARGET       only in the file of a command
    never METHODS TARGET       only in common.rules
    accept METHODS CELL /BOX   what another cell may ask, see below

`METHODS` is one or more with `or` between, as in `GET or HEAD`. A `never` can have `any`.
`TARGET` is a site and a path, or a whole address. `https://*.example.com` is every host below
`example.com`, but not that host itself. In a path, `{name}` is one part, and `*` at the end is
one or more parts of any kind. A site or type in the file of a command is only for that file.

Below an `allow` or a `never`:

    at most N per second       also minute, hour or day. Only for allow
    NAME VALUE                 what {NAME} in the path may be. An allow must say it
    query                      what may come after ?, a line for each
    query anything
    header                     headers, a line for each
    body                       the fields of a JSON body, a line for each
    body VALUE                 a JSON body that is not a group of fields
    body form                  the fields of a form, a line for each
    body plain VALUE           a body of plain text
    reply                      what another cell may answer, as in body. Only for cell://

Each field is `NAME VALUE` or `NAME optional VALUE`. A field without a value has fields of
its own in the lines below.

    number                     any number
    number 0 to 80             both ends belong to it
    number above 0 and at most 80
                               also: below, at least. The word number can be left out here
    whole number 1 to 5
    "auto" or "manual"         one of these texts
    text up to 200             at most so many characters
    text up to 9 like [a-z]+   and all of it is like the pattern
    yes-or-no                  true or false. Also only yes, or only no
    list up to 10 of VALUE     only in JSON. Without `of`, fields follow in the lines below
    anything
    percent                    the name of a type

A pattern is a regular expression that always covers the whole text. It goes on to the end of
its line. It has no `^` and `$`, no looking ahead or back, no flags and no `\d`, `\w` or `\s`,
which mean more than most people think.

## Other cells

`TARGET` can also be `cell://NAME/BOX`, for another cell in the [network](NETWORKS.md). A box is one name. The content is JSON,
and the only query is `?follow`, for a stream. The headers `accept`, `content-type` and `idempotency-key` need no rule.

An `accept` says what another cell may ask of this one. `CELL` is its name, with or without `cell://`. It has the
same lines for the body and `at most`, and also:

    reply                      what the answer may be, as in body. Without it, there is no content
    run LINE                   start a command. Only in common.rules, where it or keep has to be there
    with PROGRAM and PROGRAM   which programs may send something further from that command
    answer within TIME         30 seconds if nothing is said, and at most an hour
    keep N, keep latest        let it wait
    valid for TIME             how long it counts, at most 30 days. `keep N` needs it

In the file of a program, that program tells the value (`GET`) or takes what comes. A `TIME` is a number with seconds, minutes,
hours or days. If several rules are about the same box, only the cell, the methods, the content and `at most` can differ.

What comes in is checked by the cell that gets it, with its own rules, whatever the other one has checked. Answers
are checked by the cell that gives them and by the one that gets them. What does not fit becomes `null`, and the
log says why. A `never` with `cell://NAME/BOX` is about requests in both directions.

## What an allow means

A request is allowed if **everything in it** is in the rule: the method, the address, every
part of the query, every header, and every field in the body at every depth. What is not in
the rule may not be there, and what is not `optional` must be there.

- A number in JSON is not the same as a text. In an address or a form, everything is text.
- The header `accept` is always allowed, up to 200 characters. A rule can say otherwise.
- The type of a body follows from the rule. For JSON of another type, such as
  `application/merge-patch+json`, the rule has `content-type "…"` below `header`.
- Uses are counted for each rule before the request is sent. The time is a window that moves,
  the counts outlive a session, and changing the clock gives no more.

## What a never means

A `never` is a promise about all commands. It is about each request that has **all it lists**,
whatever else is in it. If a value is of another kind than the promise speaks of, the request
breaks it: a device may read the text `"95"` as a number.

A promise does two things:

1. **Rules that could break it are refused.** `cellsh rules check` shows an example:

       conveyor.rules, line 3: this rule breaks a promise (common.rules, line 4)
         example: PUT http://10.0.0.5/speed  {"percent":81}

2. It is checked again for each request, in case the first check has a fault.

A type with optional fields should not be used in a `never`: there, it is only about requests
that have all of the fields.

## How the check works

No solver is needed. An `allow` says for each part of a request which values it may have, and
a `never` does the same. There is a request that is allowed and breaks the promise exactly if
the two have a value in common in every part. For numbers that is where two ranges overlap, for
a few texts each can be tried, and for patterns both become automata that are walked together.
If the search is too large the rule is refused, with the advice to make it simpler. So the
error is always on the safe side.

An example is only shown after the ordinary decision has agreed that it is allowed and breaks
the promise.

What is proved is that no single request breaks a promise. It is not proved that the code is
right, nor anything about several requests after each other. That a `PUT` is safe because of
what was sent before it is a question for later research.

The check and the decision are written apart from each other and are compared in the tests, with
40 000 pairs of random rules and up to 200 random requests for each. Faults put in on purpose
are found that way. Z3 was planned for this, but is not used yet.

## A request has one form

Refused before any rule is read:

- a field, a name in a query or form, or a header that is there twice
- JSON that is not strictly right, is nested more than 32 deep, or has a number with more than
  15 digits
- paths with `..`, `//`, `\`, or a `%` that is left when it has been decoded
- addresses with a login, a part after `#`, or a number such as `0x7f000001` as host
- bodies that are not JSON, a form or plain text in UTF-8, or larger than 4 MiB
- a body with `GET` or `HEAD`, and the methods `CONNECT` and `TRACE`
- headers about how a request is sent, such as `Host`, `Content-Length` and
  `Transfer-Encoding`

The value of a cookie or of `Authorization` is only sent if a rule lists that header.

## The network

- Redirects are not followed. The program gets the answer, asks for the new address, and that
  is a new request with a new decision.
- A name that leads to a private network, or to the machine itself, is refused unless the site
  is `local`. A rule with an IP address or `localhost` says so itself. The address that was
  looked up is the one that is used.
- Certificates are always checked, against the usual public ones.
- `Set-Cookie` is removed from answers. An answer has at most 64 MiB.
- Settings for a proxy on the machine are not used.
- 10 seconds to connect, 10 minutes to the start of the answer, and 10 without anything new. A
  language model may read for long before it answers. Ctrl-C ends the wait.

## The log

`cellsh log NAME` shows every request, and `--stopped` only those that were stopped. It is in
`membrane/log` in the folder of the cell, a file for each day with JSON on each line. A request
is written, and is on the disk, before it is sent. A second line tells how it ended. If that
is missing, for example after a crash, nobody knows whether the request arrived. Bodies up to
1000 bytes are in the log, and longer ones with their size and SHA-256.

Bodies, addresses and headers can hold secrets, so the log should be kept as such.

## For programs

Two functions in the module `cellsh`, which `sdk/cell` has for Rust:

    http_send(head, head_length, body, body_length, number_at) -> error
    http_head(number, at, size, length_at) -> error

The head is text. The first line is the method and the address, the others are headers. The
body of the answer is read from the number like a file, while it comes. `http_send` does
not wait. Its errors are 1 for stopped and 3 for a request that is not clear. `http_head` waits for
the answer and gives the status and the headers in the same form, or the error 2 if there is none.
An answer may take 10 minutes to begin. A program that does not want to wait so long can close the
number.

Three more are for [what other cells ask](NETWORKS.md), if an `accept` for the program allows it:

    box_tell(name, name_length, value, value_length) -> error
    box_take(name, name_length, number_at) -> error
    box_answer(number, status, body, body_length) -> error

`box_tell` says how something is now, in JSON. `box_take` waits for the next thing in a box and does not hold the program up:
`http_head` waits, and gives the name of the cell, with `again` in a second line if a program had it before without answering. The content
is read from the number. `box_answer` says how it went. To close the number without it means that nobody knows.

## Programs that run others

Rules are for a program and not for whoever started it. A program can run commands, so it can also
run another one that has rules, such as `wget`, and what that sends is judged by the rules for
`wget`. So the rules for all programs together are what a cell may do. If only one program should be
able to do something, and the others in the cell are not trusted, use two cells.

## Packages

A package can suggest rules for its own programs, in `rules/PROGRAM.rules`. `cellsh install`
shows what they allow and asks. Suggested rules never take the place of rules that are there.
When a package is removed its rules no longer count, but the file stays. If you install it again,
`cellsh install` tells you so, and `cellsh rules apply` lets them count again.

`cellsh rules add NAME PROGRAM` shows the suggested rules again later and asks, also for a program that comes with
cellsh. If they speak of a site that is not in `common.rules` yet, it says so.

## Examples of what is stopped

With the rules above, all of these are stopped:

    {"percent": 95}                          too high
    {"percent": 60, "percent": 95}           twice, and devices differ in which one counts
    {"percent": 60, "\u0070ercent": 95}      the same field, written in another way
    {"percent": "95"}                        a text
    {"percent": 60, "override": true}        a field that no rule mentions
    PUT /speed?percent=95                    a query that no rule mentions
    PUT /speed/../admin                      an unclear path
    a redirect to another host               a new request, which no rule allows
    /tmp/conveyor speed 60                   another program, with the same bytes

## What it does not do

- It does not know whether an allowed request is wise. `GET` with a free text in the path or
  the query can carry information out. `*` and `anything` should be used with care.
- What a program gets back is not checked, apart from what other cells answer. Text from outside can try to talk an AI into
  something, and the rules are what limits the result.
- It does not replace emergency stops or certified safety systems.

## Logins

    site shop https://api.example.com
      login shop

A login is a token, a user with a password, a header or a certificate. `cellsh login add` keeps it
outside of all cells, for one address. cellsh adds it after the decision, so rules and programs
never see it. The log has its name, not the secret. A program that sends the same header itself is
stopped. Secrets of six characters or more are replaced by `*` where an answer repeats them as
they are, which does not find them in another encoding.

## Not built yet

These words are read and checked, but `cellsh rules` refuses them until the rest is built.

    reading NAME VALUE         in common.rules: a value that cellsh fetches itself
      GET SITE PATH
      body.FIELD.FIELD
      at most N seconds old
    when READING < 7           below a rule: also <=, >, >= and =, with `and` between

If a reading is missing or too old, an `allow` with it does not apply and a `never` with it
does.
