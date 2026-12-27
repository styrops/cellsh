# Why cellsh

## The problem

AI agents work well with a shell. They know Bash, and with a few small programs they can
solve tasks that nobody prepared for. But a shell gives them all that your account has: your
files, your passwords, your network. With equipment on that network, a mistake is more than a
lost file. It can stop a production line, or break a machine.

The usual ways to limit an agent have gaps:

- **Asking a person before each command.** After the tenth question, people say yes without
  reading.
- **Looking at the command.** The same thing can be written in a thousand ways. A command
  that looks harmless can call a script that is not.
- **Closing the network.** A firewall can allow a machine or stop it. It does not see that
  60 percent speed is fine and 95 is not.
- **Asking the agent to be careful.** An instruction is not a limit. A text that the agent
  reads can also try to change its mind.

## The idea

**Let the agent do what it likes inside, and look at what goes out.**

Inside a cell, an agent can write files, make mistakes and start over. Nothing there can harm
the world. What matters is what leaves the cell, and there is only one way out. cellsh looks
at each request there, with its whole content, and only sends what a rule allows.

- **The rules look at the effect, not at the command.** It does not matter how clever the
  script was. What is sent is what counts.
- **What no rule mentions is stopped**, also an extra field in a request that is otherwise
  right.
- **People can read the rules.** `percent number 0 to 80` needs no programmer.
- **Promises are checked.** You can write that no rule may ever allow more than 80 percent.
  cellsh then checks all rules against it before they count, and shows a request that would
  break it.
- **Passwords stay outside.** cellsh adds a login to the request on the way out. The agent
  can use it, but not see it.
- **It can be followed afterwards.** Every command, every change and every request is
  written down where the agent cannot change it.

## Who it is for

- **Those who let AI agents work with real systems**, in industry, buildings, laboratories or
  IT operations, and want to decide what they may do.
- **Those who work there themselves**, and want the same limits and the same log.
- **Researchers** who study how agents can act safely, and need something to build on.

## How it differs

**An ordinary shell** runs programs with all your rights. cellsh gives them none, apart from
the files in the cell.

**Docker** packs Linux programs and separates them from the machine with functions of the Linux
kernel. It is made to run almost anything, and does that well. cellsh is narrower:

- Programs are WebAssembly, and can only call the few functions that cellsh offers. They
  cannot call the kernel themselves.
- Docker can close the network. It does not know what a request means.
- A cell starts in a moment and needs no image, service or administrator.
- Docker runs nearly every Linux program. cellsh runs only programs that were built for it,
  and there are few of them today.

They also work together: cellsh can run in a container, with one more wall around it.

**A proxy or an API gateway** also looks at requests. It sees which computer sent them, not
which program and command. The membrane does, and a program in a cell has no other way out.

## What it is not

- **Not a safety system.** It does not replace an emergency stop, limits in the equipment or
  certified safety functions. Those must work without cellsh.
- **Not a judge of good ideas.** A request within the rules is sent, also when it is foolish.
  The rules set the limits, and people write the rules.
- **Not a full Linux.** There is no `git` or `apt`, and `python` has only its standard library.
- **Not finished**, and not reviewed by others. The [requirements](REQUIREMENTS.md) show what is
  built and what is missing.
