# cellsh-tui

For programs with a screen of their own, in a cell or outside. The same code works in both.

    let mut terminal = Terminal::open()?;
    let mut screen = Screen::below(std::io::stdout());

- `Terminal` gives keys, pasted text and the size.
- `Screen::below` draws some lines at the bottom, and prints others above them, where one can
  scroll, search and copy as usual. `Screen::whole` takes the whole screen.
- Drawing is done in a buffer of [ratatui](https://ratatui.rs), so its widgets work here.
- `Input` is a field to type in, with several lines and a history.
- `markdown`, `diff` and `wrap` make lines of text.

To wait for keys and for something else at once, use `wait` of [cellsh-cell](../cell).

Text can come from anybody, so control characters in it never reach the terminal.

`examples/notes.rs` is a small program. For a cell:

    cargo build --release --example notes --target wasm32-wasip1
