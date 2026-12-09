//! WordCraft's reference co-authoring server: one room per document id, each with a
//! server-ordered log of paragraph operations, the people connected, and Block Authors locks
//! with leases. Clients speak the protocol in `wordcraft_coauthor::protocol` over WebSocket.
//!
//! It speaks plain `ws://` and is meant to sit behind a reverse proxy that does TLS (nginx,
//! Caddy); `docs/coauthoring-server.md` shows how. One thread per connection; fine for a team, not
//! for thousands of connections.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod config;
pub mod room;
pub mod store;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub use config::{Auth, Config};
use room::{Limits, Member, Out, Room};
use wordcraft_coauthor::protocol::{ClientMsg, ServerMsg, valid_id};
use wordcraft_coauthor::ws::{self, Decoder, Message, Opcode, Role};

/// How long a client has for the handshake and its `join`.
const JOIN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a connection may stay silent (clients send a heartbeat at most every 20 seconds).
const IDLE_TIMEOUT: Duration = Duration::from_secs(75);
/// Messages queued for one slow connection before it is dropped.
const QUEUE: usize = 4096;
/// How often leases are checked.
const SWEEP: Duration = Duration::from_millis(500);

/// The server's clock; tests move it forward to run out leases without waiting.
#[derive(Default)]
pub struct Clock {
    offset_ms: AtomicU64,
}

impl Clock {
    pub fn now(&self) -> Instant {
        Instant::now() + Duration::from_millis(self.offset_ms.load(Ordering::SeqCst))
    }
    pub fn advance(&self, by: Duration) {
        self.offset_ms.fetch_add(u64::try_from(by.as_millis()).unwrap_or(u64::MAX), Ordering::SeqCst);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Shared {
    cfg: Config,
    clock: Clock,
    rooms: Mutex<HashMap<String, Arc<Mutex<Room>>>>,
    next_conn: AtomicU64,
    stop: AtomicBool,
}

impl Shared {
    fn room(&self, id: &str) -> Arc<Mutex<Room>> {
        let mut rooms = lock(&self.rooms);
        rooms
            .entry(id.to_string())
            .or_insert_with(|| {
                let store = self.cfg.data_dir.as_deref().map(|d| store::Store::new(d, id));
                let limits = Limits { lease: self.cfg.lease(), snapshot_every: self.cfg.snapshot_every, max_locks: self.cfg.max_locks_per_user };
                Arc::new(Mutex::new(Room::open(id, store, limits)))
            })
            .clone()
    }

    fn sweep(&self) {
        let now = self.clock.now();
        let rooms: Vec<Arc<Mutex<Room>>> = lock(&self.rooms).values().cloned().collect();
        for r in rooms {
            lock(&r).sweep(now);
        }
    }
}

/// A running server.
pub struct Handle {
    pub addr: SocketAddr,
    shared: Arc<Shared>,
}

impl Handle {
    /// The server's clock.
    pub fn clock(&self) -> &Clock {
        &self.shared.clock
    }

    /// Releases the locks whose lease ran out now, without waiting for the next check.
    pub fn sweep(&self) {
        self.shared.sweep();
    }

    /// Runs `f` on room `id` (tests, diagnostics).
    pub fn with_room<T>(&self, id: &str, f: impl FnOnce(&Room) -> T) -> T {
        let r = self.shared.room(id);
        let room = lock(&r);
        f(&room)
    }

    /// Cuts every connection to room `id`, as a network failure would (tests).
    pub fn drop_connections(&self, id: &str) {
        let r = self.shared.room(id);
        for m in &lock(&r).members {
            if let Some(s) = &m.sock {
                let _ = s.shutdown(Shutdown::Both);
            }
        }
    }

    /// Stops accepting connections.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
    }

    /// Waits for the server to stop (never, unless [`Handle::stop`] was called).
    pub fn wait(&self) {
        while !self.shared.stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// Binds `cfg.listen` and starts serving on threads of its own.
pub fn start(cfg: Config) -> std::io::Result<Handle> {
    let listener = TcpListener::bind(&cfg.listen)?;
    let addr = listener.local_addr()?;
    let shared = Arc::new(Shared {
        cfg,
        clock: Clock::default(),
        rooms: Mutex::new(HashMap::new()),
        next_conn: AtomicU64::new(0),
        stop: AtomicBool::new(false),
    });
    let sweeper = shared.clone();
    std::thread::Builder::new().name("coauthor-sweep".into()).spawn(move || {
        while !sweeper.stop.load(Ordering::SeqCst) {
            std::thread::sleep(SWEEP);
            sweeper.sweep();
        }
    })?;
    let acceptor = shared.clone();
    std::thread::Builder::new().name("coauthor-accept".into()).spawn(move || {
        for stream in listener.incoming() {
            if acceptor.stop.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = stream else { continue };
            let s = acceptor.clone();
            let _ = std::thread::Builder::new().name("coauthor-conn".into()).spawn(move || {
                let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
                if let Err(e) = connection(stream, &s) {
                    log::info!("connection {peer}: {e}");
                }
            });
        }
    })?;
    Ok(Handle { addr, shared })
}

/// Writes queued messages until the queue closes or a write fails.
fn writer(mut stream: TcpStream, rx: Receiver<Out>) {
    for out in rx {
        let bytes = match out {
            Out::Text(t) => ws::encode(Opcode::Text, t.as_bytes(), None),
            Out::Pong => ws::encode(Opcode::Pong, b"", None),
            Out::Close(code, why) => {
                let _ = stream.write_all(&ws::encode_close(code, &why, None));
                break;
            }
        };
        if stream.write_all(&bytes).is_err() {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

fn reject(stream: &mut TcpStream, code: &str, message: &str) {
    let text = serde_json::to_string(&ServerMsg::Error { code: code.into(), message: message.into() }).unwrap_or_default();
    let _ = stream.write_all(&ws::encode(Opcode::Text, text.as_bytes(), None));
    let _ = stream.write_all(&ws::encode_close(1008, code, None));
}

/// A display name a client asked for: trimmed, at most 64 characters, no control characters.
fn clean_name(name: &str) -> String {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(64).collect();
    if n.is_empty() { "Anonymous".into() } else { n }
}

/// One connection: the handshake, `join`, then messages until it ends.
fn connection(mut stream: TcpStream, shared: &Shared) -> Result<(), String> {
    stream.set_read_timeout(Some(JOIN_TIMEOUT)).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
    let _ = stream.set_nodelay(true);
    let mut head = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    let end = loop {
        if let Some(end) = ws::head_end(&head) {
            break end;
        }
        if head.len() > ws::MAX_HANDSHAKE {
            return Err("handshake too long".into());
        }
        let n = stream.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("closed during the handshake".into());
        }
        head.extend_from_slice(buf.get(..n).unwrap_or_default());
    };
    let request = match ws::parse_request(head.get(..end).unwrap_or_default()) {
        Ok(r) => r,
        Err(e) => {
            let health = head.starts_with(b"GET /healthz ");
            let answer = if health {
                ws::plain_response("200 OK", "ok\n")
            } else {
                ws::plain_response("400 Bad Request", "WordCraft co-authoring server: connect with WebSocket\n")
            };
            let _ = stream.write_all(answer.as_bytes());
            return if health { Ok(()) } else { Err(e.to_string()) };
        }
    };
    stream.write_all(ws::accept_response(&request.key).as_bytes()).map_err(|e| e.to_string())?;
    let mut decoder = Decoder::new(Role::Server, shared.cfg.max_message_bytes);
    decoder.push(head.get(end..).unwrap_or_default());

    // The first message is `join`.
    let join = loop {
        match decoder.next_message() {
            Ok(Some(Message::Text(t))) => break t,
            Ok(Some(Message::Ping(_) | Message::Pong(_))) => continue,
            Ok(Some(_)) => return Err("closed before joining".into()),
            Ok(None) => {}
            Err(e) => {
                let _ = stream.write_all(&ws::encode_close(1002, &e.to_string(), None));
                return Err(e.to_string());
            }
        }
        let n = stream.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("closed before joining".into());
        }
        decoder.push(buf.get(..n).unwrap_or_default());
    };
    let Ok(ClientMsg::Join { doc, token, name, client, have_rev, seed, .. }) = serde_json::from_str::<ClientMsg>(&join) else {
        reject(&mut stream, "badMessage", "the first message must be join");
        return Err("no join".into());
    };
    let Some((user, name)) = shared.cfg.auth.check(&token, &clean_name(&name)) else {
        reject(&mut stream, "unauthorized", "the token isn't valid on this server");
        return Err("unauthorized".into());
    };
    if document_ok(&doc).is_err() || !valid_id(&client) {
        reject(&mut stream, "badDocument", "that document id isn't valid");
        return Err("bad document id".into());
    }
    let conn = format!("c{}", shared.next_conn.fetch_add(1, Ordering::SeqCst) + 1);
    let (tx, rx) = sync_channel(QUEUE);
    let out = stream.try_clone().map_err(|e| e.to_string())?;
    std::thread::Builder::new().name("coauthor-write".into()).spawn(move || writer(out, rx)).map_err(|e| e.to_string())?;
    let room = shared.room(&doc);
    let joined = lock(&room).join(
        Member { conn: conn.clone(), user, name, client, para: None, tx: tx.clone(), sock: stream.try_clone().ok() },
        have_rev,
        seed,
    );
    if let Err((code, message)) = joined {
        let text = serde_json::to_string(&ServerMsg::Error { code, message }).unwrap_or_default();
        let _ = tx.try_send(Out::Text(text));
        let _ = tx.try_send(Out::Close(1008, "refused".into()));
        return Err("join refused".into());
    }
    log::info!("{conn} joined room {doc}{}", request.forwarded_for.map(|f| format!(" (for {f})")).unwrap_or_default());
    stream.set_read_timeout(Some(IDLE_TIMEOUT)).map_err(|e| e.to_string())?;
    let result = serve(&mut stream, &mut decoder, &mut buf, &room, &conn, shared, &tx);
    lock(&room).leave(&conn);
    let _ = tx.try_send(Out::Close(1000, "bye".into()));
    log::info!("{conn} left room {doc}");
    result
}

fn document_ok(id: &str) -> Result<(), ()> {
    let ok =
        !id.is_empty() && id.len() <= 128 && !id.starts_with('.') && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    if ok { Ok(()) } else { Err(()) }
}

fn serve(
    stream: &mut TcpStream,
    decoder: &mut Decoder,
    buf: &mut [u8],
    room: &Arc<Mutex<Room>>,
    conn: &str,
    shared: &Shared,
    tx: &std::sync::mpsc::SyncSender<Out>,
) -> Result<(), String> {
    loop {
        loop {
            match decoder.next_message() {
                Ok(None) => break,
                Ok(Some(Message::Text(t))) => {
                    let Ok(msg) = serde_json::from_str::<ClientMsg>(&t) else {
                        let text =
                            serde_json::to_string(&ServerMsg::Error { code: "badMessage".into(), message: "a message couldn't be read".into() })
                                .unwrap_or_default();
                        let _ = tx.try_send(Out::Text(text));
                        return Err("bad message".into());
                    };
                    let now = shared.clock.now();
                    let mut r = lock(room);
                    match msg {
                        ClientMsg::Op { seq, base, ops } => r.op(conn, seq, base, ops),
                        ClientMsg::Lock { seq, first, last } => r.lock(conn, seq, &first, &last, now),
                        ClientMsg::Unlock { lock, .. } => r.unlock(conn, &lock),
                        ClientMsg::UnlockAll { .. } => r.unlock_all(conn),
                        ClientMsg::Presence { para } => r.presence(conn, para),
                        ClientMsg::Heartbeat => r.heartbeat(conn, now),
                        ClientMsg::Join { .. } => {}
                    }
                }
                Ok(Some(Message::Ping(_))) => {
                    let _ = tx.try_send(Out::Pong);
                }
                Ok(Some(Message::Close(..))) => return Ok(()),
                Ok(Some(_)) => {}
                Err(e) => {
                    let _ = tx.try_send(Out::Close(1002, e.to_string()));
                    return Err(e.to_string());
                }
            }
        }
        let n = stream.read(buf).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        decoder.push(buf.get(..n).unwrap_or_default());
    }
}
