//! Encrypted connections, with the Noise protocol. Both sides know each
//! other's keys from the list of members, so there is nothing to agree on. The
//! keys of a connection are made for it alone and are gone afterwards.

use std::io::{self, Read, Write};

use snow::{Builder, HandshakeState, TransportState};

use crate::Result;
use crate::suite::noise;

/// What Noise allows in one part.
const MAX_PART: usize = 65535;

/// The longest record.
pub const MAX_RECORD: usize = 60_000;

/// An encrypted connection. Parts that are changed, left out, repeated or in
/// another order end it.
pub struct Channel<S> {
    pub stream: S,
    state: TransportState,
}

fn failed(_: snow::Error) -> String {
    "the connection is not by the one it should be, or was changed on its way".to_string()
}

fn lost(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => "the other cell is silent".to_string(),
        io::ErrorKind::UnexpectedEof => "the connection was cut off".to_string(),
        _ => format!("the connection failed: {error}"),
    }
}

fn write_part(stream: &mut impl Write, part: &[u8]) -> Result<()> {
    let length = u16::try_from(part.len()).map_err(|_| "the record is too long".to_string())?;
    let whole = [&length.to_be_bytes(), part].concat();
    stream.write_all(&whole).and_then(|()| stream.flush()).map_err(lost)
}

fn read_part(stream: &mut impl Read) -> Result<Vec<u8>> {
    let mut length = [0; 2];
    stream.read_exact(&mut length).map_err(lost)?;
    let mut part = vec![0; u16::from_be_bytes(length).into()];
    stream.read_exact(&mut part).map_err(lost)?;
    Ok(part)
}

/// Both sides mix this in. So a connection meant for one cell in one network
/// is of no use anywhere else.
fn builder<'a>(suite: u32, secret: &'a [u8], purpose: &'a [u8]) -> Result<Builder<'a>> {
    let pattern = noise(suite).ok_or("the other cell has keys of an unknown kind")?;
    let pattern = pattern.parse().map_err(failed)?;
    Builder::new(pattern)
        .local_private_key(secret)
        .and_then(|builder| builder.prologue(purpose))
        .map_err(failed)
}

fn say<S: Write>(stream: &mut S, state: &mut HandshakeState) -> Result<()> {
    let mut part = vec![0; MAX_PART];
    let length = state.write_message(&[], &mut part).map_err(failed)?;
    write_part(stream, &part[..length])
}

/// The first parts carry nothing, since they could be sent again by others.
fn hear<S: Read>(stream: &mut S, state: &mut HandshakeState) -> Result<()> {
    let length = state.read_message(&read_part(stream)?, &mut vec![0; MAX_PART]).map_err(failed)?;
    if length == 0 { Ok(()) } else { Err("the connection begins in an unknown way".to_string()) }
}

/// Begins a connection to the cell with a public key.
pub fn connect<S: Read + Write>(
    mut stream: S,
    suite: u32,
    secret: &[u8],
    their_key: &[u8],
    purpose: &[u8],
) -> Result<Channel<S>> {
    let builder = builder(suite, secret, purpose)?;
    let mut state =
        builder.remote_public_key(their_key).map_err(failed)?.build_initiator().map_err(failed)?;
    say(&mut stream, &mut state)?;
    hear(&mut stream, &mut state)?;
    Ok(Channel { stream, state: state.into_transport_mode().map_err(failed)? })
}

/// Takes a connection from whoever has a key that `knows` finds, and gives
/// what it found. Others get no answer.
pub fn accept<S: Read + Write, T>(
    mut stream: S,
    suite: u32,
    secret: &[u8],
    purpose: &[u8],
    knows: impl FnOnce(&[u8]) -> Option<T>,
) -> Result<(Channel<S>, T)> {
    let mut state = builder(suite, secret, purpose)?.build_responder().map_err(failed)?;
    hear(&mut stream, &mut state)?;
    let them = state.get_remote_static().and_then(knows).ok_or("somebody who is not in the network")?;
    say(&mut stream, &mut state)?;
    Ok((Channel { stream, state: state.into_transport_mode().map_err(failed)? }, them))
}

impl<S: Read + Write> Channel<S> {
    pub fn send(&mut self, record: &str) -> Result<()> {
        if record.len() > MAX_RECORD {
            return Err(format!("a record has at most {MAX_RECORD} bytes"));
        }
        let mut part = vec![0; record.len() + 16];
        let length = self.state.write_message(record.as_bytes(), &mut part).map_err(failed)?;
        write_part(&mut self.stream, &part[..length])
    }

    /// Waits for the next record. The end of a connection is an error, since
    /// somebody could have cut it off: whoever is done says so in a record.
    pub fn receive(&mut self) -> Result<String> {
        let part = read_part(&mut self.stream)?;
        let mut record = vec![0; part.len()];
        let length = self.state.read_message(&part, &mut record).map_err(failed)?;
        record.truncate(length);
        String::from_utf8(record).map_err(|_| "a record is not text".to_string())
    }
}

/// A new secret for connections, and its public key.
pub fn exchange_pair(suite: u32) -> Result<(Vec<u8>, Vec<u8>)> {
    let pattern = noise(suite).ok_or("keys of an unknown kind")?.parse().map_err(failed)?;
    let pair = Builder::new(pattern).generate_keypair().map_err(failed)?;
    Ok((pair.private, pair.public))
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::thread;

    use super::*;
    use crate::suite::{ECDSA, LONG};

    type Pair = (Result<Channel<UnixStream>>, Result<(Channel<UnixStream>, u8)>);

    /// Connects `a` to `b`, which knows only `known`.
    fn meet(suite: u32, known: usize, to: usize, purposes: [&'static [u8]; 2]) -> Pair {
        let keys: Vec<_> = (0..3).map(|_| exchange_pair(suite).unwrap()).collect();
        let (near, far) = UnixStream::pair().unwrap();
        let (secret, key) = (keys[1].0.clone(), keys[known].1.clone());
        let other = thread::spawn(move || {
            accept(far, suite, &secret, purposes[1], |found| (found == key).then_some(7))
        });
        let near = connect(near, suite, &keys[0].0, &keys[to].1, purposes[0]);
        (near, other.join().unwrap())
    }

    #[test]
    fn two_who_know_each_other_can_talk() {
        for suite in [ECDSA, LONG] {
            let (near, far) = meet(suite, 0, 1, [b"x", b"x"]);
            let (mut near, (mut far, who)) = (near.unwrap(), far.unwrap());
            assert_eq!(who, 7);
            let longest = "x".repeat(MAX_RECORD);
            for text in ["", "{}", &longest] {
                // At the same time, since a long one may not fit in between.
                std::thread::scope(|both| {
                    both.spawn(|| near.send(text).unwrap());
                    assert_eq!(far.receive().unwrap(), text);
                });
                std::thread::scope(|both| {
                    both.spawn(|| far.send(text).unwrap());
                    assert_eq!(near.receive().unwrap(), text);
                });
            }
            assert!(near.send(&"x".repeat(MAX_RECORD + 1)).is_err());
        }
    }

    #[test]
    fn nobody_else_gets_in() {
        // Not in the list, another cell than was meant, another network.
        for (known, to, purposes) in [(2, 1, [&b"x"[..], b"x"]), (0, 2, [b"x", b"x"]), (0, 1, [b"x", b"y"])] {
            let (near, far) = meet(ECDSA, known, to, purposes);
            assert!(near.is_err() && far.is_err());
        }
    }

    /// Whoever sits between them can only end the connection.
    #[test]
    fn changed_repeated_and_missing_records_are_noticed() {
        let take = |stream: &mut UnixStream| read_part(stream).unwrap();
        for attack in 0..4 {
            let (near, far) = meet(ECDSA, 0, 1, [b"x", b"x"]);
            let (mut near, (mut far, _)) = (near.unwrap(), far.unwrap());
            let (between, mut sent) = UnixStream::pair().unwrap();
            let (mut given, end) = UnixStream::pair().unwrap();
            (near.stream, far.stream) = (between, end);
            near.send("close the valve").unwrap();
            near.send("open the valve").unwrap();
            let (mut first, second) = (take(&mut sent), take(&mut sent));
            assert!(!first.windows(5).any(|part| part == b"valve"));
            match attack {
                0 => first[3] ^= 1,
                1 => first = second,
                2 => {
                    write_part(&mut given, &first).unwrap();
                    assert_eq!(far.receive().unwrap(), "close the valve");
                }
                _ => first.truncate(5),
            }
            write_part(&mut given, &first).unwrap();
            assert!(far.receive().is_err(), "{attack}");
        }
    }
}
