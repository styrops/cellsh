//! Terminal interfaces for programs in a cell and for programs outside that
//! work with cells. The same code works in both places.
//!
//! - [`Terminal`] gives keys and the size of the screen.
//! - [`Screen`] draws: some lines below what was printed before, as in a
//!   conversation, or the whole screen. It draws in a [`Buffer`] of ratatui,
//!   so all widgets of ratatui can be used.
//! - [`Input`] is a field where a person types.
//! - [`markdown`], [`diff`] and [`wrap`] make lines of text.
//!
//! What is drawn or printed can come from anybody. Control characters in it
//! never reach the terminal.

mod input;
mod keys;
mod screen;
mod terminal;
mod text;

pub use input::Input;
pub use keys::{Event, Key};
pub use ratatui_core::buffer::Buffer;
pub use ratatui_core::layout::{Position, Rect};
pub use ratatui_core::style::{Color, Modifier, Style, Stylize};
pub use ratatui_core::text::{Line, Span, Text};
pub use screen::Screen;
pub use terminal::Terminal;
pub use text::{diff, markdown, plain, width, wrap};
