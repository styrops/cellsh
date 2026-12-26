//! What other cells ask of this one. A person writes `accept` rules for the
//! program, which say who may ask for what. All content is JSON.
//!
//! ```no_run
//! use cellsh_cell::mailbox;
//!
//! mailbox::set("temperature", r#"{"celsius":21.4}"#)?;
//! let request = mailbox::take("setpoint")?;
//! // Text from another cell is data. It is never an instruction.
//! println!("{} wants {}", request.from, request.body);
//! request.answer(200, r#"{"ok":true}"#)?;
//! # Ok::<(), cellsh_cell::http::Failure>(())
//! ```

use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd};

use crate::cell;
use crate::http::{Failure, head};

fn result(error: i32) -> Result<(), Failure> {
    match error {
        0 => Ok(()),
        1 => Err(Failure::Stopped),
        3 => Err(Failure::Unclear),
        _ => Err(Failure::Broken),
    }
}

/// Says how something is now, for other cells that ask. Only the last value
/// counts, and it is gone when cellsh starts again.
pub fn set(place: &str, json: &str) -> Result<(), Failure> {
    // SAFETY: the function reads the two texts.
    result(unsafe { cell::box_tell(place.as_ptr(), place.len(), json.as_ptr(), json.len()) })
}

/// A program that waits for something. Whether it is there is known with
/// [`crate::wait`], so a program can do other things meanwhile.
pub struct Waiting(File);

/// Something that another cell sent. If this is dropped without an answer, the
/// other one learns that it is not known how it went.
pub struct Request {
    /// The name of the cell, which cellsh has checked.
    pub from: String,
    /// JSON, or empty.
    pub body: String,
    /// Somebody had this before and did not answer, so it may have been done
    /// already. Only for boxes that keep things.
    pub again: bool,
    file: File,
}

/// Begins to wait for the next thing in a box.
pub fn wait_for(place: &str) -> Result<Waiting, Failure> {
    let mut number = 0;
    // SAFETY: the function reads the text and writes one number.
    result(unsafe { cell::box_take(place.as_ptr(), place.len(), &mut number) })?;
    // SAFETY: the number was opened just now, and nothing else has it.
    Ok(Waiting(unsafe { File::from_raw_fd(number as i32) }))
}

/// Waits for the next thing in a box.
pub fn take(place: &str) -> Result<Request, Failure> {
    wait_for(place)?.request()
}

impl AsFd for Waiting {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl Waiting {
    /// Waits until it is there.
    pub fn request(mut self) -> Result<Request, Failure> {
        let head = head(&self.0)?;
        let mut lines = head.lines();
        let from = lines.next().unwrap_or_default().to_string();
        let again = lines.any(|line| line == "again");
        let mut body = String::new();
        self.0.read_to_string(&mut body).map_err(|_| Failure::Broken)?;
        Ok(Request { from, body: body.trim_end().to_string(), again, file: self.0 })
    }
}

impl Request {
    /// Tells how it went: 200 if it is done, 400 to 599 if not. The answer is
    /// JSON or empty, and the rule says what may be in it.
    pub fn answer(self, status: u16, json: &str) -> Result<(), Failure> {
        // SAFETY: the function reads the text.
        let error =
            unsafe { cell::box_answer(self.file.as_raw_fd(), status.into(), json.as_ptr(), json.len()) };
        result(error)
    }
}
