//! Co-authoring on a server (File › Share › Co-author on a server…): several people edit one
//! document at once through a sync server. See `docs/coauthoring-server.md`.
//!
//! The engine holds no network code. It knows only the [`Connector`] and [`Link`] traits: an op
//! sink ([`Link::send`]) and an op source ([`Link::poll`]). The desktop app and `wordcraft-cli`
//! install the native connector from the `wordcraft-coauthor` crate, which speaks the WebSocket
//! protocol. Without a connector (the web build, tests that don't set one) the co-authoring
//! commands say co-authoring isn't available.
//!
//! What is synchronised, MVP: the body's top-level blocks (paragraphs, and a table as one unit),
//! each named by a stable id the session keeps beside the body ([`sync`]). A local edit becomes
//! insert, delete and replace operations by id; the server orders them, and a later operation on
//! the same block wins over an earlier one. Headers, footers, styles, comments and pictures added
//! while connected are not synchronised.

use std::cell::RefCell;
use std::sync::{Arc, PoisonError, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) mod diff;
pub(crate) mod sync;

/// One paragraph-level operation, by stable block id. `block` is a [`wordcraft_doc::Block`] as
/// JSON: a paragraph with its text, runs and formatting, or a whole table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ParaOp {
    /// A new block after `after` (at the start for `None`).
    Insert {
        id: String,
        #[serde(default)]
        after: Option<String>,
        block: Value,
    },
    /// The block goes.
    Delete { id: String },
    /// The block's content and formatting are replaced.
    Replace { id: String, block: Value },
}

impl ParaOp {
    /// The block it is about.
    pub fn id(&self) -> &str {
        match self {
            ParaOp::Insert { id, .. } | ParaOp::Delete { id } | ParaOp::Replace { id, .. } => id,
        }
    }
}

/// The document a client offers when it is the first to open a room: everything but the body
/// (styles, numbering, sections, media) as native JSON, and the body's blocks by id.
#[derive(Clone, Debug, PartialEq)]
pub struct Seed {
    pub doc: Value,
    pub paras: Vec<(String, Value)>,
}

/// What a client says first on every connection.
#[derive(Clone, Debug, PartialEq)]
pub struct JoinRequest {
    pub document: String,
    pub token: String,
    /// The name others see, when the server doesn't take it from the token.
    pub name: String,
    /// This client's id: the prefix of every block id it makes, and how the server tells its
    /// operations apart from others' after a reconnect.
    pub client: String,
    /// The revision the client already has (a reconnect), so the server sends only what came after.
    pub have_rev: Option<u64>,
    pub seed: Option<Seed>,
}

/// What the engine sends.
#[derive(Clone, Debug, PartialEq)]
pub enum Outgoing {
    Join(JoinRequest),
    /// Local operations, made against server revision `base`.
    Ops {
        seq: u64,
        base: u64,
        ops: Vec<ParaOp>,
    },
    /// Block Authors: lock the blocks from `first` to `last`.
    Lock {
        seq: u64,
        first: String,
        last: String,
    },
    Unlock {
        seq: u64,
        lock: String,
    },
    /// Release every lock of this author.
    UnlockAll {
        seq: u64,
    },
    /// The block the caret is in.
    Presence {
        para: Option<String>,
    },
}

/// A Block Authors lock the server granted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockInfo {
    pub lock: String,
    /// The holder's user id.
    pub holder: String,
    /// The holder's display name.
    pub name: String,
    /// The blocks it covers, in document order.
    pub paras: Vec<String>,
}

/// Someone connected to the room.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    /// Their connection.
    pub conn: String,
    pub user: String,
    pub name: String,
    /// The block their caret is in.
    #[serde(default)]
    pub para: Option<String>,
}

/// An operation in the server's order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Logged {
    pub rev: u64,
    pub author: String,
    pub name: String,
    pub client: String,
    pub seq: u64,
    pub ops: Vec<ParaOp>,
}

/// The room as the server holds it, on joining.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Snapshot {
    /// The revision `paras` is at.
    pub rev: u64,
    /// The document without its body; `None` when the client's own copy is current.
    pub doc: Option<Value>,
    /// The body's blocks by id; `None` when the server sends only what came after `have_rev`.
    pub paras: Option<Vec<(String, Value)>>,
    /// The operations after `rev`.
    pub ops: Vec<Logged>,
    pub locks: Vec<LockInfo>,
    pub people: Vec<Person>,
    /// This connection, as the others see it.
    pub you: Person,
    /// The room took this client's seed.
    pub seeded: bool,
}

/// What the engine receives.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// The connection is up: the engine sends [`Outgoing::Join`].
    Connected,
    Snapshot(Snapshot),
    /// Someone else's operation.
    Op(Logged),
    /// The server accepted this client's operations `seq` as revision `rev`, in the form `ops`
    /// (the form it applied: operations on blocks someone else deleted are left out, `dropped`).
    /// `overwrote` names the authors whose earlier edit of the same block this one replaced.
    Ack {
        seq: u64,
        rev: u64,
        ops: Vec<ParaOp>,
        dropped: Vec<String>,
        overwrote: Vec<String>,
    },
    /// The server refused operations `seq` (`code`: `blocked`, `invalid`, `tooLarge`).
    Refused {
        seq: u64,
        code: String,
        name: Option<String>,
        message: String,
    },
    /// A lock was granted or changed.
    Lock(LockInfo),
    /// A lock went (`reason`: `released`, `expired`, `holderLeft`, `empty`, `merged`).
    Unlock {
        lock: String,
        reason: String,
    },
    LockDenied {
        seq: u64,
        reason: String,
        name: Option<String>,
    },
    People(Vec<Person>),
    /// A later edit by `by` replaced this client's edit of block `para`.
    Overwritten {
        by: String,
        para: String,
    },
    /// The server ended the session (`unauthorized`, `badDocument`…): no retry.
    Fatal {
        code: String,
        message: String,
    },
    /// The connection dropped; the link tries again when `retrying`.
    Disconnected {
        reason: String,
        retrying: bool,
    },
}

/// One connection to a sync server. The native one is `wordcraft_coauthor::client`.
pub trait Link: Send {
    /// This client's id ([`JoinRequest::client`]), unique among the room's clients.
    fn client(&self) -> String;
    /// Queues a message. Messages sent while the connection is down are dropped: the engine
    /// sends again what the server hasn't acknowledged once it has joined again.
    fn send(&mut self, msg: Outgoing);
    /// What arrived since the last call, without waiting.
    fn poll(&mut self) -> Vec<Incoming>;
    /// Ends the connection for good.
    fn close(&mut self);
}

/// Opens connections. The native one is `wordcraft_coauthor::Connector`.
pub trait Connector: Send + Sync {
    /// Starts connecting to `url` (`wss://…`, or `ws://` to this computer). It returns at once:
    /// [`Incoming::Connected`] or [`Incoming::Disconnected`] follows.
    fn connect(&self, url: &str) -> Result<Box<dyn Link>, String>;
}

static CONNECTOR: RwLock<Option<Arc<dyn Connector>>> = RwLock::new(None);

thread_local! {
    static SCOPED: RefCell<Option<Arc<dyn Connector>>> = const { RefCell::new(None) };
}

/// Use `connector` in the whole process from now on (`None`: no co-authoring).
pub fn set_connector(connector: Option<Arc<dyn Connector>>) {
    *CONNECTOR.write().unwrap_or_else(PoisonError::into_inner) = connector;
}

/// The connector in force on this thread: the one [`with_connector`] put there, else the process's.
pub fn connector() -> Option<Arc<dyn Connector>> {
    SCOPED.with(|s| s.borrow().clone()).or_else(|| CONNECTOR.read().unwrap_or_else(PoisonError::into_inner).clone())
}

/// Runs `f` with `connector` in force on this thread only (tests).
pub fn with_connector<T>(connector: Arc<dyn Connector>, f: impl FnOnce() -> T) -> T {
    let before = SCOPED.with(|s| s.replace(Some(connector)));
    let out = f();
    SCOPED.with(|s| *s.borrow_mut() = before);
    out
}

/// Why co-authoring can't be used here at all.
pub fn unavailable() -> String {
    if cfg!(target_arch = "wasm32") {
        "co-authoring on a server isn't available in the browser yet: use the desktop app".into()
    } else {
        "co-authoring on a server isn't set up in this program".into()
    }
}

/// Checks a server address: `wss://host[:port][/path]`, or `ws://` only to this computer
/// (an unencrypted connection would send the token and the document in the clear).
pub fn check_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    let (secure, rest) = if let Some(r) = url.strip_prefix("wss://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("ws://") {
        (false, r)
    } else {
        return Err("the server address starts with wss:// (or ws:// for a server on this computer)".into());
    };
    let host_port = rest.split('/').next().unwrap_or_default();
    let host = if let Some(h) = host_port.strip_prefix('[') {
        h.split(']').next().unwrap_or_default()
    } else {
        host_port.split(':').next().unwrap_or_default()
    };
    if host.is_empty() || url.len() > 2048 || url.chars().any(char::is_whitespace) {
        return Err("that isn't a server address".into());
    }
    if !secure && !matches!(host.to_ascii_lowercase().as_str(), "localhost" | "127.0.0.1" | "::1") {
        return Err("use wss:// for a server on another computer: ws:// would send the token and the document unencrypted".into());
    }
    Ok(())
}

/// Checks a document id: 1–128 letters, digits, `.`, `-` and `_`, not starting with `.`.
pub fn check_document(id: &str) -> Result<(), String> {
    let ok =
        !id.is_empty() && id.len() <= 128 && !id.starts_with('.') && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    if ok { Ok(()) } else { Err("a document id is 1 to 128 letters, digits, dots, dashes and underscores".into()) }
}

#[cfg(test)]
mod tests;
