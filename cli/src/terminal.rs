//! The terminal of the person who works in the cell.

use std::time::Duration;

/// How long a read waits before it looks whether it should stop.
pub const PATIENCE: Duration = Duration::from_millis(50);

#[cfg(unix)]
mod system {
    use std::cell::RefCell;
    use std::time::Duration;

    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::stdio::{stdin, stdout};
    use rustix::termios::{OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr};

    #[derive(Default)]
    pub struct Screen {
        /// How the terminal was before a program took all keys.
        usual: RefCell<Option<Termios>>,
    }

    impl Screen {
        /// Waits for a key. True if there is one to read.
        pub fn wait(&self, longest: Duration) -> bool {
            let mut keyboard = [PollFd::from_borrowed_fd(stdin(), PollFlags::IN)];
            // An interrupted wait only means that there is no key yet.
            Timespec::try_from(longest)
                .is_ok_and(|longest| poll(&mut keyboard, Some(&longest)).is_ok_and(|ready| ready > 0))
        }
    }

    impl cellsh_shell::Terminal for Screen {
        fn size(&self) -> (u16, u16) {
            match tcgetwinsize(stdout()) {
                Ok(size) if size.ws_col > 0 && size.ws_row > 0 => (size.ws_col, size.ws_row),
                _ => (80, 24),
            }
        }

        fn set_raw(&self, raw: bool) -> bool {
            let mut usual = self.usual.borrow_mut();
            if raw == usual.is_some() {
                return true;
            }
            let change = |terminal: &Termios| tcsetattr(stdin(), OptionalActions::Drain, terminal).is_ok();
            if !raw {
                return usual.take().is_some_and(|before| change(&before));
            }
            let Ok(before) = tcgetattr(stdin()) else { return false };
            let mut terminal = before.clone();
            terminal.make_raw();
            let changed = change(&terminal);
            if changed {
                *usual = Some(before);
            }
            changed
        }
    }

    /// Reads what is there, past the buffer of the standard library, which
    /// `wait` cannot see into.
    pub fn read(buffer: &mut [u8]) -> usize {
        rustix::io::read(stdin(), buffer).unwrap_or(0)
    }
}

#[cfg(not(unix))]
mod system {
    use std::io::Read;
    use std::time::Duration;

    /// Without a way to take single keys. Editors say that they need one.
    #[derive(Default)]
    pub struct Screen;

    impl Screen {
        pub fn wait(&self, _: Duration) -> bool {
            true
        }
    }

    impl cellsh_shell::Terminal for Screen {
        fn size(&self) -> (u16, u16) {
            (80, 24)
        }

        fn set_raw(&self, _: bool) -> bool {
            false
        }
    }

    pub fn read(buffer: &mut [u8]) -> usize {
        std::io::stdin().lock().read(buffer).unwrap_or(0)
    }
}

pub use system::Screen;

/// Waits for input, also from a pipe. Ends when `stop` says so.
pub fn read(screen: &Screen, buffer: &mut [u8], stop: impl Fn() -> bool) -> usize {
    while !screen.wait(PATIENCE) {
        if stop() {
            return 0;
        }
    }
    system::read(buffer)
}
