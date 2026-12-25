//! A person at a terminal.
#![allow(dead_code, reason = "not every test uses all of it")]

use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// Long enough for a slow machine. Nothing waits this long if all is well.
const PATIENCE: Duration = Duration::from_secs(30);

pub struct Person {
    pub screen: vt100::Parser,
    /// All that came so far.
    pub received: Vec<u8>,
    output: Receiver<Vec<u8>>,
    keyboard: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    terminal: Box<dyn MasterPty + Send>,
}

impl Person {
    pub fn new(args: &[&str], environment: &[(&str, &str)]) -> Self {
        let size = PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 };
        let pair = native_pty_system().openpty(size).unwrap();
        let program = env!("CELLSH", "run the tests with `make test`");
        let mut command = CommandBuilder::new(program);
        command.args(args);
        command.env("TERM", "xterm-256color");
        command.env_remove("NO_COLOR");
        environment.iter().for_each(|(name, value)| command.env(name, value));
        if let Some((_, data)) = environment.iter().find(|(name, _)| *name == "XDG_DATA_HOME") {
            command.env("XDG_RUNTIME_DIR", data);
        }
        let child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let keyboard = pair.master.take_writer().unwrap();
        let (sender, output) = channel();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(length @ 1..) = reader.read(&mut buffer) {
                if sender.send(buffer[..length].to_vec()).is_err() {
                    break;
                }
            }
        });
        Person {
            screen: vt100::Parser::new(24.try_into().unwrap(), 80.try_into().unwrap(), 2000),
            received: Vec::new(),
            output,
            keyboard,
            child,
            terminal: pair.master,
        }
    }

    pub fn press(&mut self, keys: &str) {
        self.keyboard.write_all(keys.as_bytes()).unwrap();
        self.keyboard.flush().unwrap();
    }

    pub fn text(&self) -> String {
        self.screen.screen().contents()
    }

    /// Reads until the screen is as it should be.
    pub fn wait(&mut self, what: &str, is_there: impl Fn(&vt100::Screen) -> bool) {
        let end = Instant::now() + PATIENCE;
        while !is_there(self.screen.screen()) {
            match self.output.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(bytes) => {
                    self.screen.process(&bytes);
                    self.received.extend(bytes);
                }
                Err(_) => panic!("{what} is not on the screen:\n{}", self.text()),
            }
        }
    }

    pub fn see(&mut self, text: &str) {
        self.wait(text, |screen| screen.contents().contains(text));
    }

    /// Waits until the last line is a prompt with this typed after it.
    pub fn at_prompt(&mut self, typed: &str) {
        let wanted = format!("❯ {typed}");
        self.wait(&wanted, |screen| {
            screen
                .contents()
                .trim_end()
                .lines()
                .last()
                .is_some_and(|line| line.trim_end().ends_with(wanted.trim_end()))
        });
    }

    pub fn color_of(&self, text: &str) -> vt100::Color {
        let screen = self.screen.screen();
        for (row, line) in screen.rows(0, 80).enumerate().collect::<Vec<_>>().into_iter().rev() {
            if let Some(at) = line.find(text) {
                let col = line[..at].chars().count();
                return screen.cell(row as u16, col as u16).unwrap().fgcolor();
            }
        }
        panic!("{text} is not on the screen:\n{}", self.text());
    }

    /// The name of this terminal, such as `pts/3`.
    pub fn name(&self) -> String {
        let name = self.terminal.tty_name().unwrap();
        name.strip_prefix("/dev").unwrap().to_str().unwrap().to_string()
    }

    /// All lines, with those that went off the top.
    pub fn history(&self) -> Vec<String> {
        let mut screen = self.screen.screen().clone();
        let mut lines = Vec::new();
        for back in (1..=screen.scrollback_len()).rev() {
            screen.set_scrollback(back);
            lines.extend(screen.rows(0, 80).next());
        }
        screen.set_scrollback(0);
        lines.extend(screen.rows(0, 80));
        lines
    }

    /// Makes the window larger or smaller.
    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.terminal.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }).unwrap();
        self.screen.screen_mut().set_size(rows.try_into().unwrap(), cols.try_into().unwrap());
    }

    /// The window is closed. Not by dropping this, which would press Enter.
    pub fn is_cut_off(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }

    pub fn leaves(&mut self) -> u32 {
        self.child.wait().unwrap().exit_code()
    }
}
