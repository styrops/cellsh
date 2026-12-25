//! Where there are no Unix terminals and sockets, a session is in the terminal
//! that started it, and ends with it.

use std::path::Path;
use std::time::Duration;

use crate::repository::Result;
use crate::turn::Info;

const NONE: &str = "sessions that go on without a terminal need Linux or macOS";

pub enum Own {}

impl Own {
    pub fn new(_: &Path, _: u32) -> Result<Self> {
        Err(NONE.to_string())
    }

    pub fn who(&self) -> Option<String> {
        match *self {}
    }

    pub fn leave(&self) -> bool {
        match *self {}
    }
}

pub fn can_start() -> bool {
    false
}

pub fn terminal_name() -> Option<String> {
    None
}

pub fn size() -> (u16, u16) {
    (80, 24)
}

pub fn is_there(_: &Path, _: u32) -> bool {
    false
}

pub fn go_to_background() -> Result<()> {
    Err(NONE.to_string())
}

pub fn start(_: &Path, _: u32, _: (u16, u16), _: Option<Duration>, _: &[String]) -> Result<()> {
    Err(NONE.to_string())
}

pub fn attach(_: &Path, _: &str, _: u32, _: bool) -> Result<i32> {
    Err(NONE.to_string())
}

pub fn detach(_: &Path, _: &Info) -> Result<()> {
    Err(NONE.to_string())
}

pub fn stop(_: &Path, _: &[Info]) -> Result<()> {
    Err(NONE.to_string())
}

pub fn serve(_: &Path, _: u32, _: (u16, u16), _: Option<Duration>, _: &[String]) -> Result<()> {
    Err(NONE.to_string())
}
