# Installing cellsh

The easiest way is [`dists`](https://github.com/styrops/dists). It builds one file with cellsh and all
programs, also `agent`, `python` and `kubectl`:

    git clone --recurse-submodules https://github.com/styrops/dists
    cd dists
    make install

The rest of this page is for those who only want cellsh, or want to change it.

cellsh is built from its source. That takes a few minutes, and 1.5 GB of disk.

## What you need

- Linux or macOS
- Rust 1.98 or later, from [rustup.rs](https://rustup.rs). The Rust of a Linux distribution is often
  too old, and cannot always build WebAssembly. That of Homebrew cannot either
- `git`, `curl`, `make`, `patch` and a C compiler. On Debian and Ubuntu:

      sudo apt install build-essential git curl

  On macOS:

      xcode-select --install

The build loads libraries and the source of ripgrep, so it needs the internet. cellsh itself does not.

## Build

    git clone https://github.com/styrops/cellsh
    cd cellsh
    rustup target add wasm32-wasip1
    make build

## Put it on your path

`cellsh` needs the folder it was built in, so make a link and do not copy it:

    mkdir -p ~/.local/bin
    ln -s "$PWD/bin/cellsh" ~/.local/bin/cellsh

If `cellsh` is not found now, `~/.local/bin` is not on your path. In Bash, add this to `~/.bashrc`
and open a new terminal:

    export PATH="$HOME/.local/bin:$PATH"

In zsh, which is the usual shell of a Mac, the same line belongs in `~/.zshrc`. In fish, run
`fish_add_path ~/.local/bin` once.

## See that it works

    cellsh new work                    # makes a cell
    cellsh work -c 'echo hello; ls /'  # runs a command in it
    cellsh work                        # goes there. exit ends it

Then go on with [Getting started](GETTING_STARTED.md).

## Update

In the folder `cellsh`:

    git pull
    make build
    cellsh upgrade work

The last line gives a cell the new programs. Do it for each cell. Sessions that are running go on
with the old cellsh until they end.

## Begin again

    cellsh clean

This deletes all cells with their files, memory and history, all networks and all logins. It shows what there is
and asks first, since nobody can get it back. cellsh itself, the key in `~/.config/cellsh`, and folders with a
`cells.yaml` stay.

## Remove

    rm ~/.local/bin/cellsh

and delete the folder with the source. Your own things are in two other folders:

| Folder                  | What is in it                                               |
|-------------------------|-------------------------------------------------------------|
| `~/.local/share/cellsh` | all cells with their files and history, and your logins     |
| `~/.config/cellsh`      | the key that signs your packages, if you made any           |

Nobody can get these back if you delete them.

## When something is wrong

| What it says                                   | What to do                                              |
|------------------------------------------------|---------------------------------------------------------|
| `can't find crate for std`, `wasm32-wasip1`    | `rustup target add wasm32-wasip1`. If it stays, `which cargo` should be in `~/.cargo/bin` |
| `requires rustc 1.98` or the like              | `rustup update`                                         |
| `linker cc not found`                          | install a C compiler, see above                         |
| `No route to host` in `cellsh log` on a Mac, although `curl` reaches it | allow your terminal in System Settings > Privacy & Security > Local Network, and open it again. In tmux it may be refused without a question: use a window without tmux, and start the cells again there |
| `No such file or directory` for a program      | the folder with the source was moved. Make the link again |
