//! The keyboard and the size of the screen. In a cell they come from cellsh.

use std::io::{self, Write};
use std::time::Duration;

use crate::keys::{Event, Keys};

/// How long the rest of a key may take that is sent as several characters.
const REST_OF_KEY: Duration = Duration::from_millis(25);

/// Tells pasted text from typed text.
const START: &[u8] = b"\x1b[?2004h";
const END: &[u8] = b"\x1b[?2004l";

/// The terminal, which gives each key at once until this is dropped.
pub struct Terminal {
    system: system::System,
    keys: Keys,
    size: (u16, u16),
}

impl Terminal {
    /// Fails if there is no terminal.
    pub fn open() -> io::Result<Self> {
        let system = system::System::open()?;
        let mut output = io::stdout();
        output.write_all(START)?;
        output.flush()?;
        let size = system.size();
        Ok(Terminal { system, keys: Keys::default(), size })
    }

    /// Columns and rows.
    pub fn size(&self) -> (u16, u16) {
        self.system.size()
    }

    /// Waits for what happens next. `None` if nothing did in that time.
    pub fn event(&mut self, longest: Duration) -> io::Result<Option<Event>> {
        if let Some(event) = self.keys.event() {
            return Ok(Some(event));
        }
        let longest = if self.keys.is_waiting() { REST_OF_KEY } else { longest };
        let is_there = self.system.wait(longest)?;
        let size = self.system.size();
        if size != self.size {
            self.size = size;
            return Ok(Some(Event::Size(size.0, size.1)));
        }
        if !is_there {
            self.keys.is_over();
            return Ok(self.keys.event());
        }
        let mut bytes = [0; 4096];
        match self.system.read(&mut bytes)? {
            0 => Ok(Some(Event::End)),
            length => {
                self.keys.add(&bytes[..length]);
                Ok(self.keys.event())
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let mut output = io::stdout();
        // If this fails, nobody is there to see it.
        let _ = output.write_all(END).and_then(|()| output.flush());
        self.system.close();
    }
}

fn none() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "there is no terminal here")
}

#[cfg(target_arch = "wasm32")]
mod system {
    use std::io::{self, Read};
    use std::time::Duration;

    #[link(wasm_import_module = "cellsh")]
    unsafe extern "C" {
        fn terminal_size(at: *mut u16) -> i32;
        fn terminal_raw(on: u32) -> i32;
    }

    pub struct System;

    impl System {
        pub fn open() -> io::Result<Self> {
            // SAFETY: the function touches no memory.
            if unsafe { terminal_raw(1) } == 0 { Ok(System) } else { Err(super::none()) }
        }

        pub fn size(&self) -> (u16, u16) {
            let mut size = [80, 24];
            // SAFETY: the function writes two numbers, for which there is room.
            unsafe { terminal_size(size.as_mut_ptr()) };
            (size[0], size[1])
        }

        pub fn wait(&self, longest: Duration) -> io::Result<bool> {
            Ok(cellsh_cell::wait(None, longest).key)
        }

        pub fn read(&self, bytes: &mut [u8]) -> io::Result<usize> {
            io::stdin().read(bytes)
        }

        pub fn close(&mut self) {
            // SAFETY: the function touches no memory.
            unsafe { terminal_raw(0) };
        }
    }
}

#[cfg(unix)]
mod system {
    use std::io;
    use std::time::Duration;

    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::stdio::{stdin, stdout};
    use rustix::termios::{OptionalActions, Termios, isatty, tcgetattr, tcgetwinsize, tcsetattr};

    pub struct System {
        before: Termios,
    }

    impl System {
        pub fn open() -> io::Result<Self> {
            if !isatty(stdin()) || !isatty(stdout()) {
                return Err(super::none());
            }
            let before = tcgetattr(stdin())?;
            let mut raw = before.clone();
            raw.make_raw();
            tcsetattr(stdin(), OptionalActions::Drain, &raw)?;
            Ok(System { before })
        }

        pub fn size(&self) -> (u16, u16) {
            match tcgetwinsize(stdout()) {
                Ok(size) if size.ws_col > 0 && size.ws_row > 0 => (size.ws_col, size.ws_row),
                _ => (80, 24),
            }
        }

        pub fn wait(&self, longest: Duration) -> io::Result<bool> {
            let mut keyboard = [PollFd::from_borrowed_fd(stdin(), PollFlags::IN)];
            let longest = Timespec::try_from(longest).map_err(io::Error::other)?;
            match poll(&mut keyboard, Some(&longest)) {
                Ok(ready) => Ok(ready > 0),
                // Such as when the size of the window changes.
                Err(rustix::io::Errno::INTR) => Ok(false),
                Err(error) => Err(error.into()),
            }
        }

        /// Past the buffer of the standard library, which `wait` cannot see
        /// into.
        pub fn read(&self, bytes: &mut [u8]) -> io::Result<usize> {
            Ok(rustix::io::read(stdin(), bytes)?)
        }

        pub fn close(&mut self) {
            // The terminal may be gone.
            let _ = tcsetattr(stdin(), OptionalActions::Drain, &self.before);
        }
    }
}

#[cfg(not(any(unix, target_arch = "wasm32")))]
mod system {
    use std::io;
    use std::time::Duration;

    pub enum System {}

    impl System {
        pub fn open() -> io::Result<Self> {
            Err(super::none())
        }

        pub fn size(&self) -> (u16, u16) {
            match *self {}
        }

        pub fn wait(&self, _: Duration) -> io::Result<bool> {
            match *self {}
        }

        pub fn read(&self, _: &mut [u8]) -> io::Result<usize> {
            match *self {}
        }

        pub fn close(&mut self) {
            match *self {}
        }
    }
}
