//! The small part of WebSocket (RFC 6455) co-authoring needs, without I/O: the opening handshake,
//! and frames in and out. Text and binary messages (fragmented or not), ping, pong and close.
//! Extensions and subprotocols are not offered or accepted.
//!
//! Everything a peer sends is hostile: a frame's length is checked against the cap before any of
//! it is kept, reserved bits and unknown opcodes are errors, control frames must be short and
//! unfragmented, a server refuses unmasked client frames and a client refuses masked server ones.

use base64::Engine as _;
use sha1::{Digest, Sha1};

/// The GUID the handshake hashes the key with (RFC 6455 §1.3).
const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// Longest handshake read, bytes.
pub const MAX_HANDSHAKE: usize = 8 * 1024;
/// Longest control frame payload (RFC 6455 §5.5).
const MAX_CONTROL: usize = 125;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opcode {
    Continuation,
    Text,
    Binary,
    Close,
    Ping,
    Pong,
}

impl Opcode {
    fn from_bits(b: u8) -> Option<Opcode> {
        Some(match b {
            0x0 => Opcode::Continuation,
            0x1 => Opcode::Text,
            0x2 => Opcode::Binary,
            0x8 => Opcode::Close,
            0x9 => Opcode::Ping,
            0xA => Opcode::Pong,
            _ => return None,
        })
    }
    fn bits(self) -> u8 {
        match self {
            Opcode::Continuation => 0x0,
            Opcode::Text => 0x1,
            Opcode::Binary => 0x2,
            Opcode::Close => 0x8,
            Opcode::Ping => 0x9,
            Opcode::Pong => 0xA,
        }
    }
    fn is_control(self) -> bool {
        matches!(self, Opcode::Close | Opcode::Ping | Opcode::Pong)
    }
}

/// A whole message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    /// The close code, if any, and the reason.
    Close(Option<u16>, String),
}

/// Why the peer's bytes were refused. Each is a protocol error: the connection is closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WsError {
    /// A frame or message longer than the cap.
    TooLarge(u64),
    BadOpcode(u8),
    ReservedBits,
    /// A client frame without a mask (to a server), or a server frame with one (to a client).
    Masking,
    BadControl,
    /// A continuation without a start, or a new message inside a fragmented one.
    BadFragment,
    BadUtf8,
    /// A length in the 64-bit form with its top bit set, or not in its shortest form.
    BadLength,
    Handshake(String),
}

impl std::fmt::Display for WsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WsError::TooLarge(n) => write!(f, "message of {n} bytes is too large"),
            WsError::BadOpcode(b) => write!(f, "unknown opcode {b:#x}"),
            WsError::ReservedBits => write!(f, "reserved bits set"),
            WsError::Masking => write!(f, "wrong masking"),
            WsError::BadControl => write!(f, "bad control frame"),
            WsError::BadFragment => write!(f, "bad fragmentation"),
            WsError::BadUtf8 => write!(f, "text is not UTF-8"),
            WsError::BadLength => write!(f, "bad frame length"),
            WsError::Handshake(why) => write!(f, "handshake: {why}"),
        }
    }
}

impl std::error::Error for WsError {}

/// Which end reads: a server reads masked frames, a client unmasked ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Server,
    Client,
}

/// Reads frames from bytes as they arrive, and puts fragmented messages together.
pub struct Decoder {
    role: Role,
    max: usize,
    buf: Vec<u8>,
    /// A fragmented message being put together: its opcode and what came so far.
    partial: Option<(Opcode, Vec<u8>)>,
}

impl Decoder {
    /// `max`: the longest message accepted, bytes.
    pub fn new(role: Role, max: usize) -> Decoder {
        Decoder { role, max, buf: Vec::new(), partial: None }
    }

    /// Adds bytes read from the peer.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole message, `None` while more bytes are needed.
    pub fn next_message(&mut self) -> Result<Option<Message>, WsError> {
        loop {
            let Some((fin, op, payload)) = self.next_frame()? else { return Ok(None) };
            if op.is_control() {
                if !fin || payload.len() > MAX_CONTROL {
                    return Err(WsError::BadControl);
                }
                return Ok(Some(match op {
                    Opcode::Ping => Message::Ping(payload),
                    Opcode::Pong => Message::Pong(payload),
                    _ => close_message(&payload)?,
                }));
            }
            let (op, data) = match (op, self.partial.take()) {
                (Opcode::Continuation, Some((first, mut so_far))) => {
                    if so_far.len() + payload.len() > self.max {
                        return Err(WsError::TooLarge((so_far.len() + payload.len()) as u64));
                    }
                    so_far.extend_from_slice(&payload);
                    (first, so_far)
                }
                (Opcode::Continuation, None) | (_, Some(_)) => return Err(WsError::BadFragment),
                (op, None) => (op, payload),
            };
            if !fin {
                self.partial = Some((op, data));
                continue;
            }
            return Ok(Some(match op {
                Opcode::Text => Message::Text(String::from_utf8(data).map_err(|_| WsError::BadUtf8)?),
                _ => Message::Binary(data),
            }));
        }
    }

    /// One frame: fin, opcode and the unmasked payload.
    fn next_frame(&mut self) -> Result<Option<(bool, Opcode, Vec<u8>)>, WsError> {
        let (Some(&b0), Some(&b1)) = (self.buf.first(), self.buf.get(1)) else { return Ok(None) };
        if b0 & 0x70 != 0 {
            return Err(WsError::ReservedBits);
        }
        let op = Opcode::from_bits(b0 & 0x0F).ok_or(WsError::BadOpcode(b0 & 0x0F))?;
        let masked = b1 & 0x80 != 0;
        if masked != (self.role == Role::Server) {
            return Err(WsError::Masking);
        }
        let (len, mut at) = match b1 & 0x7F {
            126 => {
                let Some(b) = self.buf.get(2..4) else { return Ok(None) };
                let n = u64::from(u16::from_be_bytes([b[0], b[1]]));
                if n < 126 {
                    return Err(WsError::BadLength);
                }
                (n, 4)
            }
            127 => {
                let Some(b) = self.buf.get(2..10) else { return Ok(None) };
                let mut a = [0u8; 8];
                a.copy_from_slice(b);
                let n = u64::from_be_bytes(a);
                if n >> 63 != 0 || n <= u64::from(u16::MAX) {
                    return Err(WsError::BadLength);
                }
                (n, 10)
            }
            n => (u64::from(n), 2),
        };
        // Checked before any of the payload is kept.
        if len > self.max as u64 {
            return Err(WsError::TooLarge(len));
        }
        if op.is_control() && len > MAX_CONTROL as u64 {
            return Err(WsError::BadControl);
        }
        let mask = if masked {
            let Some(m) = self.buf.get(at..at + 4) else { return Ok(None) };
            let m = [m[0], m[1], m[2], m[3]];
            at += 4;
            Some(m)
        } else {
            None
        };
        let len = len as usize;
        let Some(data) = self.buf.get(at..at + len) else { return Ok(None) };
        let mut payload = data.to_vec();
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i % 4];
            }
        }
        self.buf.drain(..at + len);
        Ok(Some((b0 & 0x80 != 0, op, payload)))
    }
}

fn close_message(payload: &[u8]) -> Result<Message, WsError> {
    match payload {
        [] => Ok(Message::Close(None, String::new())),
        [_] => Err(WsError::BadControl),
        [a, b, rest @ ..] => Ok(Message::Close(Some(u16::from_be_bytes([*a, *b])), String::from_utf8(rest.to_vec()).map_err(|_| WsError::BadUtf8)?)),
    }
}

/// One whole frame. A client passes a fresh random `mask` for every frame; a server passes `None`.
pub fn encode(op: Opcode, payload: &[u8], mask: Option<[u8; 4]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | op.bits());
    let m = if mask.is_some() { 0x80 } else { 0 };
    match payload.len() {
        n if n < 126 => out.push(m | n as u8),
        n if n <= usize::from(u16::MAX) => {
            out.push(m | 126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(m | 127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    match mask {
        Some(k) => {
            out.extend_from_slice(&k);
            out.extend(payload.iter().enumerate().map(|(i, b)| b ^ k[i % 4]));
        }
        None => out.extend_from_slice(payload),
    }
    out
}

/// A close frame with `code` and `reason` (the reason cut to fit a control frame).
pub fn encode_close(code: u16, reason: &str, mask: Option<[u8; 4]>) -> Vec<u8> {
    let mut p = code.to_be_bytes().to_vec();
    let mut r = reason;
    while r.len() > MAX_CONTROL - 2 {
        let mut end = MAX_CONTROL - 2;
        while !r.is_char_boundary(end) {
            end -= 1;
        }
        r = &r[..end];
    }
    p.extend_from_slice(r.as_bytes());
    encode(Opcode::Close, &p, mask)
}

/// The `Sec-WebSocket-Accept` value for a key.
pub fn accept_key(key: &str) -> String {
    let mut h = Sha1::new();
    h.update(key.trim().as_bytes());
    h.update(GUID.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(h.finalize())
}

/// A fresh `Sec-WebSocket-Key` from 16 random bytes.
pub fn client_key(random: [u8; 16]) -> String {
    base64::engine::general_purpose::STANDARD.encode(random)
}

/// The client's opening request.
pub fn client_request(host: &str, path: &str, key: &str) -> String {
    format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nUser-Agent: wordcraft-coauthor\r\n\r\n"
    )
}

/// Where the head (request or response) ends in `buf`, after its blank line.
pub fn head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// A client's opening request, checked: its path and the key to answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub path: String,
    pub key: String,
    /// The `X-Forwarded-For` a proxy added, for logs.
    pub forwarded_for: Option<String>,
}

/// Reads a client's opening request (the head, up to its blank line).
pub fn parse_request(head: &[u8]) -> Result<Request, WsError> {
    let bad = |why: &str| WsError::Handshake(why.to_string());
    let head = std::str::from_utf8(head).map_err(|_| bad("not text"))?;
    let mut first = head.lines().next().unwrap_or_default().split(' ');
    let (Some("GET"), Some(path), Some(version)) = (first.next(), first.next(), first.next()) else { return Err(bad("not a GET request")) };
    if !version.starts_with("HTTP/1.1") {
        return Err(bad("not HTTP/1.1"));
    }
    if !header(head, "upgrade").is_some_and(|v| v.eq_ignore_ascii_case("websocket")) {
        return Err(bad("not a WebSocket upgrade"));
    }
    if !header(head, "connection").is_some_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case("upgrade"))) {
        return Err(bad("no Connection: Upgrade"));
    }
    if header(head, "sec-websocket-version") != Some("13") {
        return Err(bad("WebSocket version 13 only"));
    }
    let key = header(head, "sec-websocket-key").ok_or_else(|| bad("no key"))?;
    let raw = base64::engine::general_purpose::STANDARD.decode(key).map_err(|_| bad("bad key"))?;
    if raw.len() != 16 {
        return Err(bad("bad key"));
    }
    Ok(Request { path: path.to_string(), key: key.to_string(), forwarded_for: header(head, "x-forwarded-for").map(str::to_string) })
}

/// The server's answer accepting `key`.
pub fn accept_response(key: &str) -> String {
    format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", accept_key(key))
}

/// A plain HTTP answer for a request that isn't a WebSocket upgrade (a health check).
pub fn plain_response(status: &str, body: &str) -> String {
    format!("HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

/// Checks the server's answer to a request sent with `key`.
pub fn check_response(head: &[u8], key: &str) -> Result<(), WsError> {
    let bad = |why: String| WsError::Handshake(why);
    let head = std::str::from_utf8(head).map_err(|_| bad("not text".into()))?;
    let status = head.lines().next().unwrap_or_default();
    if status.split(' ').nth(1) != Some("101") {
        return Err(bad(format!("the server answered {}", status.trim())));
    }
    if header(head, "sec-websocket-accept") != Some(accept_key(key).as_str()) {
        return Err(bad("the server's accept key is wrong".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
