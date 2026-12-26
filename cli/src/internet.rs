//! Sends requests that are allowed. Nothing here decides which those are.

use std::io::Read;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
use std::time::Duration;

use cellsh_membrane::Request;
use ureq::config::Config;
use ureq::http::{Response, Uri};
use ureq::tls::TlsConfig;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use ureq::{Agent, Body, Error};

use crate::login::Login;

/// The longest body of an answer.
const MAX_ANSWER: u64 = 64 * 1024 * 1024;

const PART: usize = 64 * 1024;

/// How long to wait for an answer to begin, and for more of it. A language
/// model may read a long text before it says anything. A program that wants
/// to give up sooner can.
const PATIENCE: Duration = Duration::from_mins(10);

/// How often to look whether the person pressed Ctrl-C.
const LOOK: Duration = Duration::from_millis(50);

/// A machine that anyone can reach, and not one close to this one.
fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [a, b, c, _] = address.octets();
            !(address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || a == 0
                || a >= 224
                || (a, b & 0xc0) == (100, 64)
                || (a, b & 0xfe) == (198, 18)
                || (a, b, c) == (192, 0, 0))
        }
        IpAddr::V6(address) => {
            let parts = address.segments();
            let inside = |high: u16, low: u16| {
                let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
                is_public(Ipv4Addr::new(a, b, c, d).into())
            };
            match parts {
                // Some networks have an IPv4 address in it.
                [0, 0, 0, 0, 0, 0xffff, high, low] | [0x64, 0xff9b, 0, 0, 0, 0, high, low] => {
                    inside(high, low)
                }
                [0x2002, high, low, ..] => inside(high, low),
                [0x2001, 0, ..] | [0x2001, 0xdb8, ..] => false,
                [first, ..] => first & 0xe000 == 0x2000,
            }
        }
    }
}

/// Finds the address of a host, and refuses private ones that no rule names.
/// The connection is made to what this finds, so the name cannot mean
/// something else a moment later.
#[derive(Debug)]
struct Finder {
    local: bool,
}

const PRIVATE: &str = "that is on a private network. The site needs the line `local`";

impl Resolver for Finder {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, Error> {
        let found = DefaultResolver::default().resolve(uri, config, timeout)?;
        let mut kept = self.empty();
        for address in found.iter().filter(|address| self.local || is_public(address.ip())) {
            kept.push(*address);
        }
        if kept.is_empty() { Err(Error::Other(PRIVATE.into())) } else { Ok(kept) }
    }
}

/// The start of an answer.
pub struct Head {
    pub status: u16,
    /// Names in small letters.
    pub headers: Vec<(String, String)>,
}

/// An answer that is on its way, and is read while it comes.
pub struct Reply {
    pub head: Receiver<Result<Head, String>>,
    pub body: Receiver<Result<Vec<u8>, String>>,
}

const FAILED: &str = "the request failed";

pub enum Part {
    Data(Vec<u8>),
    End,
    Cut(String),
}

/// Waits, but not longer than the person wants to.
fn wait<T>(from: &Receiver<T>, interrupted: &dyn Fn() -> bool) -> Result<Option<T>, String> {
    loop {
        match from.recv_timeout(LOOK) {
            Ok(value) => return Ok(Some(value)),
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
            Err(RecvTimeoutError::Timeout) if interrupted() => return Err("stopped with Ctrl-C".to_string()),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn part(received: Option<Result<Vec<u8>, String>>) -> Part {
    match received {
        Some(Ok(data)) => Part::Data(data),
        Some(Err(error)) => Part::Cut(error),
        None => Part::End,
    }
}

/// What is there already, or `None` if it has to be waited for.
fn look<T>(from: &Receiver<T>) -> Option<Option<T>> {
    match from.try_recv() {
        Ok(value) => Some(Some(value)),
        Err(TryRecvError::Disconnected) => Some(None),
        Err(TryRecvError::Empty) => None,
    }
}

impl Reply {
    /// Waits for the start. It comes only once.
    pub fn head(&self, interrupted: &dyn Fn() -> bool) -> Result<Head, String> {
        wait(&self.head, interrupted)?.unwrap_or_else(|| Err(FAILED.to_string()))
    }

    pub fn try_head(&self) -> Option<Result<Head, String>> {
        Some(look(&self.head)?.unwrap_or_else(|| Err(FAILED.to_string())))
    }

    pub fn try_next(&self) -> Option<Part> {
        look(&self.body).map(part)
    }

    pub fn next(&self, interrupted: &dyn Fn() -> bool) -> Part {
        match wait(&self.body, interrupted) {
            Ok(received) => part(received),
            Err(error) => Part::Cut(error),
        }
    }
}

fn agent(local: bool, tls: TlsConfig) -> Agent {
    let seconds = |count| Some(Duration::from_secs(count));
    let config = Agent::config_builder()
        .tls_config(tls)
        // Variables outside do not change where a request goes.
        .proxy(None)
        // The program asks anew, and is checked anew.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .user_agent(concat!("cellsh/", env!("CARGO_PKG_VERSION")))
        .accept("")
        .accept_encoding("identity")
        .max_idle_connections(0)
        .timeout_resolve(seconds(10))
        .timeout_connect(seconds(10))
        .timeout_send_request(seconds(30))
        .timeout_send_body(seconds(60))
        .timeout_recv_response(Some(PATIENCE))
        .timeout_per_read(Some(PATIENCE))
        .build();
    Agent::with_parts(config, DefaultConnector::default(), Finder { local })
}

/// What a rule says is all that may be sent, so the rest is written here.
fn ask(request: &Request, local: bool, login: Option<&Login>) -> Result<Response<Body>, String> {
    let mut sent =
        ureq::http::Request::builder().method(request.method.as_str()).uri(request.url.to_string());
    for (name, value) in &request.headers {
        sent = sent.header(name, value);
    }
    if !request.content_type.is_empty() {
        sent = sent.header("content-type", &request.content_type);
    }
    if let Some((name, value)) = login.and_then(|login| login.header.as_ref()) {
        sent = sent.header(name, value);
    }
    let tls = login.map_or_else(|| Ok(TlsConfig::default()), Login::tls)?;
    let (body, agent) = (request.body(), agent(local, tls));
    let answer = if body.is_empty() {
        agent.run(sent.body(()).map_err(|error| error.to_string())?)
    } else {
        agent.run(sent.body(body).map_err(|error| error.to_string())?)
    };
    answer.map_err(|error| match error {
        Error::Other(reason) => reason.to_string(),
        error => error.to_string(),
    })
}

fn read(answer: Response<Body>, parts: &SyncSender<Result<Vec<u8>, String>>) {
    let mut body = answer.into_body().into_with_config().limit(MAX_ANSWER).reader();
    loop {
        let mut data = vec![0; PART];
        let part = match body.read(&mut data) {
            Ok(0) => return,
            Ok(length) => {
                data.truncate(length);
                Ok(data)
            }
            Err(error) => Err(error.to_string()),
        };
        let is_over = part.is_err();
        // Nobody reads it any more if this fails.
        if parts.send(part).is_err() || is_over {
            return;
        }
    }
}

/// Sends a request, and does not wait. `local` is whether the rule names a
/// machine on a private network.
pub fn send(request: Request, local: bool, login: Option<Login>) -> Result<Reply, String> {
    let (head_to, head) = sync_channel(1);
    let (part_to, body) = sync_channel(4);
    // A thread of its own, since a connection cannot be interrupted.
    std::thread::Builder::new()
        .spawn(move || match ask(&request, local, login.as_ref()) {
            Err(error) => drop(head_to.send(Err(error))),
            Ok(answer) => {
                let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace(char::is_control, " ");
                let headers = answer.headers().iter();
                let headers: Vec<_> =
                    headers.map(|(name, value)| (name.to_string(), text(value.as_bytes()))).collect();
                if head_to.send(Ok(Head { status: answer.status().as_u16(), headers })).is_ok() {
                    read(answer, &part_to);
                }
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(Reply { head, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_addresses_are_known() {
        for (address, public) in [
            ("8.8.8.8", true),
            ("100.128.0.1", true),
            ("172.32.0.1", true),
            ("2a00:1450:400f:80d::2004", true),
            ("::ffff:8.8.8.8", true),
            ("10.1.2.3", false),
            ("172.31.255.1", false),
            ("192.168.1.1", false),
            ("127.0.0.1", false),
            ("169.254.169.254", false),
            ("100.64.0.1", false),
            ("0.0.0.0", false),
            ("255.255.255.255", false),
            ("224.0.0.1", false),
            ("::1", false),
            ("::", false),
            ("::ffff:127.0.0.1", false),
            ("::127.0.0.1", false),
            ("64:ff9b::a01:203", false),
            ("2002:7f00:1::", false),
            ("fd00::1", false),
            ("fe80::1", false),
            ("ff02::1", false),
        ] {
            assert_eq!(is_public(address.parse().unwrap()), public, "{address}");
        }
    }

    /// A name that leads to a machine close by, although no rule says so.
    #[test]
    fn a_name_cannot_lead_to_a_private_network() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("GET http://localhost:{}/", server.local_addr().unwrap().port());
        let request = Request::parse(&url, b"").unwrap();
        let reply = send(request, false, None).unwrap();
        assert_eq!(reply.head(&|| false).err().as_deref(), Some(PRIVATE));
        server.set_nonblocking(true).unwrap();
        assert!(server.accept().is_err());
    }
}
