//! A Bash interpreter that knows nothing about the machine it runs on. All it
//! can reach is a set of files in memory and the [`Host`].

mod arith;
mod ast;
mod builtins;
mod exec;
mod expand;
pub mod files;
pub mod highlight;
mod host;
mod parser;
pub mod pattern;
mod printf;
mod text;
mod variables;

pub use text::quote_if_needed;

pub use builtins::{BUILTINS, KEYWORDS};
pub use exec::Shell;
pub use host::{Answer, Host, Io, NoAnswer, NotStarted, OpenFile, Running, Start, Taken, Terminal};
pub use printf::time_text;

/// Whether more lines are needed to complete what was typed.
pub fn is_incomplete(text: &str) -> bool {
    let mut parser = parser::Parser::new(text, 1);
    loop {
        match parser.next_command() {
            Ok(Some(_)) => {}
            Ok(None) => return parser.open_document(),
            Err(error) => return error.incomplete,
        }
    }
}
