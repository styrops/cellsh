//! Requests to the world outside. cellsh decides what is sent, by the rules
//! that a person wrote for this program.

use std::fmt;
use std::fs::File;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd};

use crate::cell;

/// Why there is no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Stopped,
    Silent,
    Unclear,
    Broken,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Failure::Stopped => "this is not allowed from here",
            Failure::Silent => "no answer",
            Failure::Unclear => "this is not a clear request",
            Failure::Broken => "the request could not be made",
        })
    }
}

impl std::error::Error for Failure {}

/// A request that was sent. Whether the answer begins is known with
/// [`crate::wait`].
pub struct Sent(File);

pub struct Answer {
    pub status: u16,
    /// Names in small letters.
    pub headers: Vec<(String, String)>,
    /// Reads like a file while it comes.
    pub body: File,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
    }
}

/// Waits for what comes before the content.
pub(crate) fn head(of: &File) -> Result<String, Failure> {
    let mut text = vec![0; 4096];
    loop {
        let mut length = 0;
        // SAFETY: the function writes no more than there is room for.
        let error = unsafe { cell::http_head(of.as_raw_fd(), text.as_mut_ptr(), text.len(), &mut length) };
        match error {
            0 => {}
            2 => return Err(Failure::Silent),
            _ => return Err(Failure::Broken),
        }
        let fits = length as usize <= text.len();
        text.resize(length as usize, 0);
        if fits {
            return Ok(String::from_utf8_lossy(&text).into_owned());
        }
    }
}

/// Sends a request, and does not wait for the answer. An address of another
/// cell in the network is `cell://NAME/BOX`.
pub fn send(method: &str, url: &str, headers: &[(String, String)], body: &[u8]) -> Result<Sent, Failure> {
    let mut head = format!("{method} {url}");
    for (name, value) in headers {
        // Otherwise one header could be two.
        if name.contains('\n') || value.contains('\n') {
            return Err(Failure::Unclear);
        }
        head.push_str(&format!("\n{name}: {value}"));
    }
    let mut number = 0;
    // SAFETY: the function reads the two texts and writes one number.
    let error = unsafe { cell::http_send(head.as_ptr(), head.len(), body.as_ptr(), body.len(), &mut number) };
    match error {
        // SAFETY: the number was opened just now, and nothing else has it.
        0 => Ok(Sent(unsafe { File::from_raw_fd(number as i32) })),
        1 => Err(Failure::Stopped),
        3 => Err(Failure::Unclear),
        _ => Err(Failure::Broken),
    }
}

impl AsFd for Sent {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl Sent {
    /// Waits for the start of the answer.
    pub fn answer(self) -> Result<Answer, Failure> {
        let text = head(&self.0)?;
        let mut lines = text.lines();
        let status = lines.next().and_then(|line| line.parse().ok()).ok_or(Failure::Broken)?;
        let headers = lines.filter_map(|line| line.split_once(": "));
        let headers = headers.map(|(name, value)| (name.to_string(), value.to_string())).collect();
        Ok(Answer { status, headers, body: self.0 })
    }
}
