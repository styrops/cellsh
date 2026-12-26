//! How cells know each other and talk so that nobody else can listen: who is
//! in a network, and encrypted connections between them. It decides nothing
//! about what may be said. That is for the membrane.

mod channel;
mod members;
mod suite;

pub use channel::{Channel, MAX_RECORD, accept, connect, exchange_pair};
pub use members::{List, Member, is_name};
pub use suite::{ECDSA, Identity};

type Result<T> = std::result::Result<T, String>;
