# cellsh-cell

What a program can do in a cell besides reading and writing files.

    let mut command = cellsh_cell::command::run("ls / | head -n 3")?;
    std::io::copy(&mut command, &mut std::io::stdout())?;
    let status = command.status();

- `command::run` runs a command line in a session of its own. `command::jobs` plans one for later.
- `http::send` sends a request, if the rules for the program allow it.
- `wait` waits for a key, and for something new from one of these, so a program can show what
  comes while a person types. There are no threads in a cell.

Outside of a cell all of them fail, so the rest of a program can be tested there.

[cellsh-tui](../tui) is for programs with a screen.
