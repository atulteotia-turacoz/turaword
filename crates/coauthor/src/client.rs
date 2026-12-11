//! The native client: the engine's [`Connector`](wordcraft_engine::coauthor::Connector). Each
//! link is one thread that connects (TCP, then TLS for `wss://`), does the WebSocket handshake,
//! and then moves messages between the socket and two channels, sending a heartbeat as it goes.
//! When the connection drops it tries again, waiting longer each time, until the engine closes it
//! or the server ends the session.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use wordcraft_engine::coauthor::{self as hook, Incoming, Link, Outgoing};

use crate::protocol::{ClientMsg, LockMsg, LoggedOp, MAX_MESSAGE, Para, ParaOp, PersonMsg, Seed, ServerMsg, VERSION};
use crate::ws::{self, Decoder, Message, Opcode, Role};

/// How long connecting and the handshake may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one read waits before the thread looks at what there is to send.
const TICK: Duration = Duration::from_millis(40);
/// The longest wait between attempts to connect again.
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Puts the native connector in force for the whole process.
pub fn install() {
    hook::set_connector(Some(Arc::new(Connector)));
}

/// Opens [`ClientLink`]s.
pub struct Connector;

impl hook::Connector for Connector {
    fn connect(&self, url: &str) -> Result<Box<dyn Link>, String> {
        hook::check_url(url)?;
        let target = Target::parse(url)?;
        let mut id = [0u8; 8];
        getrandom::fill(&mut id).map_err(|e| format!("no random numbers for a client id: {e}"))?;
        let client: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let (to_thread, commands) = channel();
        let (events_tx, events) = channel();
        let closed = Arc::new(AtomicBool::new(false));
        let flag = closed.clone();
        std::thread::Builder::new()
            .name("wordcraft-coauthor".into())
            .spawn(move || run(&target, &commands, &events_tx, &flag))
            .map_err(|e| format!("couldn't start the connection: {e}"))?;
        Ok(Box::new(ClientLink { client, to_thread, events, closed }))
    }
}

/// One connection, as the engine holds it.
pub struct ClientLink {
    client: String,
    to_thread: Sender<String>,
    events: Receiver<Incoming>,
    closed: Arc<AtomicBool>,
}

impl Link for ClientLink {
    fn client(&self) -> String {
        self.client.clone()
    }

    fn send(&mut self, msg: Outgoing) {
        if let Ok(text) = serde_json::to_string(&to_wire(msg)) {
            let _ = self.to_thread.send(text);
        }
    }

    fn poll(&mut self) -> Vec<Incoming> {
        self.events.try_iter().collect()
    }

    fn close(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

impl Drop for ClientLink {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
    }
}

fn op_to_wire(op: hook::ParaOp) -> ParaOp {
    match op {
        hook::ParaOp::Insert { id, after, block } => ParaOp::Insert { id, after, block },
        hook::ParaOp::Delete { id } => ParaOp::Delete { id },
        hook::ParaOp::Replace { id, block } => ParaOp::Replace { id, block },
    }
}

fn op_from_wire(op: ParaOp) -> hook::ParaOp {
    match op {
        ParaOp::Insert { id, after, block } => hook::ParaOp::Insert { id, after, block },
        ParaOp::Delete { id } => hook::ParaOp::Delete { id },
        ParaOp::Replace { id, block } => hook::ParaOp::Replace { id, block },
    }
}

/// The wire form of what the engine sends.
pub fn to_wire(msg: Outgoing) -> ClientMsg {
    match msg {
        Outgoing::Join(j) => ClientMsg::Join {
            doc: j.document,
            token: j.token,
            name: j.name,
            client: j.client,
            have_rev: j.have_rev,
            seed: j.seed.map(|s| Seed { doc: s.doc, paras: s.paras.into_iter().map(|(id, block)| Para { id, block }).collect() }),
            version: Some(VERSION),
        },
        Outgoing::Ops { seq, base, ops } => ClientMsg::Op { seq, base, ops: ops.into_iter().map(op_to_wire).collect() },
        Outgoing::Lock { seq, first, last } => ClientMsg::Lock { seq, first, last },
        Outgoing::Unlock { seq, lock } => ClientMsg::Unlock { seq, lock },
        Outgoing::UnlockAll { seq } => ClientMsg::UnlockAll { seq },
        Outgoing::Presence { para } => ClientMsg::Presence { para },
    }
}

fn logged(l: LoggedOp) -> hook::Logged {
    hook::Logged { rev: l.rev, author: l.author, name: l.name, client: l.client, seq: l.seq, ops: l.ops.into_iter().map(op_from_wire).collect() }
}

fn lock(l: LockMsg) -> hook::LockInfo {
    hook::LockInfo { lock: l.lock, holder: l.holder, name: l.name, paras: l.paras }
}

fn person(p: PersonMsg) -> hook::Person {
    hook::Person { conn: p.conn, user: p.user, name: p.name, para: p.para }
}

/// What the engine receives for a server message.
pub fn from_wire(msg: ServerMsg) -> Incoming {
    match msg {
        ServerMsg::Snapshot { rev, doc, paras, ops, locks, people, you, seeded, lease_secs: _ } => Incoming::Snapshot(hook::Snapshot {
            rev,
            doc,
            paras: paras.map(|p| p.into_iter().map(|p| (p.id, p.block)).collect()),
            ops: ops.into_iter().map(logged).collect(),
            locks: locks.into_iter().map(lock).collect(),
            people: people.into_iter().map(person).collect(),
            you: person(you),
            seeded,
        }),
        ServerMsg::Op(l) => Incoming::Op(logged(l)),
        ServerMsg::Ack { seq, rev, ops, dropped, overwrote } => {
            Incoming::Ack { seq, rev, ops: ops.into_iter().map(op_from_wire).collect(), dropped, overwrote }
        }
        ServerMsg::Refused { seq, code, name, message } => Incoming::Refused { seq, code, name, message },
        ServerMsg::Lock(l) => Incoming::Lock(lock(l)),
        ServerMsg::Unlock { lock, reason } => Incoming::Unlock { lock, reason },
        ServerMsg::LockDenied { seq, reason, name } => Incoming::LockDenied { seq, reason, name },
        ServerMsg::People { people } => Incoming::People(people.into_iter().map(person).collect()),
        ServerMsg::Overwritten { by, para } => Incoming::Overwritten { by, para },
        ServerMsg::Error { code, message } => Incoming::Fatal { code, message },
    }
}

/// Where a link connects.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    tls: bool,
    host: String,
    port: u16,
    path: String,
}

impl Target {
    fn parse(url: &str) -> Result<Target, String> {
        let url = url.trim();
        let (tls, rest) = match (url.strip_prefix("wss://"), url.strip_prefix("ws://")) {
            (Some(r), _) => (true, r),
            (None, Some(r)) => (false, r),
            _ => return Err("not a ws:// or wss:// address".into()),
        };
        let (authority, path) = match rest.find('/') {
            Some(i) => (rest.get(..i).unwrap_or_default(), rest.get(i..).unwrap_or("/")),
            None => (rest, "/"),
        };
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (h, after) = v6.split_once(']').ok_or("bad IPv6 address")?;
            (h.to_string(), after.strip_prefix(':'))
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), Some(p)),
                None => (authority.to_string(), None),
            }
        };
        let port = match port {
            Some(p) => p.parse().map_err(|_| format!("bad port {p}"))?,
            None if tls => 443,
            None => 80,
        };
        if host.is_empty() {
            return Err("no host in the address".into());
        }
        Ok(Target { tls, host, port, path: path.to_string() })
    }

    fn host_header(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if (self.tls && self.port == 443) || (!self.tls && self.port == 80) { host } else { format!("{host}:{}", self.port) }
    }
}

fn tls_config() -> Result<Arc<rustls::ClientConfig>, String> {
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map(|b| Arc::new(b.with_root_certificates(roots).with_no_client_auth()))
                .map_err(|e| e.to_string())
        })
        .clone()
}

/// The socket, plain or under TLS.
enum Stream {
    Plain(TcpStream),
    Tls(Box<rustls::ClientConnection>, TcpStream),
}

fn timed_out(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

impl Stream {
    fn socket(&self) -> &TcpStream {
        match self {
            Stream::Plain(s) | Stream::Tls(_, s) => s,
        }
    }

    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.write_all(data),
            Stream::Tls(conn, s) => {
                conn.writer().write_all(data)?;
                while conn.wants_write() {
                    conn.write_tls(s)?;
                }
                s.flush()
            }
        }
    }

    /// Reads what there is; `Ok(0)` when the peer closed, a timed-out error when nothing came.
    fn read_some(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Tls(conn, s) => loop {
                match conn.reader().read(buf) {
                    Ok(n) => return Ok(n),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(e),
                }
                if conn.read_tls(s)? == 0 {
                    return Ok(0);
                }
                conn.process_new_packets().map_err(io::Error::other)?;
                while conn.wants_write() {
                    conn.write_tls(s)?;
                }
            },
        }
    }
}

fn mask() -> [u8; 4] {
    let mut m = [0u8; 4];
    if getrandom::fill(&mut m).is_err() {
        // Masking guards proxies against cache poisoning, not secrecy: any key keeps the frame valid.
        m = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0x5a5a_5a5a, |d| d.subsec_nanos()).to_be_bytes();
    }
    m
}

/// Connects and does the handshake; returns the stream and bytes that came after the handshake.
fn open(t: &Target) -> Result<(Stream, Vec<u8>), String> {
    let addrs: Vec<_> = (t.host.as_str(), t.port).to_socket_addrs().map_err(|e| format!("can't find {}: {e}", t.host))?.collect();
    let mut last = format!("can't reach {}", t.host);
    let mut sock = None;
    for a in addrs {
        match TcpStream::connect_timeout(&a, CONNECT_TIMEOUT) {
            Ok(s) => {
                sock = Some(s);
                break;
            }
            Err(e) => last = format!("can't reach {}: {e}", t.host),
        }
    }
    let mut sock = sock.ok_or(last)?;
    sock.set_nodelay(true).map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(CONNECT_TIMEOUT)).map_err(|e| e.to_string())?;
    sock.set_write_timeout(Some(CONNECT_TIMEOUT)).map_err(|e| e.to_string())?;
    let mut stream = if t.tls {
        let name = rustls::pki_types::ServerName::try_from(t.host.clone()).map_err(|e| e.to_string())?;
        let mut conn = rustls::ClientConnection::new(tls_config()?, name).map_err(|e| e.to_string())?;
        while conn.is_handshaking() {
            conn.complete_io(&mut sock).map_err(|e| format!("TLS: {e}"))?;
        }
        Stream::Tls(Box::new(conn), sock)
    } else {
        Stream::Plain(sock)
    };
    let mut key_bytes = [0u8; 16];
    getrandom::fill(&mut key_bytes).map_err(|e| e.to_string())?;
    let key = ws::client_key(key_bytes);
    stream.write_all(ws::client_request(&t.host_header(), &t.path, &key).as_bytes()).map_err(|e| e.to_string())?;
    let mut head = Vec::new();
    let mut buf = [0u8; 4096];
    let end = loop {
        if let Some(end) = ws::head_end(&head) {
            break end;
        }
        if head.len() > ws::MAX_HANDSHAKE {
            return Err("the server's answer is too long".into());
        }
        match stream.read_some(&mut buf) {
            Ok(0) => return Err("the server closed the connection".into()),
            Ok(n) => head.extend_from_slice(buf.get(..n).unwrap_or_default()),
            Err(e) => return Err(format!("no answer from the server: {e}")),
        }
    };
    ws::check_response(head.get(..end).unwrap_or_default(), &key).map_err(|e| e.to_string())?;
    stream.socket().set_read_timeout(Some(TICK)).map_err(|e| e.to_string())?;
    Ok((stream, head.get(end..).unwrap_or_default().to_vec()))
}

/// Moves messages until the connection ends; returns why, and whether the server ended the
/// session for good.
fn session(mut stream: Stream, rest: Vec<u8>, commands: &Receiver<String>, events: &Sender<Incoming>, closed: &AtomicBool) -> (String, bool) {
    let mut decoder = Decoder::new(Role::Client, MAX_MESSAGE);
    decoder.push(&rest);
    let mut beat_every = Duration::from_secs(20);
    let (mut last_beat, mut last_heard) = (Instant::now(), Instant::now());
    let mut buf = vec![0u8; 64 * 1024];
    let mut fatal = false;
    loop {
        if closed.load(Ordering::SeqCst) {
            let _ = stream.write_all(&ws::encode_close(1000, "closed", Some(mask())));
            return ("closed".into(), true);
        }
        loop {
            match commands.try_recv() {
                Ok(text) => {
                    if let Err(e) = stream.write_all(&ws::encode(Opcode::Text, text.as_bytes(), Some(mask()))) {
                        return (e.to_string(), false);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return ("closed".into(), true),
            }
        }
        match stream.read_some(&mut buf) {
            Ok(0) => return ("the server closed the connection".into(), fatal),
            Ok(n) => {
                decoder.push(buf.get(..n).unwrap_or_default());
                last_heard = Instant::now();
            }
            Err(e) if timed_out(&e) => {}
            Err(e) => return (e.to_string(), fatal),
        }
        loop {
            match decoder.next_message() {
                Ok(None) => break,
                Ok(Some(Message::Text(t))) => match serde_json::from_str::<ServerMsg>(&t) {
                    Ok(msg) => {
                        if let ServerMsg::Snapshot { lease_secs, .. } = &msg {
                            beat_every = Duration::from_secs((lease_secs / 4).clamp(1, 20));
                        }
                        fatal |= matches!(msg, ServerMsg::Error { .. });
                        let _ = events.send(from_wire(msg));
                    }
                    Err(e) => log::warn!("co-authoring: unreadable message from the server: {e}"),
                },
                Ok(Some(Message::Ping(p))) => {
                    let _ = stream.write_all(&ws::encode(Opcode::Pong, &p, Some(mask())));
                }
                Ok(Some(Message::Close(_, reason))) => {
                    let _ = stream.write_all(&ws::encode_close(1000, "", Some(mask())));
                    let why = if reason.is_empty() { "the server closed the connection".to_string() } else { reason };
                    return (why, fatal);
                }
                Ok(Some(_)) => {}
                Err(e) => return (format!("bad data from the server: {e}"), fatal),
            }
        }
        if last_beat.elapsed() >= beat_every {
            last_beat = Instant::now();
            let beat = serde_json::to_string(&ClientMsg::Heartbeat).unwrap_or_default();
            if let Err(e) = stream.write_all(&ws::encode(Opcode::Text, beat.as_bytes(), Some(mask()))) {
                return (e.to_string(), false);
            }
        }
        // The server answers every heartbeat, so silence this long means the connection is gone.
        if last_heard.elapsed() > beat_every * 3 + Duration::from_secs(5) {
            return ("the server stopped answering".into(), false);
        }
    }
}

/// The link's thread.
fn run(t: &Target, commands: &Receiver<String>, events: &Sender<Incoming>, closed: &AtomicBool) {
    let mut backoff = Duration::from_millis(500);
    while !closed.load(Ordering::SeqCst) {
        // Whatever was queued for a connection that is gone stays unsent: the engine sends again.
        while commands.try_recv().is_ok() {}
        let (why, end) = match open(t) {
            Ok((stream, rest)) => {
                backoff = Duration::from_millis(500);
                if events.send(Incoming::Connected).is_err() {
                    return;
                }
                session(stream, rest, commands, events, closed)
            }
            Err(e) => (e, false),
        };
        let end = end || closed.load(Ordering::SeqCst);
        if events.send(Incoming::Disconnected { reason: why, retrying: !end }).is_err() || end {
            return;
        }
        let until = Instant::now() + backoff;
        while Instant::now() < until && !closed.load(Ordering::SeqCst) {
            std::thread::sleep(TICK);
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_parse_with_default_ports_paths_and_ipv6() {
        let t = Target::parse("wss://docs.example.com/v1/docs").unwrap();
        assert_eq!((t.tls, t.host.as_str(), t.port, t.path.as_str()), (true, "docs.example.com", 443, "/v1/docs"));
        let t = Target::parse("ws://127.0.0.1:8787").unwrap();
        assert_eq!((t.tls, t.port, t.path.as_str(), t.host_header().as_str()), (false, 8787, "/", "127.0.0.1:8787"));
        let t = Target::parse("ws://[::1]:9000/x").unwrap();
        assert_eq!((t.host.as_str(), t.port, t.host_header().as_str()), ("::1", 9000, "[::1]:9000"));
        assert!(Target::parse("ws://host:notaport").is_err());
    }
}
